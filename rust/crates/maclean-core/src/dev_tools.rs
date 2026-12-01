//! Developer-toolchain data, per tool: Xcode, Android Studio and its SDK,
//! Gradle, package-manager caches, editors and IDEs, Docker.
//!
//! `report` lists what each tool keeps on disk, sized as allocated bytes and
//! measured in parallel. `clean` takes a selection from that report, accepts
//! only what the report lists, and moves it to the Trash (simulators are
//! deleted with `simctl`). Everything reads from injectable roots and an
//! injectable process list so it can be tested on a fake home.
use crate::date::Date;
use crate::deep_cleaner::DeepCleanFailure;
use crate::file_sizer;
use crate::models::Risk;
use crate::plist_reader;
use crate::process_runner;
use crate::removal::{self, TrashMove};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const TOOL_IDS: [&str; 5] = ["xcode", "android", "packages", "editors", "docker"];

const WEEK_SECS: i64 = 7 * 86_400;
const GRADLE_RUNNING: &str = "Stop Gradle first: gradle --stop";
const SIMULATOR_BOOTED: &str = "Shut down the simulator first.";
const EMULATOR_RUNNING: &str = "Close the emulator first.";
const NOT_LISTED: &str = "not something maclean dev lists";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DevAction {
    Trash,
    Simulator,
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SizeKind {
    /// The allocated size of everything inside, walked in parallel.
    #[default]
    Tree,
    /// The allocated blocks of one (possibly sparse) file.
    Blocks,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevItem {
    pub path: String,
    pub name: String,
    pub bytes: i64,
    pub modified: Option<Date>,
    pub risk: Risk,
    pub autoselect: bool,
    pub note: Option<String>,
    /// The simulator's UDID; null for everything else.
    pub id: Option<String>,
    /// Why `clean` refuses this item right now (something is using it).
    #[serde(skip)]
    pub blocked: Option<String>,
    /// Files trashed along with the item (an AVD's `<name>.ini`).
    #[serde(skip)]
    pub companions: Vec<PathBuf>,
    #[serde(skip)]
    size: SizeKind,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevGroup {
    pub id: String,
    pub title: String,
    pub detail: String,
    pub action: DevAction,
    pub bytes: i64,
    pub items: Vec<DevItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevTool {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub app: Option<String>,
    pub running: bool,
    pub bytes: i64,
    pub groups: Vec<DevGroup>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevReport {
    pub tools: Vec<DevTool>,
    pub bytes: i64,
    pub reclaimable: i64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCleanRequest {
    #[serde(default)]
    pub paths: Vec<String>,
    #[serde(default)]
    pub simulators: Vec<String>,
    /// Delete instead of moving to the Trash; the saved preference when the
    /// request does not say.
    #[serde(default = "crate::removal::preferred_permanent")]
    pub permanent: bool,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DevCleanResult {
    pub planned: Vec<String>,
    pub removed: Vec<String>,
    pub bytes: i64,
    pub failed: Vec<DeepCleanFailure>,
    pub moves: Vec<TrashMove>,
}

/// Where to look. Everything but the applications folder is under `home`.
#[derive(Clone, Debug)]
pub struct DevRoots {
    pub home: PathBuf,
    pub applications: PathBuf,
    pub android_sdk: PathBuf,
}

impl DevRoots {
    /// The real locations: `/Applications`, and the Android SDK from
    /// `$ANDROID_HOME`, `$ANDROID_SDK_ROOT` or `~/Library/Android/sdk`.
    pub fn new(home: &Path) -> DevRoots {
        let sdk = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
            .iter()
            .filter_map(|key| std::env::var(key).ok())
            .find(|value| !value.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join("Library/Android/sdk"));
        DevRoots {
            home: home.to_path_buf(),
            applications: PathBuf::from("/Applications"),
            android_sdk: sdk,
        }
    }
}

/// What the machine is doing, gathered once per report.
#[derive(Clone, Debug)]
pub struct DevContext {
    /// Full command lines of the running processes (`ps -axo command=`).
    pub processes: Vec<String>,
    /// What `xcode-select -p` printed.
    pub xcode_select: Option<String>,
    /// What `xcrun simctl list devices --json` printed, when it was run.
    pub simctl_json: Option<String>,
    pub now: Date,
}

impl DevContext {
    pub fn live(roots: &DevRoots, tool: Option<&str>) -> DevContext {
        let ps = process_runner::run(
            "/bin/ps",
            &["-axo".to_string(), "command=".to_string()],
            Duration::from_secs(10),
        );
        let processes = ps.stdout.lines().map(|line| line.trim().to_string()).collect();
        let select = process_runner::run("/usr/bin/xcode-select", &["-p".to_string()], crate::timeouts::quick_detect(Duration::from_secs(5)));
        let xcode_select = (select.status == 0 && !select.timed_out)
            .then(|| select.stdout.trim().to_string())
            .filter(|path| !path.is_empty());
        let wants_xcode = tool.map_or(true, |tool| tool == "xcode");
        // xcrun with only the Command Line Tools can prompt to install them.
        let simctl_json = if wants_xcode && full_xcode_selected(roots, xcode_select.as_deref()) {
            let arguments: Vec<String> = ["simctl", "list", "devices", "--json"].iter().map(|s| s.to_string()).collect();
            let result = process_runner::run("/usr/bin/xcrun", &arguments, Duration::from_secs(20));
            (result.status == 0 && !result.timed_out).then_some(result.stdout)
        } else {
            None
        };
        DevContext { processes, xcode_select, simctl_json, now: Date::now() }
    }
}

fn full_xcode_selected(roots: &DevRoots, xcode_select: Option<&str>) -> bool {
    xcode_select.is_some_and(|path| path.contains(".app"))
        || fs::metadata(roots.applications.join("Xcode.app")).is_ok()
}

// ---------------------------------------------------------------------------
// Report

pub fn report(roots: &DevRoots, ctx: &DevContext, tool: Option<&str>) -> DevReport {
    let wanted = |id: &str| tool.map_or(true, |tool| tool == id);
    let mut tools = Vec::new();
    if wanted("xcode") {
        tools.push(xcode_tool(roots, ctx));
    }
    if wanted("android") {
        tools.push(android_tool(roots, ctx));
    }
    if wanted("packages") {
        tools.push(packages_tool(roots, ctx));
    }
    if wanted("editors") {
        tools.push(editors_tool(roots, ctx));
    }
    if wanted("docker") {
        tools.push(docker_tool(roots, ctx));
    }

    // One parallel pass over every item of every tool.
    let mut items: Vec<&mut DevItem> = tools
        .iter_mut()
        .flat_map(|tool| tool.groups.iter_mut())
        .flat_map(|group| group.items.iter_mut())
        .collect();
    items.par_iter_mut().for_each(|item| {
        item.bytes = match item.size {
            SizeKind::Tree => file_sizer::measure(Path::new(&item.path)).bytes,
            SizeKind::Blocks => fs::symlink_metadata(&item.path)
                .map(|meta| (meta.blocks() as i64).saturating_mul(512))
                .unwrap_or(0),
        };
    });

    let mut report = DevReport::default();
    for mut tool in tools {
        for group in &mut tool.groups {
            let keep_empty = group.action == DevAction::Simulator;
            group.items.retain(|item| item.bytes > 0 || keep_empty);
            group.items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
            group.bytes = group.items.iter().map(|item| item.bytes).sum();
        }
        tool.groups.retain(|group| !group.items.is_empty());
        tool.bytes = tool.groups.iter().map(|group| group.bytes).sum();
        if tool.id == "packages" {
            tool.installed = !tool.groups.is_empty();
        }
        if !tool.installed && tool.groups.is_empty() {
            continue;
        }
        report.bytes += tool.bytes;
        report.reclaimable += tool
            .groups
            .iter()
            .flat_map(|group| group.items.iter())
            .filter(|item| item.autoselect)
            .map(|item| item.bytes)
            .sum::<i64>();
        report.tools.push(tool);
    }
    report
}

struct Entry {
    name: String,
    path: PathBuf,
    modified: Option<Date>,
}

/// The non-hidden, non-symlink children of `dir`; `dirs_only` drops files.
fn children(dir: &Path, dirs_only: bool) -> Vec<Entry> {
    let Ok(read) = fs::read_dir(dir) else { return Vec::new() };
    let mut entries: Vec<Entry> = read
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            let path = entry.path();
            let meta = fs::symlink_metadata(&path).ok()?;
            if meta.file_type().is_symlink() || (dirs_only && !meta.is_dir()) {
                return None;
            }
            Some(Entry { name, modified: meta.modified().ok().map(Date::from_system_time), path })
        })
        .collect();
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    entries
}

fn mtime(path: &Path) -> Option<Date> {
    fs::symlink_metadata(path).ok()?.modified().ok().map(Date::from_system_time)
}

/// An item for `path` if it exists and is not a symlink. Caution items are
/// never selected.
fn item(path: &Path, name: impl Into<String>, risk: Risk, autoselect: bool, note: Option<String>) -> Option<DevItem> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return None;
    }
    Some(DevItem {
        path: path.to_string_lossy().into_owned(),
        name: name.into(),
        bytes: 0,
        modified: meta.modified().ok().map(Date::from_system_time),
        risk,
        autoselect: autoselect && risk == Risk::Safe,
        note,
        id: None,
        blocked: None,
        companions: Vec::new(),
        size: SizeKind::Tree,
    })
}

fn group(id: &str, title: &str, detail: &str, action: DevAction, items: Vec<DevItem>) -> DevGroup {
    DevGroup {
        id: id.to_string(),
        title: title.to_string(),
        detail: detail.to_string(),
        action,
        bytes: 0,
        items,
    }
}

fn version_key(text: &str) -> Vec<u64> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().unwrap_or(0))
        .collect()
}

/// `IntelliJIdea2024.1` -> (`IntelliJIdea`, `2024.1`); None without a
/// trailing dotted version.
fn product_version(name: &str) -> Option<(&str, &str)> {
    let start = name.find(|c: char| c.is_ascii_digit())?;
    let (product, version) = name.split_at(start);
    if product.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    Some((product, version))
}

/// Indexes of `entries` from newest to oldest by version, then mtime.
fn newest_first(entries: &[(Vec<u64>, Option<Date>)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by(|&a, &b| entries[b].0.cmp(&entries[a].0).then_with(|| entries[b].1.cmp(&entries[a].1)));
    order
}

fn any_process(ctx: &DevContext, predicate: impl Fn(&str) -> bool) -> bool {
    ctx.processes.iter().any(|line| predicate(line))
}

/// A process whose executable is `.../<bundle>/Contents/MacOS/<anything>`.
fn app_running(ctx: &DevContext, bundle: &str) -> bool {
    let marker = format!("/{bundle}/Contents/MacOS/");
    any_process(ctx, |line| line.contains(&marker))
}

fn executable_running(ctx: &DevContext, suffix: &str) -> bool {
    any_process(ctx, |line| {
        line.match_indices(suffix)
            .any(|(at, _)| matches!(line[at + suffix.len()..].chars().next(), None | Some(' ')))
    })
}

fn gradle_running(ctx: &DevContext) -> bool {
    any_process(ctx, |line| line.contains("org.gradle.launcher.daemon") || line.contains("GradleDaemon"))
}

fn avd_running(ctx: &DevContext, name: &str) -> bool {
    let at = format!("@{name}");
    any_process(ctx, |line| {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        tokens.iter().any(|token| *token == at)
            || tokens.windows(2).any(|pair| pair[0] == "-avd" && pair[1] == name)
    })
}

fn bundle_version(app: &Path, plist: &str) -> Option<String> {
    let dict = plist_reader::dictionary(&app.join("Contents").join(plist))?;
    plist_reader::string("CFBundleShortVersionString", &dict)
}

fn tool(id: &str, name: &str, installed: bool, version: Option<String>, app: Option<&Path>, running: bool, groups: Vec<DevGroup>) -> DevTool {
    DevTool {
        id: id.to_string(),
        name: name.to_string(),
        installed,
        version,
        app: app.map(|path| path.to_string_lossy().into_owned()),
        running,
        bytes: 0,
        groups,
    }
}

// ---------------------------------------------------------------------------
// Xcode

fn xcode_apps(roots: &DevRoots) -> Vec<Entry> {
    children(&roots.applications, true)
        .into_iter()
        .filter(|entry| entry.name.starts_with("Xcode") && entry.name.ends_with(".app"))
        .collect()
}

fn active_xcode(roots: &DevRoots, ctx: &DevContext) -> Option<PathBuf> {
    if let Some(selected) = ctx.xcode_select.as_deref() {
        if let Some(end) = selected.find(".app") {
            return Some(PathBuf::from(&selected[..end + 4]));
        }
    }
    let default = roots.applications.join("Xcode.app");
    fs::metadata(&default).is_ok().then_some(default)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn strip_hash(name: &str) -> &str {
    match name.rsplit_once('-') {
        Some((base, hash)) if !base.is_empty() && hash.len() >= 16 && hash.chars().all(|c| c.is_ascii_alphanumeric()) => base,
        _ => name,
    }
}

/// `iPhone15,2 17.2 (21C62) arm64e` -> (`17.2 (21C62)`, `17.2`).
fn device_support_label(folder: &str) -> Option<(String, String)> {
    let tokens: Vec<&str> = folder.split_whitespace().collect();
    let index = tokens
        .iter()
        .position(|token| token.contains('.') && token.chars().all(|c| c.is_ascii_digit() || c == '.'))?;
    let version = tokens[index].to_string();
    let build = tokens
        .get(index + 1)
        .filter(|token| token.starts_with('('))
        .map(|token| token.trim_start_matches('(').trim_end_matches(')').to_string());
    let label = match build {
        Some(build) => format!("{version} ({build})"),
        None => version.clone(),
    };
    Some((label, version))
}

/// `com.apple.CoreSimulator.SimRuntime.iOS-17-2` -> `iOS 17.2`.
fn runtime_short(key: &str) -> String {
    let last = key.rsplit('.').next().unwrap_or(key);
    match last.split_once('-') {
        Some((platform, version)) => {
            let platform = if platform == "xrOS" { "visionOS" } else { platform };
            format!("{} {}", platform, version.replace('-', "."))
        }
        None => last.to_string(),
    }
}

fn xcode_tool(roots: &DevRoots, ctx: &DevContext) -> DevTool {
    let home = &roots.home;
    let developer = home.join("Library/Developer");
    let xcode_dir = developer.join("Xcode");
    let apps = xcode_apps(roots);
    let active = active_xcode(roots, ctx);
    let installed = !apps.is_empty() || fs::metadata(&xcode_dir).is_ok();
    let version = active
        .as_deref()
        .and_then(|app| bundle_version(app, "version.plist").or_else(|| bundle_version(app, "Info.plist")));
    let running = executable_running(ctx, "/Contents/MacOS/Xcode");
    let now = ctx.now;
    let mut groups = Vec::new();

    // DerivedData
    let mut derived = Vec::new();
    for entry in children(&xcode_dir.join("DerivedData"), true) {
        let modified = [entry.modified, mtime(&entry.path.join("info.plist")), mtime(&entry.path.join("Logs"))]
            .into_iter()
            .flatten()
            .max();
        let fresh = modified.is_some_and(|date| now.seconds_since(date) < WEEK_SECS);
        let note = fresh.then(|| "used in the last week".to_string());
        if let Some(mut it) = item(&entry.path, strip_hash(&entry.name), Risk::Safe, !fresh, note) {
            it.modified = modified;
            derived.push(it);
        }
    }
    groups.push(group(
        "derived-data",
        "DerivedData",
        "Build products and indexes per project. Xcode rebuilds them on the next build.",
        DevAction::Trash,
        derived,
    ));

    // Archives
    let mut archives = Vec::new();
    for day in children(&xcode_dir.join("Archives"), true) {
        for archive in children(&day.path, true) {
            if let Some(name) = archive.name.strip_suffix(".xcarchive") {
                archives.extend(item(
                    &archive.path,
                    name,
                    Risk::Caution,
                    false,
                    Some("needed to symbolicate crash reports for that build".to_string()),
                ));
            }
        }
    }
    groups.push(group(
        "archives",
        "Archives",
        "Builds archived for distribution. Keep the ones whose crash reports you still read.",
        DevAction::Trash,
        archives,
    ));

    // Device support
    let mut support = Vec::new();
    for (folder, platform) in [
        ("iOS DeviceSupport", "iOS"),
        ("watchOS DeviceSupport", "watchOS"),
        ("tvOS DeviceSupport", "tvOS"),
        ("visionOS DeviceSupport", "visionOS"),
        ("xrOS DeviceSupport", "visionOS"),
        ("macOS DeviceSupport", "macOS"),
    ] {
        let entries = children(&xcode_dir.join(folder), true);
        let labels: Vec<(String, Vec<u64>)> = entries
            .iter()
            .map(|entry| match device_support_label(&entry.name) {
                Some((label, version)) => (format!("{platform} {label}"), version_key(&version)),
                None => (format!("{platform} {}", entry.name), Vec::new()),
            })
            .collect();
        let keys: Vec<(Vec<u64>, Option<Date>)> =
            entries.iter().zip(&labels).map(|(entry, label)| (label.1.clone(), entry.modified)).collect();
        for (rank, index) in newest_first(&keys).into_iter().enumerate() {
            let keep = rank < 2;
            let note = keep.then(|| "newest — kept".to_string());
            support.extend(item(&entries[index].path, labels[index].0.clone(), Risk::Safe, !keep, note));
        }
    }
    groups.push(group(
        "device-support",
        "Device support",
        "Symbols copied from each device OS you debugged on. Xcode copies them again when that device connects.",
        DevAction::Trash,
        support,
    ));

    // Simulators
    let mut simulators = Vec::new();
    if let Some(json) = ctx.simctl_json.as_deref() {
        simulators = simulator_items(json, &developer.join("CoreSimulator/Devices"));
    }
    groups.push(group(
        "simulators",
        "Simulators",
        "Simulated devices and their apps and data. Deleted with simctl; Xcode can create them again.",
        DevAction::Simulator,
        simulators,
    ));

    // Simulator caches
    let mut sim_caches = Vec::new();
    for entry in children(&developer.join("CoreSimulator/Caches"), false) {
        sim_caches.extend(item(&entry.path, entry.name.clone(), Risk::Safe, true, None));
    }
    for runtime in children(&developer.join("CoreSimulator/Profiles/Runtimes"), true) {
        let caches = runtime.path.join("Contents/Resources/RuntimeRoot/System/Library/Caches");
        let runtime_name = runtime.name.trim_end_matches(".simruntime").to_string();
        for entry in children(&caches, false) {
            sim_caches.extend(item(&entry.path, format!("{runtime_name} · {}", entry.name), Risk::Safe, true, None));
        }
    }
    groups.push(group(
        "simulator-caches",
        "Simulator caches",
        "Caches the simulators rebuild on their next launch.",
        DevAction::Trash,
        sim_caches,
    ));

    // Xcode caches
    let mut caches = Vec::new();
    for (path, name, risk, autoselect, note) in [
        (home.join("Library/Caches/com.apple.dt.Xcode"), "Xcode cache", Risk::Safe, true, None),
        (xcode_dir.join("UserData/Previews"), "SwiftUI previews", Risk::Safe, true, None),
        (xcode_dir.join("UserData/IB Support"), "Interface Builder support", Risk::Safe, true, None),
        (xcode_dir.join("DocumentationCache"), "Documentation cache", Risk::Safe, true, None),
        (developer.join("XCTestDevices"), "XCTest devices", Risk::Caution, false, Some("clones made for parallel testing")),
        (home.join("Library/Caches/org.swift.swiftpm"), "SwiftPM cache", Risk::Safe, true, None),
        (
            home.join("Library/org.swift.swiftpm"),
            "SwiftPM data",
            Risk::Caution,
            false,
            Some("also holds SwiftPM mirror settings and package fingerprints"),
        ),
    ] {
        caches.extend(item(&path, name, risk, autoselect, note.map(str::to_string)));
    }
    groups.push(group(
        "caches",
        "Xcode caches",
        "Caches Xcode and Swift Package Manager fill again as you work.",
        DevAction::Trash,
        caches,
    ));

    // Other Xcode versions
    let mut others = Vec::new();
    for app in &apps {
        if active.as_deref().is_some_and(|active| same_file(active, &app.path)) {
            continue;
        }
        let note = bundle_version(&app.path, "version.plist")
            .or_else(|| bundle_version(&app.path, "Info.plist"))
            .map(|version| format!("Xcode {version}"));
        others.extend(item(&app.path, app.name.trim_end_matches(".app"), Risk::Caution, false, note));
    }
    groups.push(group(
        "other-xcodes",
        "Other Xcode versions",
        "Xcode apps other than the one xcode-select points at.",
        DevAction::Trash,
        others,
    ));

    tool("xcode", "Xcode", installed, version, active.as_deref(), running, groups)
}

fn simulator_items(json: &str, devices_dir: &Path) -> Vec<DevItem> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let Some(runtimes) = value.get("devices").and_then(|devices| devices.as_object()) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for (runtime, devices) in runtimes {
        let short = runtime_short(runtime);
        for device in devices.as_array().into_iter().flatten() {
            let Some(udid) = device.get("udid").and_then(|v| v.as_str()) else { continue };
            // UDIDs are uppercase hex and dashes; anything else is not a path component.
            if udid.is_empty() || !udid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                continue;
            }
            let name = device.get("name").and_then(|v| v.as_str()).unwrap_or(udid);
            let available = device.get("isAvailable").and_then(|v| v.as_bool()).unwrap_or(true);
            let booted = device.get("state").and_then(|v| v.as_str()) == Some("Booted");
            let (risk, autoselect, note) = if booted {
                (Risk::Caution, false, Some("running"))
            } else if !available {
                (Risk::Safe, true, Some("runtime no longer installed"))
            } else {
                (Risk::Caution, false, None)
            };
            let path = devices_dir.join(udid);
            if let Some(mut it) = item(&path, format!("{name} · {short}"), risk, autoselect, note.map(str::to_string)) {
                it.id = Some(udid.to_string());
                if booted {
                    it.blocked = Some(SIMULATOR_BOOTED.to_string());
                }
                items.push(it);
            }
        }
    }
    items
}

// ---------------------------------------------------------------------------
// Android

fn read_ini(path: &Path) -> HashMap<String, String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.trim().to_string()))
        .collect()
}

