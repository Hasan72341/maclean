use crate::fastwalk;
use crate::file_sizer;
use crate::lens::LensNode;
use crate::lens_tree::{self, LensItem, LensOptions, LensProgress, LensResult};
use crate::safety;
use crate::spotlight::{HealthStatus, QueryError, Spotlight, SpotlightState};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

pub const PREVIEW_START_THRESHOLD: i64 = 1_000_000;
pub const PREVIEW_BUDGET: Duration = Duration::from_secs(4);
const PREVIEW_TARGET: Duration = Duration::from_secs(1);
const THRESHOLDS: [i64; 6] = [
    1_000_000,
    10_000_000,
    50_000_000,
    200_000_000,
    1_000_000_000,
    5_000_000_000,
];
/// Listing a whole home directory above 1 MB costs more than the preview is
/// worth (and competes with the exact walk). Pick a threshold whose `-count`
/// stays below this.
const MAX_PREVIEW_ITEMS: i64 = 8_000;
/// Used when the count itself is slow: start high and enumerate fewer hits.
const FALLBACK_THRESHOLD_INDEX: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotlightMode {
    Auto,
    On,
    Off,
}

impl SpotlightMode {
    pub fn parse(value: &str) -> Option<SpotlightMode> {
        match value.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(SpotlightMode::Auto),
            "on" => Some(SpotlightMode::On),
            "off" => Some(SpotlightMode::Off),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            SpotlightMode::Auto => "auto",
            SpotlightMode::On => "on",
            SpotlightMode::Off => "off",
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewSkips {
    pub directories: usize,
    pub symlinks: usize,
    pub non_regular: usize,
    pub other_devices: usize,
    pub outside_root: usize,
    pub hard_links: usize,
    pub system_paths: usize,
    pub apple_double: usize,
    pub missing: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryAttempt {
    pub threshold: i64,
    pub method: String,
    pub query_seconds: f64,
    pub measure_seconds: f64,
    pub raw_items: usize,
    pub counted_files: i64,
    pub counted_bytes: i64,
    pub fallback_used: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewOutcome {
    pub provisional: bool,
    pub threshold: i64,
    pub method: String,
    pub query_seconds: f64,
    pub measure_seconds: f64,
    pub total_seconds: f64,
    pub raw_items: usize,
    pub covered_bytes: i64,
    pub covered_files: i64,
    pub node: LensNode,
    pub skipped: PreviewSkips,
    pub attempts: Vec<QueryAttempt>,
}

#[derive(Clone, Debug)]
pub struct SpotlightFile {
    pub path: PathBuf,
    pub bytes: i64,
    pub device: u64,
    pub inode: u64,
}

#[derive(Clone, Debug, Default)]
pub struct MeasuredFiles {
    pub files: Vec<SpotlightFile>,
    pub bytes: i64,
    pub raw_items: usize,
    pub skipped_directories: usize,
    pub skipped_symlinks: usize,
    pub skipped_non_regular: usize,
    pub skipped_other_devices: usize,
    pub skipped_outside_root: usize,
    pub skipped_hard_links: usize,
    pub skipped_system: usize,
    pub skipped_appledouble: usize,
    pub missing: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccuracyRow {
    pub path: String,
    pub name: String,
    pub preview_bytes: i64,
    pub exact_bytes: i64,
    pub preview_files: i64,
    pub exact_files: i64,
    pub covered_percent: Option<f64>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotlightTrace {
    pub mode: String,
    pub mount: Option<String>,
    pub state: String,
    pub detection_seconds: f64,
    pub probe: Option<HealthStatus>,
    pub usable: bool,
    pub chosen: String,
    pub reason: String,
}

#[derive(Debug)]
pub struct Plan {
    pub trace: SpotlightTrace,
    pub usable: bool,
    /// The probe timed out even after the longer retry. It is not proof of a
    /// disabled index, so callers may still try the real query.
    pub probe_uncertain: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Timings {
    pub preview_seconds: Option<f64>,
    pub exact_seconds: Option<f64>,
}

pub struct HybridRun {
    pub plan: Plan,
    pub preview: Option<PreviewOutcome>,
    pub preview_error: Option<String>,
    pub result: LensResult,
    pub timings: Timings,
}

pub struct HybridRequest<'a> {
    pub root: &'a Path,
    pub options: &'a LensOptions,
    pub progress: &'a LensProgress,
    pub spotlight: &'a Spotlight,
    pub plan: Plan,
    pub depth: i64,
    pub budget: Duration,
}

#[derive(Debug)]
pub enum PreviewError {
    NotUsable,
    Query(QueryError),
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PreviewError::NotUsable => write!(formatter, "Spotlight is not usable"),
            PreviewError::Query(error) => write!(formatter, "{}", error),
        }
    }
}

impl From<QueryError> for PreviewError {
    fn from(error: QueryError) -> PreviewError {
        PreviewError::Query(error)
    }
}

impl From<&MeasuredFiles> for PreviewSkips {
    fn from(measured: &MeasuredFiles) -> PreviewSkips {
        PreviewSkips {
            directories: measured.skipped_directories,
            symlinks: measured.skipped_symlinks,
            non_regular: measured.skipped_non_regular,
            other_devices: measured.skipped_other_devices,
            outside_root: measured.skipped_outside_root,
            hard_links: measured.skipped_hard_links,
            system_paths: measured.skipped_system,
            apple_double: measured.skipped_appledouble,
            missing: measured.missing,
        }
    }
}

fn join_path(parent: &Path, name: &str) -> PathBuf {
    if parent == Path::new("/") {
        PathBuf::from(format!("/{}", name))
    } else {
        parent.join(name)
    }
}

fn is_appledouble(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.as_bytes().starts_with(b"._"))
        .unwrap_or(false)
}

fn excluded_from_root(relative: &Path) -> bool {
    let mut components = relative.components();
    let Some(first) = components.next() else {
        return false;
    };
    let first = first.as_os_str();
    if first == std::ffi::OsStr::new("System") {
        return components
            .next()
            .map(|second| second.as_os_str() == std::ffi::OsStr::new("Volumes"))
            .unwrap_or(false);
    }
    matches!(
        first.to_str(),
        Some("Volumes")
            | Some("dev")
            | Some("net")
            | Some("home")
            | Some("cores")
            | Some(".nofollow")
            | Some(".resolve")
            | Some(".vol")
    )
}

pub fn measure_paths(root: &Path, paths: &[PathBuf]) -> MeasuredFiles {
    let device = std::fs::symlink_metadata(root)
        .map(|metadata| metadata.dev())
        .unwrap_or(0);
    measure_paths_for_device(root, paths, device)
}

/// Measures Spotlight hits exactly the way the Rust lens walker counts them:
/// regular files only, `st_blocks * 512`, hard links once, same device, inside
/// the root after resolving symlinks, AppleDouble files and packages skipped.
pub fn measure_paths_for_device(
    root: &Path,
    paths: &[PathBuf],
    root_device: u64,
) -> MeasuredFiles {
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let root_is_slash = root == Path::new("/");
    let mut measured = MeasuredFiles {
        raw_items: paths.len(),
        ..MeasuredFiles::default()
    };
    let mut seen: HashSet<(u64, u64)> = HashSet::new();

    for path in paths {
        if !path.is_absolute() {
            measured.skipped_outside_root += 1;
            continue;
        }
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => {
                measured.missing += 1;
                continue;
            }
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            measured.skipped_symlinks += 1;
            continue;
        }
        if metadata.is_dir() {
            measured.skipped_directories += 1;
            continue;
        }
        if !metadata.is_file() {
            measured.skipped_non_regular += 1;
            continue;
        }
        if metadata.dev() != root_device {
            measured.skipped_other_devices += 1;
            continue;
        }
        if is_appledouble(path) {
            measured.skipped_appledouble += 1;
            continue;
        }
        let canonical = match std::fs::canonicalize(path) {
            Ok(canonical) => canonical,
            Err(_) => {
                measured.missing += 1;
                continue;
            }
        };
        let Ok(relative) = canonical.strip_prefix(&canonical_root) else {
            measured.skipped_outside_root += 1;
            continue;
        };
        if relative.as_os_str().is_empty() {
            measured.skipped_outside_root += 1;
            continue;
        }
        if root_is_slash && excluded_from_root(relative) {
            measured.skipped_system += 1;
            continue;
        }
        if metadata.nlink() > 1 && !seen.insert((metadata.dev(), metadata.ino())) {
            measured.skipped_hard_links += 1;
            continue;
        }
        let display_path = if path.starts_with(root) {
            path.clone()
        } else {
            root.join(relative)
        };
        let bytes = (metadata.blocks() as i64).saturating_mul(512);
        measured.bytes += bytes;
        measured.files.push(SpotlightFile {
            path: display_path,
            bytes,
            device: metadata.dev(),
            inode: metadata.ino(),
        });
    }
    measured
}

struct Builder {
    path: String,
    name: String,
    bytes: i64,
    files: i64,
    is_directory: bool,
    children: BTreeMap<String, Builder>,
}

impl Builder {
    fn new(path: String, name: String, is_directory: bool) -> Builder {
        Builder {
            path,
            name,
            bytes: 0,
            files: 0,
            is_directory,
            children: BTreeMap::new(),
        }
    }

    fn insert(&mut self, components: &[String], bytes: i64) {
        let Some(name) = components.first() else {
            return;
        };
        self.bytes += bytes;
        self.files += 1;
        let path = if self.path == "/" {
            format!("/{}", name)
        } else {
            format!("{}/{}", self.path, name)
        };
        let is_directory = components.len() > 1;
        let child = self
            .children
            .entry(name.clone())
            .or_insert_with(|| Builder::new(path, name.clone(), is_directory));
        if components.len() == 1 {
            child.is_directory = false;
            child.bytes += bytes;
            child.files += 1;
        } else {
            child.is_directory = true;
            child.insert(&components[1..], bytes);
        }
    }

    fn into_node(self, remaining: i64) -> LensNode {
        let mut children: Vec<LensNode> = if remaining > 0 {
            self.children
                .into_values()
                .map(|child| child.into_node(remaining - 1))
                .collect()
        } else {
            Vec::new()
        };
        children.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
        LensNode {
            path: self.path,
            name: self.name,
            bytes: self.bytes,
            files: self.files,
            is_directory: self.is_directory,
            children,
        }
    }
}

pub fn build_preview_tree(root: &Path, files: &[SpotlightFile], depth: i64) -> LensNode {
    let root_path = root.to_string_lossy().into_owned();
    let name = if root_path == "/" {
        "Macintosh HD".to_string()
    } else {
        root.file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| root_path.clone())
    };
    let mut builder = Builder::new(root_path, name, true);
    for file in files {
        let Ok(relative) = file.path.strip_prefix(root) else {
            continue;
        };
        let components: Vec<String> = relative
            .components()
            .filter_map(|component| match component {
                Component::Normal(value) => Some(value.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect();
        if components.is_empty() {
            continue;
        }
        builder.insert(&components, file.bytes);
    }
    builder.into_node(depth.max(0))
}

pub fn preview(
    root: &Path,
    depth: i64,
    spotlight: &Spotlight,
    budget: Duration,
) -> Result<PreviewOutcome, PreviewError> {
    preview_with(root, depth, spotlight, budget, PREVIEW_TARGET)
}

/// The smallest starting threshold whose `-count` fits the preview budget.
/// A slow count is itself a sign of load, so it skips to a sparse threshold
/// instead of paying for several more timeouts.
fn starting_threshold(root: &Path, spotlight: &Spotlight) -> usize {
    match spotlight.count(root, THRESHOLDS[0]) {
        Ok(count) if count <= MAX_PREVIEW_ITEMS => 0,
        Ok(_) => {
            for (index, threshold) in THRESHOLDS.iter().enumerate().skip(1) {
                match spotlight.count(root, *threshold) {
                    Ok(count) if count <= MAX_PREVIEW_ITEMS => return index,
                    Ok(_) => continue,
                    Err(_) => return FALLBACK_THRESHOLD_INDEX,
                }
            }
            THRESHOLDS.len() - 1
        }
        Err(_) => FALLBACK_THRESHOLD_INDEX,
    }
}

pub fn preview_with(
    root: &Path,
    depth: i64,
    spotlight: &Spotlight,
    budget: Duration,
    target: Duration,
) -> Result<PreviewOutcome, PreviewError> {
    let display_root = PathBuf::from(safety::standardized(&root.to_string_lossy()));
    let started = Instant::now();
    let start = starting_threshold(&display_root, spotlight);
    let mut attempts = Vec::new();
    let mut last_error = None;
    let mut accepted = None;

    for (index, threshold) in THRESHOLDS.iter().enumerate().skip(start) {
        if index > start && started.elapsed() >= budget {
            break;
        }
        let query = match spotlight.query(&display_root, *threshold) {
            Ok(query) => query,
            Err(error) => {
                last_error = Some(error.clone());
                if matches!(error, QueryError::TimedOut)
                    && index + 1 < THRESHOLDS.len()
                    && started.elapsed() < budget
                {
                    continue;
                }
                break;
            }
        };
        let measure_started = Instant::now();
        let measured = measure_paths(&display_root, &query.paths);
        let measure_seconds = measure_started.elapsed().as_secs_f64();
        let node = build_preview_tree(&display_root, &measured.files, depth);
        attempts.push(QueryAttempt {
            threshold: *threshold,
            method: query.method.to_string(),
            query_seconds: query.elapsed_seconds,
            measure_seconds,
            raw_items: measured.raw_items,
            counted_files: node.files,
            counted_bytes: node.bytes,
            fallback_used: query.fallback_used,
        });
        accepted = Some(PreviewOutcome {
            provisional: true,
            threshold: *threshold,
            method: query.method.to_string(),
            query_seconds: query.elapsed_seconds,
            measure_seconds,
            total_seconds: started.elapsed().as_secs_f64(),
            raw_items: measured.raw_items,
            covered_bytes: node.bytes,
            covered_files: node.files,
            skipped: PreviewSkips::from(&measured),
            attempts: attempts.clone(),
            node,
        });
        if query.elapsed_seconds <= target.as_secs_f64() || index + 1 == THRESHOLDS.len() {
            break;
        }
        if started.elapsed() >= budget {
            break;
        }
    }

    accepted.ok_or(match last_error {
        Some(error) => PreviewError::Query(error),
        None => PreviewError::NotUsable,
    })
}

fn probe_spotlight(spotlight: &Spotlight, root: &Path) -> HealthStatus {
    let mut health = spotlight.probe(root);
    if health.timed_out {
        health = spotlight.probe_with(root, spotlight.config().probe_retry_timeout);
    }
    health
}

pub fn plan(root: &Path, spotlight: &Spotlight, mode: SpotlightMode) -> Plan {
    let started = Instant::now();
    let display_root = PathBuf::from(safety::standardized(&root.to_string_lossy()));
    let mount = Spotlight::mount_point(&display_root);
    if mode == SpotlightMode::Off {
        return Plan {
            trace: SpotlightTrace {
                mode: mode.as_str().to_string(),
                mount: mount.map(|path| path.to_string_lossy().into_owned()),
                state: "not-checked".to_string(),
                detection_seconds: 0.0,
                probe: None,
                usable: false,
                chosen: "walk-only".to_string(),
                reason: "--spotlight off".to_string(),
            },
            usable: false,
            probe_uncertain: false,
        };
    }

    let state = spotlight.state_for(&display_root);
    let detection_seconds = started.elapsed().as_secs_f64();
    let (usable, probe, reason) = match mode {
        SpotlightMode::On => {
            let health = probe_spotlight(spotlight, &display_root);
            let usable = health.healthy;
            let reason = if usable {
                "forced on; probe ok"
            } else if health.timed_out {
                "forced on; probe timed out twice"
            } else {
                "forced on; probe failed"
            };
            (usable, Some(health), reason.to_string())
        }
        _ => {
            if state == SpotlightState::Enabled {
                let health = probe_spotlight(spotlight, &display_root);
                let usable = health.healthy;
                let reason = if usable {
                    "indexing enabled; probe ok"
                } else if health.timed_out {
                    "indexing enabled; probe timed out twice"
                } else {
                    "indexing enabled; probe failed"
                };
                (usable, Some(health), reason.to_string())
            } else {
                (
                    false,
                    None,
                    format!("indexing state is {}", state.as_str()),
                )
            }
        }
    };
    let reason = match &probe {
        Some(health) if !health.healthy => format!("{}: {}", reason, health.detail),
        _ => reason,
    };
    let probe_uncertain = probe.as_ref().map(|health| health.timed_out).unwrap_or(false);
    Plan {
        trace: SpotlightTrace {
            mode: mode.as_str().to_string(),
            mount: mount.map(|path| path.to_string_lossy().into_owned()),
            state: state.as_str().to_string(),
            detection_seconds,
            probe,
            usable,
            chosen: if usable {
                "spotlight-preview+walk"
            } else {
                "walk-only"
            }
            .to_string(),
            reason,
        },
        usable,
        probe_uncertain,
    }
}

pub fn run_hybrid(
    request: HybridRequest<'_>,
    on_preview: &mut dyn FnMut(&PreviewOutcome),
) -> HybridRun {
    let started = Instant::now();
    let root = request.root;
    let options = request.options;
    let progress = request.progress;
    let spotlight = request.spotlight;
    let depth = request.depth;
    let budget = request.budget;
    let plan = request.plan;

    if !plan.usable {
        let result = lens_tree::scan(root, options, progress);
        return HybridRun {
            plan,
            preview: None,
            preview_error: None,
            result,
            timings: Timings {
                preview_seconds: None,
                exact_seconds: Some(started.elapsed().as_secs_f64()),
            },
        };
    }

    let mut preview_outcome = None;
    let mut preview_error = None;
    let mut preview_seconds = None;
    let result = std::thread::scope(|scope| {
        let walk = scope.spawn(|| lens_tree::scan(root, options, progress));
        match preview(root, depth, spotlight, budget) {
            Ok(outcome) => {
                preview_seconds = Some(started.elapsed().as_secs_f64());
                on_preview(&outcome);
                preview_outcome = Some(outcome);
            }
            Err(error) => preview_error = Some(error.to_string()),
        }
        match walk.join() {
            Ok(result) => result,
            Err(_) => lens_tree::scan(root, options, progress),
        }
    });

    HybridRun {
        plan,
        preview: preview_outcome,
        preview_error,
        result,
        timings: Timings {
            preview_seconds,
            exact_seconds: Some(started.elapsed().as_secs_f64()),
        },
    }
}

fn percent(preview: i64, exact: i64) -> Option<f64> {
    if exact > 0 {
        Some((preview as f64 / exact as f64) * 100.0)
    } else if preview == 0 {
        Some(100.0)
    } else {
        None
    }
}

fn find_node<'a>(node: &'a LensNode, path: &str) -> Option<&'a LensNode> {
    if node.path == path {
        return Some(node);
    }
    for child in &node.children {
        if let Some(found) = find_node(child, path) {
            return Some(found);
        }
    }
    None
}

pub fn accuracy_rows(preview: &LensNode, exact: &LensItem, root: &Path) -> Vec<AccuracyRow> {
    let display_root = PathBuf::from(safety::standardized(&root.to_string_lossy()));
    let device = std::fs::symlink_metadata(&display_root)
        .map(|metadata| metadata.dev())
        .unwrap_or(0);
    let entries = fastwalk::read_dir(&display_root);
    let mut rows = vec![AccuracyRow {
        path: exact.path.clone(),
        name: exact.name.clone(),
        preview_bytes: preview.bytes,
        exact_bytes: exact.bytes,
        preview_files: preview.files,
        exact_files: exact.files,
        covered_percent: percent(preview.bytes, exact.bytes),
    }];

    let candidates: Vec<&fastwalk::EntryInfo> = entries
        .iter()
        .filter(|entry| {
            !entry.is_symlink && entry.is_dir && entry.device == device && entry.name != "._"
        })
        .collect();
    let measured: Vec<AccuracyRow> = candidates
        .par_iter()
        .filter_map(|entry| {
            let path = join_path(&display_root, &entry.name);
            if display_root == Path::new("/") && excluded_from_root(Path::new(&entry.name)) {
                return None;
            }
            let size = file_sizer::measure(&path);
            let preview_node = find_node(preview, &path.to_string_lossy());
            let (preview_bytes, preview_files) = preview_node
                .map(|node| (node.bytes, node.files))
                .unwrap_or((0, 0));
            Some(AccuracyRow {
                path: path.to_string_lossy().into_owned(),
                name: entry.name.clone(),
                preview_bytes,
                exact_bytes: size.bytes,
                preview_files,
                exact_files: size.files,
                covered_percent: percent(preview_bytes, size.bytes),
            })
        })
        .collect();
    rows.extend(measured);
    rows.sort_by(|lhs, rhs| {
        rhs.exact_bytes
            .cmp(&lhs.exact_bytes)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });
    rows
}
