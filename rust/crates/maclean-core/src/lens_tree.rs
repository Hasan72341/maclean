use crate::date::Date;
use crate::fastwalk;
use crate::file_sizer;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LensKind {
    Apps,
    Video,
    Audio,
    Images,
    Documents,
    Archives,
    Developer,
    Other,
}

impl LensKind {
    pub const ALL: [LensKind; 8] = [
        LensKind::Apps,
        LensKind::Video,
        LensKind::Audio,
        LensKind::Images,
        LensKind::Documents,
        LensKind::Archives,
        LensKind::Developer,
        LensKind::Other,
    ];

    pub fn raw_value(self) -> usize {
        match self {
            LensKind::Apps => 0,
            LensKind::Video => 1,
            LensKind::Audio => 2,
            LensKind::Images => 3,
            LensKind::Documents => 4,
            LensKind::Archives => 5,
            LensKind::Developer => 6,
            LensKind::Other => 7,
        }
    }

    pub fn from_raw(value: usize) -> LensKind {
        match value {
            0 => LensKind::Apps,
            1 => LensKind::Video,
            2 => LensKind::Audio,
            3 => LensKind::Images,
            4 => LensKind::Documents,
            5 => LensKind::Archives,
            6 => LensKind::Developer,
            _ => LensKind::Other,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            LensKind::Apps => "Apps & bundles",
            LensKind::Video => "Video",
            LensKind::Audio => "Audio",
            LensKind::Images => "Images",
            LensKind::Documents => "Documents",
            LensKind::Archives => "Archives & disk images",
            LensKind::Developer => "Developer",
            LensKind::Other => "Other",
        }
    }

    pub fn classify(name: &str, is_package: bool) -> LensKind {
        let extension = Path::new(name)
            .extension()
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if is_package {
            return match extension.as_str() {
                "app" | "appex" | "framework" | "bundle" | "plugin" | "kext" | "prefpane"
                | "qlgenerator" | "saver" => LensKind::Apps,
                "photoslibrary" | "imovielibrary" => LensKind::Images,
                "fcpbundle" | "tvlibrary" => LensKind::Video,
                "musiclibrary" | "logicx" | "band" => LensKind::Audio,
                "xcarchive" | "dsym" | "playground" | "xcodeproj" | "xcworkspace" => {
                    LensKind::Developer
                }
                "sparsebundle" => LensKind::Archives,
                _ => LensKind::Other,
            };
        }
        match extension.as_str() {
            "mp4" | "mov" | "m4v" | "mkv" | "avi" | "wmv" | "flv" | "webm" | "mpg" | "mpeg"
            | "3gp" | "mts" | "m2ts" | "braw" | "r3d" => LensKind::Video,
            "mp3" | "m4a" | "aac" | "wav" | "aiff" | "aif" | "flac" | "ogg" | "opus" | "alac"
            | "caf" | "mid" | "midi" | "m4p" => LensKind::Audio,
            "jpg" | "jpeg" | "png" | "heic" | "heif" | "gif" | "tif" | "tiff" | "bmp" | "webp"
            | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" | "orf" | "raf" | "psd" | "psb"
            | "ai" | "svg" | "ico" | "icns" | "exr" | "hdr" => LensKind::Images,
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pages" | "numbers"
            | "key" | "txt" | "rtf" | "md" | "csv" | "tsv" | "odt" | "ods" | "odp" | "epub"
            | "mobi" | "tex" | "log" | "json" | "xml" => LensKind::Documents,
            "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "rar" | "7z" | "pkg" | "mpkg"
            | "dmg" | "iso" | "xip" | "sparseimage" | "sparsebundle" | "zst" | "lz" | "lzma"
            | "cab" | "img" | "vmdk" | "vdi" | "qcow2" | "hdd" => LensKind::Archives,
            "swift" | "m" | "mm" | "h" | "c" | "cc" | "cpp" | "hpp" | "js" | "jsx" | "ts"
            | "tsx" | "py" | "rb" | "go" | "rs" | "java" | "kt" | "php" | "cs" | "yaml" | "yml"
            | "html" | "css" | "sh" | "sql" | "ipynb" | "o" | "a" | "dylib" | "so" | "class"
            | "jar" | "wasm" | "pyc" | "node" | "map" | "dsym" | "xcarchive" => LensKind::Developer,
            _ => LensKind::Other,
        }
    }
}

#[derive(Clone, Debug)]
pub struct LensItem {
    pub path: String,
    pub name: String,
    pub is_directory: bool,
    pub is_package: bool,
    pub is_aggregate: bool,
    pub aggregate_count: usize,
    pub kind: LensKind,
    pub bytes: i64,
    pub files: i64,
    pub folders: i64,
    pub modified: Option<Date>,
    pub children: Vec<LensItem>,
    pub kind_bytes: Vec<i64>,
    pub unreadable: i64,
}