fn normalize_sysdir(value: &str) -> String {
    value.replace('\\', "/").trim_matches('/').to_string()
}

fn studio_label(folder: &str) -> String {
    match folder.strip_prefix("AndroidStudio") {
        Some(rest) if rest.starts_with("Preview") => format!("Android Studio Preview {}", &rest["Preview".len()..]),
        Some(rest) => format!("Android Studio {rest}"),
        None => folder.to_string(),
    }
}

fn android_tool(roots: &DevRoots, ctx: &DevContext) -> DevTool {
    let home = &roots.home;
    let dot_android = home.join(".android");
    let google_support = home.join("Library/Application Support/Google");
    // An SDK outside the home folder is never offered for removal.
    let sdk = (roots.android_sdk.starts_with(home) && roots.android_sdk != *home).then_some(&roots.android_sdk);
    let studio_apps: Vec<Entry> = children(&roots.applications, true)
        .into_iter()
        .filter(|entry| entry.name.starts_with("Android Studio") && entry.name.ends_with(".app"))
        .collect();
    let app = studio_apps
        .iter()
        .find(|entry| entry.name == "Android Studio.app")
        .or_else(|| studio_apps.first())
        .map(|entry| entry.path.clone());
    let installed = app.is_some()
        || fs::metadata(home.join("Library/Android/sdk")).is_ok()
        || sdk.is_some_and(|sdk| fs::metadata(sdk).is_ok())
        || fs::metadata(&dot_android).is_ok();
    let version = app.as_deref().and_then(|app| bundle_version(app, "Info.plist"));
    let running = any_process(ctx, |line| {
        (line.contains("Android Studio") && line.contains(".app/Contents/MacOS/studio")) || line.contains("qemu-system")
    });
    let mut groups = Vec::new();

    let per_child = |dir: PathBuf| -> Vec<DevItem> {
        children(&dir, true)
            .into_iter()
            .filter(|entry| entry.name.starts_with("AndroidStudio"))
            .filter_map(|entry| item(&entry.path, studio_label(&entry.name), Risk::Safe, true, None))
            .collect()
    };
    groups.push(group(
        "studio-caches",
        "Android Studio caches",
        "Indexes and caches Android Studio rebuilds when it next opens a project.",
        DevAction::Trash,
        per_child(home.join("Library/Caches/Google")),
    ));
    groups.push(group(
        "studio-logs",
        "Android Studio logs",
        "Log files from Android Studio.",
        DevAction::Trash,
        per_child(home.join("Library/Logs/Google")),
    ));

    // Settings of older Android Studio versions, per product (Preview apart).
    let settings: Vec<Entry> = children(&google_support, true)
        .into_iter()
        .filter(|entry| entry.name.starts_with("AndroidStudio") && product_version(&entry.name).is_some())
        .collect();
    let mut old_settings = Vec::new();
    for index in older_versions(&settings) {
        let entry = &settings[index];
        old_settings.extend(item(
            &entry.path,
            studio_label(&entry.name),
            Risk::Caution,
            false,
            Some("settings of an older Android Studio".to_string()),
        ));
    }
    groups.push(group(
        "old-studio-settings",
        "Older Android Studio settings",
        "Settings, plugins and caches kept for Android Studio versions a newer one replaced.",
        DevAction::Trash,
        old_settings,
    ));

    let mut android_caches = Vec::new();
    for (sub, name) in [("build-cache", "Build cache"), ("cache", "Cache")] {
        android_caches.extend(item(&dot_android.join(sub), name, Risk::Safe, true, None));
    }
    groups.push(group(
        "android-caches",
        "Android caches",
        "Caches under ~/.android that builds fill again.",
        DevAction::Trash,
        android_caches,
    ));

    // Emulators
    let avd_dir = dot_android.join("avd");
    let mut emulators = Vec::new();
    let mut image_users: HashMap<String, Vec<String>> = HashMap::new();
    for entry in children(&avd_dir, true) {
        let Some(stem) = entry.name.strip_suffix(".avd") else { continue };
        let ini = avd_dir.join(format!("{stem}.ini"));
        let ini_exists = fs::symlink_metadata(&ini).is_ok_and(|meta| meta.is_file());
        let config = read_ini(&entry.path.join("config.ini"));
        let name = stem.to_string();
        if let Some(sysdir) = config.get("image.sysdir.1") {
            image_users.entry(normalize_sysdir(sysdir)).or_default().push(name.clone());
        }
        let is_running = avd_running(ctx, &name);
        let note = is_running.then(|| "running".to_string());
        if let Some(mut it) = item(&entry.path, name, Risk::Caution, false, note) {
            if ini_exists {
                it.companions.push(ini);
            }
            if is_running {
                it.blocked = Some(EMULATOR_RUNNING.to_string());
            }
            emulators.push(it);
        }
    }
    groups.push(group(
        "emulators",
        "Emulators (AVDs)",
        "Virtual devices with their disks and snapshots. Android Studio can create them again.",
        DevAction::Trash,
        emulators,
    ));

    let mut images = Vec::new();
    let mut ndks = Vec::new();
    if let Some(sdk) = sdk {
        for api in children(&sdk.join("system-images"), true) {
            for tag in children(&api.path, true) {
                for abi in children(&tag.path, true) {
                    let key = format!("system-images/{}/{}/{}", api.name, tag.name, abi.name);
                    let note = match image_users.get(&key) {
                        Some(users) => format!("used by {}", users.join(", ")),
                        None => "no emulator uses it".to_string(),
                    };
                    images.extend(item(
                        &abi.path,
                        format!("{} · {} · {}", api.name, tag.name, abi.name),
                        Risk::Caution,
                        false,
                        Some(note),
                    ));
                }
            }
        }
        let versions = children(&sdk.join("ndk"), true);
        let keys: Vec<(Vec<u64>, Option<Date>)> =
            versions.iter().map(|entry| (version_key(&entry.name), entry.modified)).collect();
        for (rank, index) in newest_first(&keys).into_iter().enumerate() {
            let entry = &versions[index];
            let note = (rank == 0).then(|| "newest — kept".to_string());
            ndks.extend(item(&entry.path, format!("NDK {}", entry.name), Risk::Caution, false, note));
        }
    }
    groups.push(group(
        "system-images",
        "System images",
        "Android OS images emulators boot from. The SDK Manager downloads them again.",
        DevAction::Trash,
        images,
    ));
    groups.push(group(
        "ndk",
        "NDK versions",
        "Native Development Kit versions. Projects that pin a removed version download it again.",
        DevAction::Trash,
        ndks,
    ));

    // Gradle
    let gradle = home.join(".gradle");
    let mut gradle_items = Vec::new();
    for entry in children(&gradle.join("caches"), true) {
        if entry.name.starts_with("build-cache-") {
            gradle_items.extend(item(&entry.path, format!("Build cache ({})", entry.name), Risk::Safe, true, None));
        } else if entry.name.starts_with("transforms-") || entry.name == "modules-2" {
            let label = if entry.name == "modules-2" {
                "Downloaded dependencies (modules-2)".to_string()
            } else {
                format!("Transforms ({})", entry.name)
            };
            gradle_items.extend(item(
                &entry.path,
                label,
                Risk::Caution,
                false,
                Some("re-downloaded on next build".to_string()),
            ));
        }
    }
    for entry in children(&gradle.join("daemon"), true) {
        gradle_items.extend(item(&entry.path, format!("Daemon logs {}", entry.name), Risk::Safe, true, None));
    }
    let dists = children(&gradle.join("wrapper/dists"), true);
    let keys: Vec<(Vec<u64>, Option<Date>)> = dists
        .iter()
        .map(|entry| (version_key(&gradle_dist_version(&entry.name)), entry.modified))
        .collect();
    for (rank, index) in newest_first(&keys).into_iter().enumerate() {
        let entry = &dists[index];
        let keep = rank < 2;
        let note = keep.then(|| "newest — kept".to_string());
        gradle_items.extend(item(
            &entry.path,
            format!("Gradle {} distribution", gradle_dist_version(&entry.name)),
            Risk::Safe,
            !keep,
            note,
        ));
    }
    if gradle_running(ctx) {
        for it in &mut gradle_items {
            it.autoselect = false;
            it.note = Some("Gradle is running".to_string());
            it.blocked = Some(GRADLE_RUNNING.to_string());
        }
    }
    groups.push(group(
        "gradle",
        "Gradle",
        "Gradle's build cache, daemon logs, wrapper distributions and downloaded dependencies.",
        DevAction::Trash,
        gradle_items,
    ));

    tool("android", "Android Studio", installed, version, app.as_deref(), running, groups)
}

/// `gradle-8.5-bin` -> `8.5`.
fn gradle_dist_version(name: &str) -> String {
    let rest = name.strip_prefix("gradle-").unwrap_or(name);
    match rest.rsplit_once('-') {
        Some((version, kind)) if kind == "bin" || kind == "all" => version.to_string(),
        _ => rest.to_string(),
    }
}

/// Indexes of entries named `<Product><version>` that a newer version of the
/// same product supersedes.
fn older_versions(entries: &[Entry]) -> Vec<usize> {
    let mut newest: HashMap<&str, Vec<u64>> = HashMap::new();
    for entry in entries {
        if let Some((product, version)) = product_version(&entry.name) {
            let key = version_key(version);
            let slot = newest.entry(product).or_default();
            if key > *slot {
                *slot = key;
            }
        }
    }
    entries
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let (product, version) = product_version(&entry.name)?;
            (version_key(version) < newest[product]).then_some(index)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Package managers

fn packages_tool(roots: &DevRoots, ctx: &DevContext) -> DevTool {
    let home = &roots.home;
    let caution = |note: &str| (Risk::Caution, Some(note.to_string()));
    let safe = (Risk::Safe, None);
    let list: Vec<(&str, PathBuf, (Risk, Option<String>))> = vec![
        ("npm", home.join(".npm/_cacache"), safe.clone()),
        ("Yarn", home.join("Library/Caches/Yarn"), safe.clone()),
        ("pnpm", home.join("Library/pnpm/store"), safe.clone()),
        ("Bun", home.join(".bun/install/cache"), safe.clone()),
        ("pip", home.join("Library/Caches/pip"), safe.clone()),
        ("uv", home.join(".cache/uv"), safe.clone()),
        // Not virtualenvs: the interpreters Poetry's projects run from.
        ("Poetry", home.join("Library/Caches/pypoetry/artifacts"), safe.clone()),
        ("Poetry", home.join("Library/Caches/pypoetry/cache"), safe.clone()),
        ("Go build cache", home.join("Library/Caches/go-build"), safe.clone()),
        ("Go modules", home.join("go/pkg/mod"), caution("re-downloaded on next build")),
        ("Cargo registry", home.join(".cargo/registry/cache"), safe.clone()),
        ("Cargo git", home.join(".cargo/git/checkouts"), caution("re-cloned on next build")),
        ("CocoaPods", home.join("Library/Caches/CocoaPods"), safe.clone()),
        ("Carthage", home.join("Library/Caches/org.carthage.CarthageKit"), safe.clone()),
        ("Maven", home.join(".m2/repository"), caution("re-downloaded on next build")),
        ("Composer", home.join("Library/Caches/composer"), safe.clone()),
        ("Composer", home.join(".composer/cache"), safe.clone()),
        ("Dart/Flutter pub", home.join(".pub-cache"), caution("also holds globally activated Dart tools")),
        ("Deno", home.join("Library/Caches/deno"), caution("also holds the runtimes and data Deno programs keep")),
        // Not its package index (api), which brew reads offline.
        ("Homebrew downloads", home.join("Library/Caches/Homebrew/downloads"), safe.clone()),
    ];
    // A package manager at work reads and writes its cache.
    let running = |name: &str| -> Option<&'static str> {
        let programs: &[&str] = match name {
            "pnpm" => &["/pnpm", "/pnpm.cjs"],
            "Bun" => &["/bun", "/bunx"],
            "uv" => &["/uv", "/uvx"],
            "Go modules" => &["/go", "/gopls"],
            "Cargo registry" | "Cargo git" => &["/cargo", "/rustc"],
            "Poetry" => &["/poetry"],
            _ => &[],
        };
        programs.iter().any(|program| executable_running(ctx, program)).then_some("is running; stop it first")
    };
    let items = list
        .into_iter()
        .filter_map(|(name, path, (risk, note))| {
            let mut it = item(&path, name, risk, risk == Risk::Safe, note)?;
            if let Some(reason) = running(name) {
                it.autoselect = false;
                it.note = Some(format!("{} {}", name, reason));
                it.blocked = Some(format!("{} {}", name, reason));
            }
            Some(it)
        })
        .collect();
    let groups = vec![group(
        "caches",
        "Package caches",
        "Downloaded packages the package managers fetch again when a project needs them.",
        DevAction::Trash,
        items,
    )];
    tool("packages", "Package managers", false, None, None, false, groups)
}