#[derive(Clone, Debug, Default)]
pub struct Totals {
    bytes: i64,
    files: i64,
    folders: i64,
    kind_bytes: Vec<i64>,
}

impl LensItem {
    pub fn can_drill(&self) -> bool {
        self.is_directory && !self.is_aggregate && !self.children.is_empty()
    }

    pub fn find(&self, target: &str) -> Option<&LensItem> {
        if target == self.path {
            return Some(self);
        }
        let prefix = if self.path.ends_with('/') {
            self.path.clone()
        } else {
            format!("{}/", self.path)
        };
        if !target.starts_with(&prefix) {
            return None;
        }
        for child in self.children.iter().filter(|child| !child.is_aggregate) {
            if target == child.path || target.starts_with(&format!("{}/", child.path)) {
                return child.find(target);
            }
        }
        None
    }

    pub fn find_mut(&mut self, target: &str) -> Option<&mut LensItem> {
        if target == self.path {
            return Some(self);
        }
        let prefix = if self.path.ends_with('/') {
            self.path.clone()
        } else {
            format!("{}/", self.path)
        };
        if !target.starts_with(&prefix) {
            return None;
        }
        for child in self.children.iter_mut() {
            if target == child.path || target.starts_with(&format!("{}/", child.path)) {
                return child.find_mut(target);
            }
        }
        None
    }

    pub fn lineage_len(&self, target: &str) -> Option<usize> {
        if target == self.path {
            return Some(1);
        }
        for child in &self.children {
            if target == child.path || target.starts_with(&format!("{}/", child.path)) {
                return child.lineage_len(target).map(|depth| depth + 1);
            }
        }
        None
    }

    fn subtract(&mut self, totals: &Totals) {
        self.bytes = (self.bytes - totals.bytes).max(0);
        self.files = (self.files - totals.files).max(0);
        self.folders = (self.folders - totals.folders).max(0);
        for (index, value) in totals.kind_bytes.iter().enumerate() {
            if index < self.kind_bytes.len() {
                self.kind_bytes[index] = (self.kind_bytes[index] - value).max(0);
            }
        }
    }

    fn sort_children(&mut self) {
        self.children.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
    }

    /// Removes an item from this subtree and subtracts its totals from every
    /// ancestor. Returns the totals that were removed.
    pub fn remove_path(&mut self, target: &str) -> Option<Totals> {
        if let Some(index) = self.children.iter().position(|child| child.path == target) {
            let child = self.children.remove(index);
            let totals = Totals {
                bytes: child.bytes,
                files: child.files,
                folders: child.folders + if child.is_directory { 1 } else { 0 },
                kind_bytes: child.kind_bytes.clone(),
            };
            self.subtract(&totals);
            self.sort_children();
            return Some(totals);
        }
        for child in self.children.iter_mut() {
            if target.starts_with(&format!("{}/", child.path)) {
                if let Some(totals) = child.remove_path(target) {
                    self.subtract(&totals);
                    self.sort_children();
                    return Some(totals);
                }
            }
        }
        None
    }

    /// Removes one item folded into this folder's "smaller items" entry.
    pub fn remove_folded(
        &mut self,
        folder_path: &str,
        bytes: i64,
        files: i64,
        folders: i64,
        kind: Option<LensKind>,
    ) -> bool {
        if self.path == folder_path {
            let Some(index) = self.children.iter().position(|child| child.is_aggregate) else {
                return false;
            };
            let mut totals = Totals {
                bytes,
                files,
                folders,
                kind_bytes: vec![0; LensKind::ALL.len()],
            };
            if let Some(kind) = kind {
                if kind.raw_value() < totals.kind_bytes.len() {
                    totals.kind_bytes[kind.raw_value()] = bytes;
                }
            }
            self.subtract(&totals);
            let aggregate = &mut self.children[index];
            aggregate.aggregate_count = aggregate.aggregate_count.saturating_sub(1);
            aggregate.subtract(&totals);
            if aggregate.aggregate_count == 0 {
                self.children.remove(index);
            }
            self.sort_children();
            return true;
        }
        for child in self.children.iter_mut() {
            if (folder_path == child.path || folder_path.starts_with(&format!("{}/", child.path)))
                && child.remove_folded(folder_path, bytes, files, folders, kind)
            {
                let mut totals = Totals {
                    bytes,
                    files,
                    folders,
                    kind_bytes: vec![0; LensKind::ALL.len()],
                };
                if let Some(kind) = kind {
                    if kind.raw_value() < totals.kind_bytes.len() {
                        totals.kind_bytes[kind.raw_value()] = bytes;
                    }
                }
                self.subtract(&totals);
                self.sort_children();
                return true;
            }
        }
        false
    }