// ---------------------------------------------------------------------------
// Editors & IDEs

const VSCODE_FAMILY: [(&str, &str, &str); 4] = [
    ("Code", "VS Code", "Visual Studio Code.app"),
    ("Cursor", "Cursor", "Cursor.app"),
    ("VSCodium", "VSCodium", "VSCodium.app"),
    ("Windsurf", "Windsurf", "Windsurf.app"),
];
const VSCODE_DIRS: [&str; 6] = ["Cache", "CachedData", "CachedExtensionVSIXs", "Code Cache", "GPUCache", "logs"];

fn editors_tool(roots: &DevRoots, ctx: &DevContext) -> DevTool {
    let home = &roots.home;
    let support = home.join("Library/Application Support");
    let mut groups = Vec::new();
    let mut any_running = false;
    let mut installed = false;

    let per_child = |dir: PathBuf| -> Vec<DevItem> {
        children(&dir, true)
            .into_iter()
            .filter_map(|entry| item(&entry.path, entry.name.clone(), Risk::Safe, true, None))
            .collect()
    };
    let jetbrains_caches = per_child(home.join("Library/Caches/JetBrains"));
    installed |= !jetbrains_caches.is_empty() || fs::metadata(support.join("JetBrains")).is_ok();
    groups.push(group(
        "jetbrains-caches",
        "JetBrains caches",
        "Indexes and caches JetBrains IDEs rebuild when they next open a project.",
        DevAction::Trash,
        jetbrains_caches,
    ));
    groups.push(group(
        "jetbrains-logs",
        "JetBrains logs",
        "Log files from JetBrains IDEs.",
        DevAction::Trash,
        per_child(home.join("Library/Logs/JetBrains")),
    ));
    let settings = children(&support.join("JetBrains"), true);
    let mut old = Vec::new();
    for index in older_versions(&settings) {
        let entry = &settings[index];
        let product = product_version(&entry.name).map(|(product, _)| product).unwrap_or("");
        old.extend(item(
            &entry.path,
            entry.name.clone(),
            Risk::Caution,
            false,
            Some(format!("a newer {product} is installed")),
        ));
    }
    groups.push(group(
        "jetbrains-old",
        "Older JetBrains settings",
        "Settings and plugins of IDE versions a newer one replaced.",
        DevAction::Trash,
        old,
    ));

    let mut vscode = Vec::new();
    for (folder, label, bundle) in VSCODE_FAMILY {
        let base = support.join(folder);
        if fs::metadata(&base).is_ok() || fs::metadata(roots.applications.join(bundle)).is_ok() {
            installed = true;
        }
        let open = app_running(ctx, bundle);
        any_running |= open;
        for dir in VSCODE_DIRS {
            let note = open.then(|| format!("{label} is open"));
            vscode.extend(item(&base.join(dir), format!("{label} · {dir}"), Risk::Safe, !open, note));
        }
    }
    groups.push(group(
        "vscode",
        "VS Code & forks",
        "Caches and logs of VS Code, Cursor, VSCodium and Windsurf. Settings and extensions stay.",
        DevAction::Trash,
        vscode,
    ));

    let mut replaced = Vec::new();
    for (folder, label, bundle) in [
        (".vscode/extensions", "VS Code", "Visual Studio Code.app"),
        (".vscode-insiders/extensions", "VS Code Insiders", "Visual Studio Code - Insiders.app"),
        (".cursor/extensions", "Cursor", "Cursor.app"),
    ] {
        let base = home.join(folder);
        let open = app_running(ctx, bundle);
        for name in obsolete_extensions(&base) {
            let note = open.then(|| format!("{label} is open"));
            replaced.extend(item(&base.join(&name), format!("{label} · {name}"), Risk::Safe, !open, note));
        }
    }
    groups.push(group(
        "editor-obsolete",
        "Replaced editor extensions",
        "Extension versions VS Code and Cursor replaced with newer ones and marked for removal.",
        DevAction::Trash,
        replaced,
    ));

    tool("editors", "Editors & IDEs", installed, None, None, any_running, groups)
}

/// The extension folders an editor marked as replaced: the top-level keys of
/// its `.obsolete` file whose value is `true`, each a plain folder name.
fn obsolete_extensions(extensions: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(extensions.join(".obsolete")) else { return Vec::new() };
    let Ok(serde_json::Value::Object(marked)) = serde_json::from_str::<serde_json::Value>(&text) else { return Vec::new() };
    let mut names: Vec<String> = marked
        .into_iter()
        .filter(|(name, value)| {
            *value == serde_json::Value::Bool(true) && !name.is_empty() && name != "." && name != ".." && !name.contains('/')
        })
        .map(|(name, _)| name)
        .collect();
    names.sort();
    names
}

// ---------------------------------------------------------------------------
// Docker

fn docker_tool(roots: &DevRoots, ctx: &DevContext) -> DevTool {
    let app = roots.applications.join("Docker.app");
    let installed = fs::metadata(&app).is_ok();
    let version = installed.then(|| bundle_version(&app, "Info.plist")).flatten();
    let running = app_running(ctx, "Docker.app") || any_process(ctx, |line| line.contains("com.docker.backend"));
    let raw = roots.home.join("Library/Containers/com.docker.docker/Data/vms/0/data/Docker.raw");
    let mut items = Vec::new();
    if let Some(mut it) = item(
        &raw,
        "Docker disk image",
        Risk::Caution,
        false,
        Some("Reclaim from Docker: docker system prune".to_string()),
    ) {
        it.size = SizeKind::Blocks;
        items.push(it);
    }
    let groups = vec![group(
        "disk-image",
        "Docker disk image",
        "The virtual disk holding Docker's images, containers and volumes. Free space from inside Docker, not by deleting the file.",
        DevAction::None,
        items,
    )];
    tool("docker", "Docker", installed, version, installed.then_some(app.as_path()), running, groups)
}