    pub fn node(&self, depth: i64) -> crate::lens::LensNode {
        crate::lens::LensNode {
            path: self.path.clone(),
            name: if self.is_aggregate {
                format!("{} smaller items", self.aggregate_count)
            } else {
                self.name.clone()
            },
            bytes: self.bytes,
            files: self.files,
            is_directory: self.is_directory,
            children: if depth > 0 {
                self.children
                    .iter()
                    .map(|child| child.node(depth - 1))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LensFile {
    pub path: String,
    pub bytes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<Date>,
    pub kind: usize,
}

#[derive(Default)]
pub struct LensProgress {
    files: AtomicI64,
    folders: AtomicI64,
    bytes: AtomicI64,
    unreadable: AtomicI64,
    current: Mutex<String>,
    cancelled: AtomicBool,
}

#[derive(Clone, Debug, Default)]
pub struct LensSnapshot {
    pub files: i64,
    pub folders: i64,
    pub bytes: i64,
    pub unreadable: i64,
    pub current: String,
}

impl LensProgress {
    pub fn new() -> LensProgress {
        LensProgress::default()
    }

    pub fn snapshot(&self) -> LensSnapshot {
        LensSnapshot {
            files: self.files.load(Ordering::Relaxed),
            folders: self.folders.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
            unreadable: self.unreadable.load(Ordering::Relaxed),
            current: self
                .current
                .lock()
                .map(|value| value.clone())
                .unwrap_or_default(),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    fn add(&self, files: i64, bytes: i64, folder: &str, unreadable: i64) {
        self.files.fetch_add(files, Ordering::Relaxed);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        self.folders.fetch_add(1, Ordering::Relaxed);
        self.unreadable.fetch_add(unreadable, Ordering::Relaxed);
        if let Ok(mut current) = self.current.lock() {
            *current = folder.to_string();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LensOptions {
    pub keep_file_bytes: i64,
    pub keep_top_files: usize,
    pub keep_folder_bytes: i64,
    pub keep_top_folders: usize,
    pub largest_min_bytes: i64,
    pub largest_count: usize,
    pub cross_volumes: bool,
}

fn in_subtree(path: &str, ancestor: &str) -> bool {
    if path == ancestor {
        return true;
    }
    if ancestor == "/" {
        return path.starts_with('/');
    }
    path.starts_with(&format!("{}/", ancestor))
}

/// The directories the journal says changed, reduced so a deep change covers
/// its descendants and a change outside the root is ignored.
#[derive(Clone, Debug, Default)]
pub struct RefreshPlan {
    entries: Vec<(String, bool)>,
    full: bool,
}

impl RefreshPlan {
    pub fn from_changes(root: &str, changes: &[crate::lens_cache::Change]) -> RefreshPlan {
        let resolved = std::fs::canonicalize(root)
            .ok()
            .map(|path| path.to_string_lossy().into_owned())
            .filter(|path| path != root);
        let mut entries: Vec<(String, bool)> = Vec::new();
        for change in changes {
            let mut path = change.path.trim_end_matches('/').to_string();
            if let Some(resolved) = &resolved {
                if let Some(rest) = path.strip_prefix(resolved) {
                    path = format!("{}{}", root.trim_end_matches('/'), rest);
                }
            }
            if path.is_empty() || !in_subtree(&path, root) {
                continue;
            }
            match entries.iter_mut().find(|(existing, _)| *existing == path) {
                Some(existing) => existing.1 |= change.deep,
                None => entries.push((path, change.deep)),
            }
        }
        let mut kept: Vec<(String, bool)> = Vec::new();
        for (path, deep) in entries {
            let covered = kept.iter().any(|(ancestor, ancestor_deep)| {
                *ancestor_deep && path != *ancestor && in_subtree(&path, ancestor)
            });
            if !covered {
                kept.push((path, deep));
            }
        }
        kept.sort();
        let full = kept.iter().any(|(path, _)| path == root);
        RefreshPlan { entries: kept, full }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn is_full(&self) -> bool {
        self.full
    }

    pub fn rescan_roots(&self) -> Vec<&str> {
        self.entries.iter().map(|(path, _)| path.as_str()).collect()
    }

    fn declares(&self, path: &str) -> bool {
        self.entries.iter().any(|(entry, _)| entry == path)
    }

    fn declared_deep(&self, path: &str) -> Option<bool> {
        self.entries
            .iter()
            .find(|(entry, _)| entry == path)
            .map(|(_, deep)| *deep)
    }

    fn has_descendant(&self, path: &str) -> bool {
        self.entries
            .iter()
            .any(|(entry, _)| entry != path && in_subtree(entry, path))
    }

    /// Whether `path` itself, or something below it, was reported changed.
    pub fn touches(&self, path: &str) -> bool {
        self.entries
            .iter()
            .any(|(entry, _)| in_subtree(path, entry))
    }
}

/// One subdirectory of a walk, with the decision about reusing the cached
/// result or walking it again. The cached node is owned so an untouched
/// subtree can be moved into the new map instead of cloned, which keeps a
/// refresh from holding two copies of the tree.
struct PendingDir {
    path: PathBuf,
    name: String,
    package: bool,
    cached: Option<LensItem>,
    force: bool,
    reuse: bool,
}

/// Removes the cached node for `path` so it can be moved into the new map.
fn take_cached(children: &mut Vec<LensItem>, path: &str) -> Option<LensItem> {
    children
        .iter()
        .position(|child| child.path == path && !child.is_aggregate)
        .map(|index| children.remove(index))
}

impl Default for LensOptions {
    fn default() -> LensOptions {
        LensOptions {
            keep_file_bytes: 1024 * 1024,
            keep_top_files: 12,
            keep_folder_bytes: 1024 * 1024,
            keep_top_folders: 16,
            largest_min_bytes: 20 * 1024 * 1024,
            largest_count: 400,
            cross_volumes: false,
        }
    }
}

#[derive(Clone)]
pub struct LensResult {
    pub root: LensItem,
    pub largest: Vec<LensFile>,
    pub duration: f64,
    pub unreadable_samples: Vec<String>,
    pub cancelled: bool,
    pub volume_total: Option<i64>,
    pub volume_available: Option<i64>,
}

const EXCLUDED_FROM_ROOT: [&str; 9] = [
    "/System/Volumes",
    "/Volumes",
    "/dev",
    "/net",
    "/home",
    "/cores",
    "/.nofollow",
    "/.resolve",
    "/.vol",
];

fn is_package_name(name: &str) -> bool {
    let extension = Path::new(name)
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    [
        "app",
        "appex",
        "framework",
        "bundle",
        "plugin",
        "kext",
        "prefpane",
        "qlgenerator",
        "saver",
        "photoslibrary",
        "imovielibrary",
        "fcpbundle",
        "tvlibrary",
        "musiclibrary",
        "logicx",
        "band",
        "xcarchive",
        "dsym",
        "playground",
        "xcodeproj",
        "xcworkspace",
        "sparsebundle",
        "rtfd",
        "scptd",
    ]
    .contains(&extension.as_str())
}

struct Context<'a> {
    options: &'a LensOptions,
    progress: &'a LensProgress,
    root_path: String,
    root_device: u64,
    visited: Mutex<HashSet<(u64, u64)>>,
    hard_links: Mutex<HashSet<(u64, u64)>>,
    largest: Mutex<Vec<LensFile>>,
    unreadable: Mutex<Vec<String>>,
    /// Paths to walk first, largest first. Comes from the previous snapshot or
    /// a fast-mode preview; it only changes scheduling, never the result.
    seed: Vec<String>,
}

/// Directories that are known to fan out into a huge number of entries. They
/// are dispatched to workers early so the slowest subtree does not start last.
fn is_high_fanout(name: &str) -> bool {
    matches!(name, "node_modules" | ".git" | "objects" | "DerivedData" | "Caches")
}

/// A file small enough that its folder may fold it into its "smaller items"
/// total. Only the largest few are ever kept, so the scan holds at most
/// `keep_top_files` of them per folder.
struct SmallFile {
    name: String,
    kind: LensKind,
    bytes: i64,
    modified: Option<Date>,
}

/// Offers a small file to the folder's candidate list, folding the one it
/// displaces. Ordering matches the final sort: bytes descending, then path.
fn offer_small(small: &mut Vec<SmallFile>, folded: &mut Folded, limit: usize, file: SmallFile) {
    if limit == 0 {
        folded.add(file.bytes, 1, 0, Some(file.kind), &[], file.modified);
        return;
    }
    let position = small
        .iter()
        .position(|existing| {
            file.bytes > existing.bytes || (file.bytes == existing.bytes && file.name < existing.name)
        })
        .unwrap_or(small.len());
    if position >= limit {
        folded.add(file.bytes, 1, 0, Some(file.kind), &[], file.modified);
        return;
    }
    small.insert(position, file);
    if small.len() > limit {
        let displaced = small.pop().unwrap();
        folded.add(
            displaced.bytes,
            1,
            0,
            Some(displaced.kind),
            &[],
            displaced.modified,
        );
    }
}

/// Running totals for everything a folder folds away.
#[derive(Clone, Debug, Default)]
struct Folded {
    bytes: i64,
    files: i64,
    folders: i64,
    count: usize,
    kinds: [i64; 8],
    modified: Option<Date>,
}

impl Folded {
    fn add(&mut self, bytes: i64, files: i64, folders: i64, kind: Option<LensKind>, kinds: &[i64], modified: Option<Date>) {
        self.bytes += bytes;
        self.files += files;
        self.folders += folders;
        self.count += 1;
        match kind {
            Some(kind) => self.kinds[kind.raw_value()] += bytes,
            None => {
                for (index, value) in kinds.iter().enumerate().take(self.kinds.len()) {
                    self.kinds[index] += value;
                }
            }
        }
        if let Some(date) = modified {
            if self.modified.map(|current| date > current).unwrap_or(true) {
                self.modified = Some(date);
            }
        }
    }
}

impl Context<'_> {
    fn subdir_priority(&self, pending: &PendingDir) -> (i64, i64) {
        let path = pending.path.to_string_lossy();
        let seed_rank = self
            .seed
            .iter()
            .position(|seed| seed == path.as_ref())
            .map(|index| -(index as i64))
            .unwrap_or(i64::MIN / 2);
        let cached_bytes = pending
            .cached
            .as_ref()
            .map(|item| item.bytes)
            .unwrap_or(0);
        let fanout = if is_high_fanout(&pending.name) {
            1_i64 << 40
        } else {
            0
        };
        (seed_rank, cached_bytes.saturating_add(fanout))
    }

    fn first_visit(&self, identity: (u64, u64)) -> bool {
        self.visited
            .lock()
            .map(|mut visited| visited.insert(identity))
            .unwrap_or(true)
    }

    fn first_link(&self, identity: (u64, u64)) -> bool {
        self.hard_links
            .lock()
            .map(|mut links| links.insert(identity))
            .unwrap_or(true)
    }

    fn note_large(&self, files: Vec<LensFile>) {
        if files.is_empty() {
            return;
        }
        if let Ok(mut largest) = self.largest.lock() {
            largest.extend(files);
            if largest.len() > self.options.largest_count * 4 {
                largest.sort_by(|lhs, rhs| {
                    rhs.bytes
                        .cmp(&lhs.bytes)
                        .then_with(|| lhs.path.cmp(&rhs.path))
                });
                largest.truncate(self.options.largest_count);
            }
        }
    }

    fn note_unreadable(&self, path: &str) {
        if let Ok(mut unreadable) = self.unreadable.lock() {
            if unreadable.len() < 200 {
                unreadable.push(path.to_string());
            }
        }
    }

    fn largest_files(&self) -> Vec<LensFile> {
        let mut largest = self
            .largest
            .lock()
            .map(|value| value.clone())
            .unwrap_or_default();
        largest.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
        largest.truncate(self.options.largest_count);
        largest
    }

    fn unreadable_samples(&self) -> Vec<String> {
        self.unreadable
            .lock()
            .map(|value| value.iter().take(50).cloned().collect())
            .unwrap_or_default()
    }

    /// Walks one directory. `cached` is this directory's node from the stored
    /// map (if any); subtrees the journal did not report are taken from it
    /// verbatim instead of being read again. `force` means the journal only
    /// proved "something in this subtree changed", so nothing below may be
    /// reused.
    fn walk(
        &self,
        path: &Path,
        name: &str,
        is_package: bool,
        cached: Option<LensItem>,
        plan: Option<&RefreshPlan>,
        force: bool,
    ) -> LensItem {
        let mut cached_children = if force {
            Vec::new()
        } else {
            cached.map(|item| item.children).unwrap_or_default()
        };
        let path_text = path.to_string_lossy().into_owned();
        let own_kind = LensKind::classify(name, is_package);
        let mut kind_bytes = vec![0i64; LensKind::ALL.len()];

        if self.progress.is_cancelled() {
            return LensItem {
                path: path_text,
                name: name.to_string(),
                is_directory: true,
                is_package,
                is_aggregate: false,
                aggregate_count: 0,
                kind: own_kind,
                bytes: 0,
                files: 0,
                folders: 0,
                modified: None,
                children: Vec::new(),
                kind_bytes,
                unreadable: 0,
            };
        }

        let entries = fastwalk::read_dir(path);
        if entries.is_empty() && std::fs::read_dir(path).is_err() {
            self.note_unreadable(&path_text);
            self.progress.add(0, 0, &path_text, 1);
            return LensItem {
                path: path_text,
                name: name.to_string(),
                is_directory: true,
                is_package,
                is_aggregate: false,
                aggregate_count: 0,
                kind: own_kind,
                bytes: 0,
                files: 0,
                folders: 0,
                modified: None,
                children: Vec::new(),
                kind_bytes,
                unreadable: 1,
            };
        }

        let mut file_items: Vec<LensItem> = Vec::new();
        let mut small: Vec<SmallFile> = Vec::new();
        let mut folded = Folded::default();
        let mut subdirs: Vec<PendingDir> = Vec::new();
        let mut bytes = 0i64;
        let mut file_count = 0i64;
        let mut newest: Option<Date> = None;
        let mut large: Vec<LensFile> = Vec::new();

        for entry in &entries {
            if entry.is_symlink {
                continue;
            }
            let child_path = if path_text == "/" {
                format!("/{}", entry.name)
            } else {
                format!("{}/{}", path_text, entry.name)
            };
            if entry.is_dir {
                if (path_text == "/" || self.root_path == "/")
                    && EXCLUDED_FROM_ROOT.contains(&child_path.as_str())
                {
                    continue;
                }
                if entry.device != self.root_device
                    && !self.options.cross_volumes
                    && child_path != self.root_path
                {
                    continue;
                }
                if !self.first_visit((entry.device, entry.inode)) {
                    continue;
                }
                let package = is_package_name(&entry.name);
                let cached_child = take_cached(&mut cached_children, &child_path);
                let declared = !force && plan.is_some_and(|plan| plan.declares(&child_path));
                let below = !force && plan.is_some_and(|plan| plan.has_descendant(&child_path));
                let child_force = force
                    || (declared
                        && plan
                            .and_then(|plan| plan.declared_deep(&child_path))
                            .unwrap_or(false));
                let reuse = !declared && !below && cached_child.is_some();
                subdirs.push(PendingDir {
                    path: PathBuf::from(&child_path),
                    name: entry.name.clone(),
                    package,
                    cached: cached_child,
                    force: child_force,
                    reuse,
                });
                continue;
            }
            let mut size = entry.alloc_size;
            if entry.link_count > 1 && !self.first_link((entry.device, entry.inode)) {
                size = 0;
            }
            let kind = LensKind::classify(&entry.name, false);
            kind_bytes[kind.raw_value()] += size;
            bytes += size;
            file_count += 1;
            if let Some(modified) = entry.modified {
                if newest.map(|current| modified > current).unwrap_or(true) {
                    newest = Some(modified);
                }
            }
            if size >= self.options.largest_min_bytes {
                large.push(LensFile {
                    path: child_path.clone(),
                    bytes: size,
                    modified: entry.modified,
                    kind: kind.raw_value(),
                });
            }
            if size >= self.options.keep_file_bytes {
                file_items.push(LensItem {
                    path: child_path,
                    name: entry.name.clone(),
                    is_directory: false,
                    is_package: false,
                    is_aggregate: false,
                    aggregate_count: 0,
                    kind,
                    bytes: size,
                    files: 1,
                    folders: 0,
                    modified: entry.modified,
                    children: Vec::new(),
                    kind_bytes: Vec::new(),
                    unreadable: 0,
                });
            } else {
                offer_small(
                    &mut small,
                    &mut folded,
                    self.options.keep_top_files,
                    SmallFile {
                        name: entry.name.clone(),
                        kind,
                        bytes: size,
                        modified: entry.modified,
                    },
                );
            }
        }
        self.note_large(large);
        self.progress
            .add(file_count, bytes, &path_text, 0);
        // The listing is no longer needed; releasing it before descending keeps
        // a wide directory's entry list out of every child's stack frame.
        drop(entries);

        let resolve = |pending: PendingDir| -> LensItem {
            if pending.reuse {
                if let Some(item) = pending.cached {
                    return item;
                }
            }
            self.walk(
                &pending.path,
                &pending.name,
                pending.package,
                pending.cached,
                plan,
                pending.force,
            )
        };
        subdirs.sort_by(|lhs, rhs| {
            self.subdir_priority(rhs)
                .cmp(&self.subdir_priority(lhs))
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
        let dir_items: Vec<LensItem> = if subdirs.len() > 1 {
            subdirs.into_par_iter().map(resolve).collect()
        } else {
            subdirs.into_iter().map(resolve).collect()
        };

        let mut files = file_count;
        let mut folders = 0i64;
        let mut unreadable = 0i64;
        let mut folder_items: Vec<LensItem> = Vec::new();
        for item in dir_items {
            bytes += item.bytes;
            files += item.files;
            folders += item.folders + 1;
            unreadable += item.unreadable;
            if let Some(modified) = item.modified {
                if newest.map(|current| modified > current).unwrap_or(true) {
                    newest = Some(modified);
                }
            }
            for (index, value) in item.kind_bytes.iter().enumerate() {
                if index < kind_bytes.len() {
                    kind_bytes[index] += value;
                }
            }
            if item.is_package && item.kind != LensKind::Other {
                for index in 0..kind_bytes.len() {
                    if index != item.kind.raw_value() && index < item.kind_bytes.len() {
                        let moved = kind_bytes[index].min(item.kind_bytes[index]);
                        kind_bytes[index] -= moved;
                        kind_bytes[item.kind.raw_value()] += moved;
                    }
                }
            }
            folder_items.push(item);
        }

        let children = self.trim(folder_items, file_items, small, folded, &path_text);
        LensItem {
            path: path_text,
            name: name.to_string(),
            is_directory: true,
            is_package,
            is_aggregate: false,
            aggregate_count: 0,
            kind: own_kind,
            bytes,
            files,
            folders,
            modified: newest,
            children,
            kind_bytes,
            unreadable,
        }
    }

    fn trim(
        &self,
        folders: Vec<LensItem>,
        files: Vec<LensItem>,
        small: Vec<SmallFile>,
        folded: Folded,
        parent: &str,
    ) -> Vec<LensItem> {
        let mut sorted_folders = folders;
        sorted_folders.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
        let mut sorted_files = files;
        sorted_files.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
        let mut sorted_small = small;
        sorted_small.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.name.cmp(&rhs.name))
        });

        let mut kept: Vec<LensItem> = Vec::new();
        let mut rest = folded;

        for (index, item) in sorted_folders.into_iter().enumerate() {
            if index < self.options.keep_top_folders || item.bytes >= self.options.keep_folder_bytes {
                kept.push(item);
            } else {
                rest.add(
                    item.bytes,
                    item.files,
                    item.folders + 1,
                    None,
                    &item.kind_bytes,
                    item.modified,
                );
            }
        }

        // Every file at or above the threshold is kept, and they all rank ahead
        // of the smaller ones, so they consume the leading keep-top slots.
        let leading = sorted_files.len();
        kept.extend(sorted_files);
        let quota = self.options.keep_top_files.saturating_sub(leading);
        for (index, file) in sorted_small.into_iter().enumerate() {
            if index < quota {
                kept.push(LensItem {
                    path: if parent == "/" {
                        format!("/{}", file.name)
                    } else {
                        format!("{}/{}", parent, file.name)
                    },
                    name: file.name,
                    is_directory: false,
                    is_package: false,
                    is_aggregate: false,
                    aggregate_count: 0,
                    kind: file.kind,
                    bytes: file.bytes,
                    files: 1,
                    folders: 0,
                    modified: file.modified,
                    children: Vec::new(),
                    kind_bytes: Vec::new(),
                    unreadable: 0,
                });
            } else {
                rest.add(file.bytes, 1, 0, Some(file.kind), &[], file.modified);
            }
        }

        if rest.count > 0 {
            kept.push(LensItem {
                path: format!("{}/\u{2026}smaller-items", parent),
                name: format!("{} smaller items", rest.count),
                is_directory: false,
                is_package: false,
                is_aggregate: true,
                aggregate_count: rest.count,
                kind: LensKind::Other,
                bytes: rest.bytes,
                files: rest.files,
                folders: rest.folders,
                modified: rest.modified,
                children: Vec::new(),
                kind_bytes: rest.kinds.to_vec(),
                unreadable: 0,
            });
        }
        kept.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
        kept
    }
}

fn volume_capacity(path: &Path) -> (Option<i64>, Option<i64>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return (None, None);
    };
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let result = unsafe { libc::statfs(c_path.as_ptr(), info.as_mut_ptr()) };
    if result != 0 {
        return (None, None);
    }
    let info = unsafe { info.assume_init() };
    let block = info.f_bsize as i64;
    (
        Some((info.f_blocks as i64).saturating_mul(block)),
        Some((info.f_bavail as i64).saturating_mul(block)),
    )
}

pub fn scan(root: &Path, options: &LensOptions, progress: &LensProgress) -> LensResult {
    scan_seeded(root, options, progress, &[])
}

/// A scan whose directory dispatch starts with `seed` (largest first). The
/// seed only changes the order work is handed to the workers, so the map is
/// identical to a plain [`scan`].
pub fn scan_seeded(
    root: &Path,
    options: &LensOptions,
    progress: &LensProgress,
    seed: &[String],
) -> LensResult {
    let started = Instant::now();
    let root_path = crate::safety::standardized(&root.to_string_lossy());
    let root_url = PathBuf::from(&root_path);
    let root_name = if root_path == "/" {
        "Macintosh HD".to_string()
    } else {
        root_url
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| root_path.clone())
    };
    let device = std::fs::symlink_metadata(&root_url)
        .map(|metadata| {
            use std::os::unix::fs::MetadataExt;
            metadata.dev()
        })
        .unwrap_or(0);
    let context = Context {
        options,
        progress,
        root_path: root_path.clone(),
        root_device: device,
        visited: Mutex::new(HashSet::new()),
        hard_links: Mutex::new(HashSet::new()),
        largest: Mutex::new(Vec::new()),
        unreadable: Mutex::new(Vec::new()),
        seed: seed.to_vec(),
    };
    let item = context.walk(
        &root_url,
        &root_name,
        is_package_name(&root_name),
        None,
        None,
        false,
    );
    let (volume_total, volume_available) = volume_capacity(&root_url);
    LensResult {
        root: item,
        largest: context.largest_files(),
        duration: started.elapsed().as_secs_f64(),
        unreadable_samples: context.unreadable_samples(),
        cancelled: progress.is_cancelled(),
        volume_total,
        volume_available,
    }
}

/// Re-walks the directories the journal reported and keeps every other
/// subtree from `cached`, so the result equals a fresh scan without reading
/// the whole tree.
pub fn refresh(
    root: &Path,
    options: &LensOptions,
    progress: &LensProgress,
    cached: LensResult,
    plan: &RefreshPlan,
) -> LensResult {
    let started = Instant::now();
    let root_path = crate::safety::standardized(&root.to_string_lossy());
    let root_url = PathBuf::from(&root_path);
    let root_name = if root_path == "/" {
        "Macintosh HD".to_string()
    } else {
        root_url
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_else(|| root_path.clone())
    };
    let device = std::fs::symlink_metadata(&root_url)
        .map(|metadata| {
            use std::os::unix::fs::MetadataExt;
            metadata.dev()
        })
        .unwrap_or(0);
    let seeded_largest: Vec<LensFile> = cached
        .largest
        .iter()
        .filter(|file| !plan.touches(&file.path))
        .filter(|file| std::fs::symlink_metadata(&file.path).is_ok())
        .cloned()
        .collect();
    let seeded_unreadable: Vec<String> = cached
        .unreadable_samples
        .iter()
        .filter(|path| !plan.touches(path) && Path::new(path).exists())
        .cloned()
        .collect();
    let context = Context {
        options,
        progress,
        root_path: root_path.clone(),
        root_device: device,
        visited: Mutex::new(HashSet::new()),
        hard_links: Mutex::new(HashSet::new()),
        largest: Mutex::new(seeded_largest),
        unreadable: Mutex::new(seeded_unreadable),
        seed: Vec::new(),
    };
    let item = context.walk(
        &root_url,
        &root_name,
        is_package_name(&root_name),
        Some(cached.root),
        Some(plan),
        false,
    );
    let (volume_total, volume_available) = volume_capacity(&root_url);
    LensResult {
        root: item,
        largest: context.largest_files(),
        duration: started.elapsed().as_secs_f64(),
        unreadable_samples: context.unreadable_samples(),
        cancelled: progress.is_cancelled(),
        volume_total,
        volume_available,
    }
}

/// Lists and measures the entries folded into `folder`'s "smaller items"
/// entry, so they can be reviewed and removed individually.
pub fn folded_items(folder: &LensItem) -> Vec<LensItem> {
    let kept: HashSet<&str> = folder
        .children
        .iter()
        .filter(|child| !child.is_aggregate)
        .map(|child| child.name.as_str())
        .collect();
    let entries = fastwalk::read_dir(Path::new(&folder.path));
    let mut out = Vec::new();
    for entry in entries {
        if kept.contains(entry.name.as_str()) || entry.is_symlink {
            continue;
        }
        let path = if folder.path == "/" {
            format!("/{}", entry.name)
        } else {
            format!("{}/{}", folder.path, entry.name)
        };
        if entry.is_dir {
            let size = file_sizer::measure(Path::new(&path));
            let package = is_package_name(&entry.name);
            out.push(LensItem {
                path,
                name: entry.name.clone(),
                is_directory: true,
                is_package: package,
                is_aggregate: false,
                aggregate_count: 0,
                kind: LensKind::classify(&entry.name, package),
                bytes: size.bytes,
                files: size.files,
                folders: 0,
                modified: size.modified.or(entry.modified),
                children: Vec::new(),
                kind_bytes: Vec::new(),
                unreadable: 0,
            });
        } else {
            out.push(LensItem {
                path,
                name: entry.name.clone(),
                is_directory: false,
                is_package: false,
                is_aggregate: false,
                aggregate_count: 0,
                kind: LensKind::classify(&entry.name, false),
                bytes: entry.alloc_size,
                files: 1,
                folders: 0,
                modified: entry.modified,
                children: Vec::new(),
                kind_bytes: Vec::new(),
                unreadable: 0,
            });
        }
    }
    out.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });
    out
}