// ---------------------------------------------------------------------------
// Clean

/// Paths maclean dev may ever remove: inside the home folder, or an
/// `Xcode*.app` directly in the applications folder.
fn allowed_location(path: &Path, roots: &DevRoots) -> bool {
    if path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
        return false;
    }
    if path.starts_with(&roots.home) && path != roots.home {
        return !removal::is_inside_trash(&path.to_string_lossy(), &roots.home);
    }
    path.parent() == Some(roots.applications.as_path())
        && path
            .file_name()
            .map(|name| name.to_string_lossy())
            .is_some_and(|name| name.starts_with("Xcode") && name.ends_with(".app"))
}

fn fail(result: &mut DevCleanResult, path: &str, reason: impl Into<String>) {
    result.failed.push(DeepCleanFailure { path: path.to_string(), reason: reason.into() });
}

/// Removes what `request` selects, accepting only items `report` lists: paths
/// from groups whose action is "trash", UDIDs from the "simulators" group.
/// Without `apply` it only fills `planned` (and `bytes` with what would be
/// freed). `delete_simulator` deletes one simulator by UDID.
pub fn clean(
    roots: &DevRoots,
    report: &DevReport,
    request: &DevCleanRequest,
    apply: bool,
    delete_simulator: &mut dyn FnMut(&str) -> Result<(), String>,
) -> DevCleanResult {
    let mut trashable: HashMap<&str, &DevItem> = HashMap::new();
    let mut simulators: HashMap<&str, &DevItem> = HashMap::new();
    for group in report.tools.iter().flat_map(|tool| tool.groups.iter()) {
        for it in &group.items {
            match group.action {
                DevAction::Trash => {
                    trashable.insert(it.path.as_str(), it);
                }
                DevAction::Simulator => {
                    if let Some(id) = it.id.as_deref() {
                        simulators.insert(id, it);
                    }
                }
                DevAction::None => {}
            }
        }
    }

    let mut result = DevCleanResult::default();
    let mut seen = HashSet::new();
    for raw in &request.paths {
        let wanted = if raw.len() > 1 { raw.trim_end_matches('/') } else { raw.as_str() };
        if !seen.insert(wanted.to_string()) {
            continue;
        }
        let Some(it) = trashable.get(wanted) else {
            fail(&mut result, raw, NOT_LISTED);
            continue;
        };
        let path = Path::new(&it.path);
        if !allowed_location(path, roots) {
            fail(&mut result, &it.path, "outside the folders maclean dev cleans");
            continue;
        }
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                fail(&mut result, &it.path, "is a symbolic link");
                continue;
            }
            Ok(_) => {}
            Err(error) => {
                fail(&mut result, &it.path, error.to_string());
                continue;
            }
        }
        if let Some(reason) = &it.blocked {
            fail(&mut result, &it.path, reason.clone());
            continue;
        }
        result.planned.push(it.path.clone());
        if !apply {
            result.bytes += it.bytes;
            continue;
        }
        match removal::remove_detailed(path, request.permanent, &roots.home) {
            Ok(detail) => {
                result.removed.push(it.path.clone());
                result.bytes += it.bytes;
                result.moves.extend(detail.trash_move);
                for companion in &it.companions {
                    if !allowed_location(companion, roots) {
                        continue;
                    }
                    match removal::remove_detailed(companion, request.permanent, &roots.home) {
                        Ok(detail) => result.moves.extend(detail.trash_move),
                        Err(error) => fail(&mut result, &companion.to_string_lossy(), error.to_string()),
                    }
                }
            }
            Err(error) => fail(&mut result, &it.path, error.to_string()),
        }
    }

    for udid in &request.simulators {
        if !seen.insert(format!("simulator:{udid}")) {
            continue;
        }
        let Some(it) = simulators.get(udid.as_str()) else {
            fail(&mut result, udid, NOT_LISTED);
            continue;
        };
        if let Some(reason) = &it.blocked {
            fail(&mut result, udid, reason.clone());
            continue;
        }
        result.planned.push(udid.clone());
        if !apply {
            result.bytes += it.bytes;
            continue;
        }
        match delete_simulator(udid) {
            Ok(()) => {
                result.removed.push(udid.clone());
                result.bytes += it.bytes;
            }
            Err(reason) => fail(&mut result, udid, reason),
        }
    }
    result
}

/// Deletes a simulator with `xcrun simctl delete`.
pub fn simctl_delete(udid: &str) -> Result<(), String> {
    let arguments = vec!["simctl".to_string(), "delete".to_string(), udid.to_string()];
    let result = process_runner::run("/usr/bin/xcrun", &arguments, Duration::from_secs(60));
    if result.timed_out {
        return Err("simctl delete timed out".to_string());
    }
    if result.status != 0 {
        let message = result.stderr.trim();
        return Err(if message.is_empty() {
            format!("simctl delete exited with status {}", result.status)
        } else {
            message.to_string()
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    fn write(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![7u8; bytes]).unwrap();
    }

    fn set_age(path: &Path, days: i64) {
        let when = Date::now().adding_days(-days).secs;
        let times = [
            libc::timeval { tv_sec: when, tv_usec: 0 },
            libc::timeval { tv_sec: when, tv_usec: 0 },
        ];
        let c_path = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::utimes(c_path.as_ptr(), times.as_ptr()) }, 0);
    }

    struct Fixture {
        _dir: tempfile::TempDir,
        roots: DevRoots,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let home = base.join("home");
        let applications = base.join("Applications");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&applications).unwrap();
        let xcode = home.join("Library/Developer/Xcode");

        // DerivedData: one used today, one a month old.
        let fresh = xcode.join("DerivedData/Fresh-abcdefghijklmnopqrstuvwxyz12");
        write(&fresh.join("Build/a.o"), 20_000);
        write(&fresh.join("info.plist"), 100);
        let old = xcode.join("DerivedData/OldApp-zyxwvutsrqponmlkjihgfedcba98");
        write(&old.join("Build/b.o"), 40_000);
        write(&old.join("info.plist"), 100);
        for path in [old.join("Build/b.o"), old.join("Build"), old.join("info.plist"), old.clone()] {
            set_age(&path, 30);
        }

        // Device support: three iOS versions.
        for (folder, bytes) in [
            ("iPhone15,2 16.4 (20E247)", 10_000),
            ("iPhone15,2 17.2 (21C62)", 10_000),
            ("17.0 (21A329) arm64e", 10_000),
        ] {
            write(&xcode.join("iOS DeviceSupport").join(folder).join("Symbols/x"), bytes);
        }

        // An AVD with its .ini and a system image it uses, plus an unused one.
        let android = home.join(".android/avd");
        write(&android.join("Pixel_7.avd/userdata.img"), 30_000);
        fs::write(
            android.join("Pixel_7.avd/config.ini"),
            "avd.ini.displayname=Pixel 7\nimage.sysdir.1 = system-images/android-34/google_apis/arm64-v8a/\n",
        )
        .unwrap();
        fs::write(android.join("Pixel_7.ini"), "path=/x/Pixel_7.avd\ntarget=android-34\n").unwrap();
        let sdk = home.join("Library/Android/sdk");
        write(&sdk.join("system-images/android-34/google_apis/arm64-v8a/system.img"), 50_000);
        write(&sdk.join("system-images/android-33/default/x86_64/system.img"), 50_000);

        // Gradle wrapper distributions.
        for version in ["7.6", "8.5", "8.10.2"] {
            write(&home.join(format!(".gradle/wrapper/dists/gradle-{version}-bin/hash/gradle.zip")), 8_000);
        }
        write(&home.join(".gradle/caches/modules-2/files-2.1/x.jar"), 9_000);

        // A package cache.
        write(&home.join(".npm/_cacache/content-v2/x"), 12_000);

        let roots = DevRoots { applications, android_sdk: sdk, home };
        Fixture { _dir: dir, roots }
    }

    fn ctx(processes: &[&str]) -> DevContext {
        DevContext {
            processes: processes.iter().map(|s| s.to_string()).collect(),
            xcode_select: None,
            simctl_json: None,
            now: Date::now(),
        }
    }

    fn find<'a>(report: &'a DevReport, tool: &str, group: &str) -> &'a DevGroup {
        report
            .tools
            .iter()
            .find(|t| t.id == tool)
            .unwrap_or_else(|| panic!("no tool {tool}"))
            .groups
            .iter()
            .find(|g| g.id == group)
            .unwrap_or_else(|| panic!("no group {group}"))
    }

    fn by_name<'a>(group: &'a DevGroup, name: &str) -> &'a DevItem {
        group.items.iter().find(|i| i.name == name).unwrap_or_else(|| panic!("no item {name}"))
    }

    #[test]
    fn reports_xcode_android_and_package_data() {
        let f = fixture();
        let report = report(&f.roots, &ctx(&[]), None);

        let derived = find(&report, "xcode", "derived-data");
        assert_eq!(derived.items.len(), 2);
        let fresh = by_name(derived, "Fresh");
        assert!(!fresh.autoselect);
        assert_eq!(fresh.note.as_deref(), Some("used in the last week"));
        let old = by_name(derived, "OldApp");
        assert!(old.autoselect);
        assert_eq!(old.risk, Risk::Safe);
        assert!(old.note.is_none());
        assert!(old.bytes >= 40_000, "allocated bytes, got {}", old.bytes);
        assert!(derived.items[0].bytes >= derived.items[1].bytes, "sorted by bytes");

        let support = find(&report, "xcode", "device-support");
        let names: Vec<&str> = support.items.iter().map(|i| i.name.as_str()).collect();
        assert!(names.contains(&"iOS 17.2 (21C62)"), "{names:?}");
        assert!(!by_name(support, "iOS 17.2 (21C62)").autoselect);
        assert!(!by_name(support, "iOS 17.0 (21A329)").autoselect);
        assert_eq!(by_name(support, "iOS 17.0 (21A329)").note.as_deref(), Some("newest — kept"));
        let oldest = by_name(support, "iOS 16.4 (20E247)");
        assert!(oldest.autoselect);
        assert!(oldest.note.is_none());

        let emulators = find(&report, "android", "emulators");
        let avd = by_name(emulators, "Pixel_7");
        assert_eq!(avd.risk, Risk::Caution);
        assert!(!avd.autoselect);
        assert!(avd.note.is_none());
        let images = find(&report, "android", "system-images");
        assert_eq!(
            by_name(images, "android-34 · google_apis · arm64-v8a").note.as_deref(),
            Some("used by Pixel_7")
        );
        let unused = by_name(images, "android-33 · default · x86_64");
        assert_eq!(unused.note.as_deref(), Some("no emulator uses it"));
        assert!(!unused.autoselect);

        let gradle = find(&report, "android", "gradle");
        assert!(!by_name(gradle, "Gradle 8.10.2 distribution").autoselect);
        assert!(!by_name(gradle, "Gradle 8.5 distribution").autoselect);
        assert!(by_name(gradle, "Gradle 7.6 distribution").autoselect);
        let modules = by_name(gradle, "Downloaded dependencies (modules-2)");
        assert!(!modules.autoselect);
        assert_eq!(modules.note.as_deref(), Some("re-downloaded on next build"));

        let packages = find(&report, "packages", "caches");
        let npm = by_name(packages, "npm");
        assert!(npm.autoselect);
        assert!(report.tools.iter().find(|t| t.id == "packages").unwrap().installed);

        // No editors or Docker in the fake home: those tools are left out.
        assert!(report.tools.iter().all(|t| t.id != "editors" && t.id != "docker"));

        let all: i64 = report.tools.iter().map(|t| t.bytes).sum();
        assert_eq!(report.bytes, all);
        let auto: i64 = report
            .tools
            .iter()
            .flat_map(|t| &t.groups)
            .flat_map(|g| &g.items)
            .filter(|i| i.autoselect)
            .map(|i| i.bytes)
            .sum();
        assert_eq!(report.reclaimable, auto);

        // The JSON contract.
        let json = serde_json::to_value(&report).unwrap();
        let first = &json["tools"][0];
        for key in ["id", "name", "installed", "version", "app", "running", "bytes", "groups"] {
            assert!(first.get(key).is_some(), "tool key {key}");
        }
        let group_json = &first["groups"][0];
        for key in ["id", "title", "detail", "action", "bytes", "items"] {
            assert!(group_json.get(key).is_some(), "group key {key}");
        }
        assert_eq!(group_json["action"], "trash");
        let item_json = &group_json["items"][0];
        for key in ["path", "name", "bytes", "modified", "risk", "autoselect", "note", "id"] {
            assert!(item_json.get(key).is_some(), "item key {key}");
        }
        assert!(item_json.get("blocked").is_none());
        assert!(item_json["modified"].as_str().unwrap().ends_with('Z'));
    }

    /// Only the folders the editor marked `true` at the top level, by plain
    /// name, are offered.
    #[test]
    fn replaced_extensions_are_read_from_obsolete() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        for name in ["pub.ext-1.0.0", "pub.ext-1.1.0", "pub.other-2.0.0"] {
            fs::create_dir_all(base.join(name)).unwrap();
        }
        fs::write(
            base.join(".obsolete"),
            r#"{"pub.ext-1.0.0":true,"pub.other-2.0.0":false,"../escape":true,"nested":{"pub.ext-1.1.0":true}}"#,
        )
        .unwrap();
        assert_eq!(obsolete_extensions(base), vec!["pub.ext-1.0.0".to_string()]);
        fs::write(base.join(".obsolete"), "not json").unwrap();
        assert!(obsolete_extensions(base).is_empty());
    }

    #[test]
    fn tool_filter_limits_the_report() {
        let f = fixture();
        let report = report(&f.roots, &ctx(&[]), Some("packages"));
        assert_eq!(report.tools.len(), 1);
        assert_eq!(report.tools[0].id, "packages");
    }

    #[test]
    fn running_processes_block_gradle_and_emulators() {
        let f = fixture();
        let context = ctx(&[
            "/usr/bin/java -cp gradle-launcher.jar org.gradle.launcher.daemon.bootstrap.GradleDaemon 8.5",
            "/Users/x/Library/Android/sdk/emulator/qemu/darwin-aarch64/qemu-system-aarch64 -avd Pixel_7 -netdelay none",
        ]);
        let report = report(&f.roots, &context, None);
        let gradle = find(&report, "android", "gradle");
        assert!(gradle.items.iter().all(|i| !i.autoselect && i.note.as_deref() == Some("Gradle is running")));
        let avd = by_name(find(&report, "android", "emulators"), "Pixel_7");
        assert_eq!(avd.note.as_deref(), Some("running"));
        assert!(report.tools.iter().find(|t| t.id == "android").unwrap().running);

        let dist = by_name(gradle, "Gradle 7.6 distribution").path.clone();
        let request = DevCleanRequest { paths: vec![dist, avd.path.clone()], simulators: vec![], permanent: false };
        let result = clean(&f.roots, &report, &request, true, &mut |_| Ok(()));
        assert!(result.removed.is_empty());
        assert_eq!(result.failed.len(), 2);
        assert_eq!(result.failed[0].reason, GRADLE_RUNNING);
        assert_eq!(result.failed[1].reason, EMULATOR_RUNNING);
        assert!(Path::new(&avd.path).exists());
    }

    #[test]
    fn clean_accepts_only_listed_items_and_trashes_avd_ini() {
        let f = fixture();
        let report = report(&f.roots, &ctx(&[]), None);
        let avd = by_name(find(&report, "android", "emulators"), "Pixel_7").clone();
        let npm = by_name(find(&report, "packages", "caches"), "npm").clone();
        let outside = f.roots.home.join("Documents/important");
        write(&outside.join("x"), 100);
        let request = DevCleanRequest {
            paths: vec![
                outside.to_string_lossy().into_owned(),
                avd.path.clone(),
                format!("{}/", npm.path),
            ],
            simulators: vec!["0000-NOT-LISTED".to_string()],
            permanent: false,
        };

        // Dry run: plans, removes nothing.
        let dry = clean(&f.roots, &report, &request, false, &mut |_| panic!("dry run"));
        assert_eq!(dry.planned, vec![avd.path.clone(), npm.path.clone()]);
        assert!(dry.removed.is_empty() && dry.moves.is_empty());
        assert!(Path::new(&avd.path).exists());
        assert_eq!(dry.failed.len(), 2);
        assert!(dry.failed.iter().all(|f| f.reason == NOT_LISTED));

        let result = clean(&f.roots, &report, &request, true, &mut |_| panic!("not listed"));
        assert_eq!(result.removed, vec![avd.path.clone(), npm.path.clone()]);
        assert_eq!(result.bytes, avd.bytes + npm.bytes);
        assert!(outside.exists());
        assert!(!Path::new(&avd.path).exists());
        let ini = f.roots.home.join(".android/avd/Pixel_7.ini");
        assert!(!ini.exists(), "the AVD's .ini goes with it");
        let trash = f.roots.home.join(".Trash");
        assert_eq!(result.moves.len(), 3);
        for moved in &result.moves {
            assert!(Path::new(&moved.to).starts_with(&trash), "{}", moved.to);
            assert!(Path::new(&moved.to).exists());
        }
        assert!(result.moves.iter().any(|m| m.from == ini.to_string_lossy()));
        assert!(result.moves.iter().any(|m| m.from == avd.path));
    }

    #[test]
    fn simulators_come_from_simctl_and_booted_ones_are_refused() {
        let f = fixture();
        let devices = f.roots.home.join("Library/Developer/CoreSimulator/Devices");
        for udid in ["AAAA-1111", "BBBB-2222", "CCCC-3333"] {
            write(&devices.join(udid).join("data/x"), 5_000);
        }
        let mut context = ctx(&[]);
        context.simctl_json = Some(
            r#"{"devices":{
                "com.apple.CoreSimulator.SimRuntime.iOS-17-2":[
                    {"udid":"AAAA-1111","name":"iPhone 15","state":"Booted","isAvailable":true},
                    {"udid":"BBBB-2222","name":"iPad Air","state":"Shutdown","isAvailable":true}],
                "com.apple.CoreSimulator.SimRuntime.iOS-16-0":[
                    {"udid":"CCCC-3333","name":"iPhone 14","state":"Shutdown","isAvailable":false}]}}"#
                .to_string(),
        );
        let report = report(&f.roots, &context, Some("xcode"));
        let sims = find(&report, "xcode", "simulators");
        assert_eq!(sims.action, DevAction::Simulator);
        let booted = by_name(sims, "iPhone 15 · iOS 17.2");
        assert_eq!(booted.id.as_deref(), Some("AAAA-1111"));
        assert_eq!(booted.note.as_deref(), Some("running"));
        assert!(!booted.autoselect);
        let gone = by_name(sims, "iPhone 14 · iOS 16.0");
        assert!(gone.autoselect);
        assert_eq!(gone.note.as_deref(), Some("runtime no longer installed"));
        assert!(!by_name(sims, "iPad Air · iOS 17.2").autoselect);

        let mut deleted = Vec::new();
        let request = DevCleanRequest {
            paths: vec![gone.path.clone()],
            simulators: vec!["AAAA-1111".into(), "CCCC-3333".into()],
            permanent: false,
        };
        let result = clean(&f.roots, &report, &request, true, &mut |udid| {
            deleted.push(udid.to_string());
            Ok(())
        });
        assert_eq!(deleted, vec!["CCCC-3333"]);
        assert_eq!(result.removed, vec!["CCCC-3333"]);
        // A simulator's folder is not a trash path, and a booted one is refused.
        assert_eq!(result.failed.len(), 2);
        assert_eq!(result.failed[0].reason, NOT_LISTED);
        assert_eq!(result.failed[1].reason, SIMULATOR_BOOTED);
    }

    #[test]
    fn names_and_versions() {
        assert_eq!(strip_hash("MacLean-bxyzqwertyuiopasdfghjklzxc"), "MacLean");
        assert_eq!(strip_hash("ModuleCache.noindex"), "ModuleCache.noindex");
        assert_eq!(runtime_short("com.apple.CoreSimulator.SimRuntime.xrOS-1-0"), "visionOS 1.0");
        assert_eq!(gradle_dist_version("gradle-8.10.2-all"), "8.10.2");
        assert_eq!(product_version("IntelliJIdea2024.1"), Some(("IntelliJIdea", "2024.1")));
        assert_eq!(product_version("consentOptions"), None);
        let ctx = ctx(&["/Applications/Xcode-26.0.1.app/Contents/MacOS/Xcode -NSDocumentRevisionsDebugMode YES"]);
        assert!(executable_running(&ctx, "/Contents/MacOS/Xcode"));
        assert!(!executable_running(&ctx, "/Contents/MacOS/Xcod"));
    }
}
