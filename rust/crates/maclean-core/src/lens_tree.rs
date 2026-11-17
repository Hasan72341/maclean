use crate::date::Date;
use crate::fastwalk;
use crate::file_sizer;
use crate::walk_pool::{self, Hand, Width};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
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
        with_lower_extension(name, |extension| LensKind::of_extension(extension, is_package))
    }

    fn of_extension(extension: &str, is_package: bool) -> LensKind {
        if is_package {
            return match extension {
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
        match extension {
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

/// Runs `body` with the lower-case extension of `name` (empty when it has
/// none). A walk does this for every file, so the usual extension, short and
/// ASCII, is lowered in place rather than in a new string.
fn with_lower_extension<R>(name: &str, body: impl FnOnce(&str) -> R) -> R {
    let extension = Path::new(name)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("");
    let mut buffer = [0u8; 16];
    if extension.len() <= buffer.len() && extension.is_ascii() {
        let lower = &mut buffer[..extension.len()];
        lower.copy_from_slice(extension.as_bytes());
        lower.make_ascii_lowercase();
        body(std::str::from_utf8(lower).unwrap_or(""))
    } else {
        body(&extension.to_lowercase())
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
    walk: Mutex<Option<walk_pool::Report>>,
}

/// The folder shown as being scanned is replaced once in this many folders: a
/// walk passes tens of thousands a second and nothing reads it that often.
const CURRENT_EVERY: i64 = 32;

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

    /// The threads the last walk used and what they did with their time.
    pub fn walk_report(&self) -> Option<walk_pool::Report> {
        self.walk.lock().ok().and_then(|report| *report)
    }

    fn add(&self, files: i64, bytes: i64, folder: &str, unreadable: i64) {
        if files != 0 {
            self.files.fetch_add(files, Ordering::Relaxed);
        }
        if bytes != 0 {
            self.bytes.fetch_add(bytes, Ordering::Relaxed);
        }
        if unreadable != 0 {
            self.unreadable.fetch_add(unreadable, Ordering::Relaxed);
        }
        let seen = self.folders.fetch_add(1, Ordering::Relaxed);
        if seen % CURRENT_EVERY == 0 {
            if let Ok(mut current) = self.current.lock() {
                current.clear();
                current.push_str(folder);
            }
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
    path: String,
    name: String,
    package: bool,
    cached: Option<LensItem>,
    force: bool,
    reuse: bool,
    /// Its parent's listing says it holds nothing.
    seems_empty: bool,
    /// Where it stands among its siblings when they are handed out.
    rank: (i64, i64),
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

pub(crate) fn is_package_name(name: &str) -> bool {
    with_lower_extension(name, |extension| {
        matches!(
            extension,
            "app"
                | "appex"
                | "framework"
                | "bundle"
                | "plugin"
                | "kext"
                | "prefpane"
                | "qlgenerator"
                | "saver"
                | "photoslibrary"
                | "imovielibrary"
                | "fcpbundle"
                | "tvlibrary"
                | "musiclibrary"
                | "logicx"
                | "band"
                | "xcarchive"
                | "dsym"
                | "playground"
                | "xcodeproj"
                | "xcworkspace"
                | "sparsebundle"
                | "rtfd"
                | "scptd"
        )
    })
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
    /// What the journal reported, when a stored map is being brought up to
    /// date rather than a folder scanned afresh.
    plan: Option<&'a RefreshPlan>,
    width: Width,
    /// Where the walk leaves the finished map.
    root: Mutex<Option<LensItem>>,
}

/// A directory whose own entries are counted and whose subdirectories are
/// still being walked. Each of them puts its result in its place here, and the
/// last one to arrive finishes the directory.
struct Frame {
    body: Mutex<Body>,
}

struct Body {
    waiting: usize,
    parent: Parent,
    own: Option<Own>,
    children: Vec<Option<LensItem>>,
}

/// Where a directory's result goes: its place in its parent, or the root.
type Parent = Option<(Arc<Frame>, usize)>;

/// What a directory holds itself, before its subdirectories are added.
struct Own {
    path: String,
    name: String,
    is_package: bool,
    kind_bytes: Vec<i64>,
    file_items: Vec<LensItem>,
    small: Vec<SmallFile>,
    folded: Folded,
    bytes: i64,
    files: i64,
    newest: Option<Date>,
}

/// One directory to list.
struct Job {
    dir: PendingDir,
    parent: Parent,
}

enum Listing {
    /// Nothing below it to walk: cancelled, or it could not be read.
    Whole(LensItem),
    /// Its own entries, and its subdirectories in the order to hand them out.
    Partial(Own, Vec<PendingDir>),
}

thread_local! {
    static ENTRIES: RefCell<fastwalk::Listing> = RefCell::new(fastwalk::Listing::default());
}

fn join_path(parent: &str, name: &str) -> String {
    let mut path = String::with_capacity(parent.len() + 1 + name.len());
    if parent != "/" {
        path.push_str(parent);
    }
    path.push('/');
    path.push_str(name);
    path
}

/// A directory with nothing counted in it.
fn bare_item(path: String, name: String, is_package: bool, unreadable: i64) -> LensItem {
    let kind = LensKind::classify(&name, is_package);
    LensItem {
        path,
        name,
        is_directory: true,
        is_package,
        is_aggregate: false,
        aggregate_count: 0,
        kind,
        bytes: 0,
        files: 0,
        folders: 0,
        modified: None,
        children: Vec::new(),
        kind_bytes: vec![0i64; LensKind::ALL.len()],
        unreadable,
    }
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
/// The name is copied only for a file that takes a place: most do not.
fn offer_small(
    small: &mut Vec<SmallFile>,
    folded: &mut Folded,
    limit: usize,
    name: &str,
    kind: LensKind,
    bytes: i64,
    modified: Option<Date>,
) {
    let position = small
        .iter()
        .position(|existing| {
            bytes > existing.bytes || (bytes == existing.bytes && name < existing.name.as_str())
        })
        .unwrap_or(small.len());
    if position >= limit {
        folded.add(bytes, 1, 0, Some(kind), &[], modified);
        return;
    }
    small.insert(
        position,
        SmallFile {
            name: name.to_string(),
            kind,
            bytes,
            modified,
        },
    );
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
    fn subdir_priority(&self, path: &str, name: &str, cached: Option<&LensItem>) -> (i64, i64) {
        let seed_rank = self
            .seed
            .iter()
            .position(|seed| seed == path)
            .map(|index| -(index as i64))
            .unwrap_or(i64::MIN / 2);
        let cached_bytes = cached.map(|item| item.bytes).unwrap_or(0);
        let fanout = if is_high_fanout(name) { 1_i64 << 40 } else { 0 };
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

    /// Walks the tree below `root` and returns its map. `root.cached` is its
    /// node from the stored map (if any); subtrees the journal did not report
    /// are taken from it verbatim instead of being read again.
    fn run(&self, root: PendingDir) -> LensItem {
        let fallback = (root.path.clone(), root.name.clone(), root.package);
        let report = walk_pool::run(self.width, Job { dir: root, parent: None }, |hand, job| {
            self.step(hand, job)
        });
        if let Ok(mut walk) = self.progress.walk.lock() {
            *walk = Some(report);
        }
        self.root
            .lock()
            .ok()
            .and_then(|mut root| root.take())
            .unwrap_or_else(|| bare_item(fallback.0, fallback.1, fallback.2, 0))
    }

    /// Lists one directory and hands in its subdirectories, or, when there is
    /// none to walk, passes its result up.
    fn step(&self, hand: &mut Hand<Job>, job: Job) {
        let Job { dir, parent } = job;
        let (own, subdirs) = match self.list(dir) {
            Listing::Whole(item) => return self.deliver(parent, item),
            Listing::Partial(own, subdirs) => (own, subdirs),
        };
        let mut children: Vec<Option<LensItem>> = Vec::with_capacity(subdirs.len());
        let mut walks: Vec<(usize, PendingDir)> = Vec::new();
        for (slot, mut pending) in subdirs.into_iter().enumerate() {
            if pending.reuse {
                if let Some(item) = pending.cached.take() {
                    children.push(Some(item));
                    continue;
                }
            }
            // One call settles an empty directory, where listing it takes an
            // open, a read and a close; about one directory in nine is empty.
            // The listing's word is not taken for it, see `is_empty_dir`.
            if pending.seems_empty
                && !self.progress.is_cancelled()
                && fastwalk::is_empty_dir(Path::new(&pending.path))
            {
                self.progress.add(0, 0, &pending.path, 0);
                children.push(Some(bare_item(pending.path, pending.name, pending.package, 0)));
                continue;
            }
            children.push(None);
            walks.push((slot, pending));
        }
        if walks.is_empty() {
            let item = self.finish(own, children.into_iter().flatten());
            return self.deliver(parent, item);
        }
        let frame = Arc::new(Frame {
            body: Mutex::new(Body {
                waiting: walks.len(),
                parent,
                own: Some(own),
                children,
            }),
        });
        // Handed in last first, so that the first in order is the next taken.
        for (slot, pending) in walks.into_iter().rev() {
            hand.push(Job {
                dir: pending,
                parent: Some((Arc::clone(&frame), slot)),
            });
        }
    }

    /// Puts a finished directory in its place, and finishes every ancestor
    /// that was waiting only for it.
    fn deliver(&self, mut parent: Parent, mut item: LensItem) {
        loop {
            let Some((frame, slot)) = parent else {
                if let Ok(mut root) = self.root.lock() {
                    *root = Some(item);
                }
                return;
            };
            let (own, children, above) = {
                let mut body = frame.body.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                body.children[slot] = Some(item);
                body.waiting = body.waiting.saturating_sub(1);
                if body.waiting > 0 {
                    return;
                }
                let Some(own) = body.own.take() else {
                    return;
                };
                (own, std::mem::take(&mut body.children), body.parent.take())
            };
            item = self.finish(own, children.into_iter().flatten());
            parent = above;
        }
    }

    /// Reads one directory: counts its files and decides, for each
    /// subdirectory, whether to walk it or keep what the stored map has.
    /// `dir.force` means the journal only proved "something in this subtree
    /// changed", so nothing below may be reused.
    fn list(&self, dir: PendingDir) -> Listing {
        let PendingDir {
            path: path_text,
            name,
            package: is_package,
            cached,
            force,
            ..
        } = dir;
        if self.progress.is_cancelled() {
            return Listing::Whole(bare_item(path_text, name, is_package, 0));
        }
        let mut cached_children = if force {
            Vec::new()
        } else {
            cached.map(|item| item.children).unwrap_or_default()
        };
        let plan = self.plan;

        ENTRIES.with(|cell| {
            let mut entries = cell.borrow_mut();
            if entries.read(Path::new(&path_text)).is_err() && std::fs::read_dir(&path_text).is_err() {
                self.note_unreadable(&path_text);
                self.progress.add(0, 0, &path_text, 1);
                return Listing::Whole(bare_item(path_text, name, is_package, 1));
            }

            let mut kind_bytes = vec![0i64; LensKind::ALL.len()];
            let mut file_items: Vec<LensItem> = Vec::new();
            let mut small: Vec<SmallFile> = Vec::new();
            let mut folded = Folded::default();
            let mut subdirs: Vec<PendingDir> = Vec::new();
            let mut bytes = 0i64;
            let mut file_count = 0i64;
            let mut newest: Option<Date> = None;
            let mut large: Vec<LensFile> = Vec::new();

            for entry in entries.entries() {
                if entry.is_symlink {
                    continue;
                }
                let entry_name = entries.name(entry);
                if entry.is_dir {
                    let child_path = join_path(&path_text, &entry_name);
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
                    let package = is_package_name(&entry_name);
                    let cached_child = take_cached(&mut cached_children, &child_path);
                    let declared = !force && plan.is_some_and(|plan| plan.declares(&child_path));
                    let below = !force && plan.is_some_and(|plan| plan.has_descendant(&child_path));
                    let child_force = force
                        || (declared
                            && plan
                                .and_then(|plan| plan.declared_deep(&child_path))
                                .unwrap_or(false));
                    // A subtree with a folder that could not be read is walked
                    // again down to that folder: access may have been granted
                    // since (Full Disk Access is), and the journal never says.
                    let reuse = !declared
                        && !below
                        && cached_child.as_ref().is_some_and(|child| child.unreadable == 0);
                    let rank = self.subdir_priority(&child_path, &entry_name, cached_child.as_ref());
                    subdirs.push(PendingDir {
                        path: child_path,
                        name: entry_name.into_owned(),
                        package,
                        cached: cached_child,
                        force: child_force,
                        reuse,
                        seems_empty: entry.seems_empty,
                        rank,
                    });
                    continue;
                }
                let mut size = entry.alloc_size;
                if entry.link_count > 1 && !self.first_link((entry.device, entry.inode)) {
                    size = 0;
                }
                let kind = LensKind::classify(&entry_name, false);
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
                        path: join_path(&path_text, &entry_name),
                        bytes: size,
                        modified: entry.modified,
                        kind: kind.raw_value(),
                    });
                }
                if size >= self.options.keep_file_bytes {
                    file_items.push(LensItem {
                        path: join_path(&path_text, &entry_name),
                        name: entry_name.into_owned(),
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
                        &entry_name,
                        kind,
                        size,
                        entry.modified,
                    );
                }
            }
            self.note_large(large);
            self.progress.add(file_count, bytes, &path_text, 0);

            subdirs.sort_by(|lhs, rhs| rhs.rank.cmp(&lhs.rank).then_with(|| lhs.path.cmp(&rhs.path)));
            Listing::Partial(
                Own {
                    path: path_text,
                    name,
                    is_package,
                    kind_bytes,
                    file_items,
                    small,
                    folded,
                    bytes,
                    files: file_count,
                    newest,
                },
                subdirs,
            )
        })
    }

    /// Adds a directory's subdirectories to what it holds itself.
    fn finish(&self, own: Own, dir_items: impl Iterator<Item = LensItem>) -> LensItem {
        let Own {
            path: path_text,
            name,
            is_package,
            mut kind_bytes,
            file_items,
            small,
            folded,
            mut bytes,
            mut files,
            mut newest,
        } = own;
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
        let kind = LensKind::classify(&name, is_package);
        LensItem {
            path: path_text,
            name,
            is_directory: true,
            is_package,
            is_aggregate: false,
            aggregate_count: 0,
            kind,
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
    scan_at_width(root, options, progress, seed, Width::for_this_mac())
}

/// [`scan_seeded`] on a given number of threads. The map does not depend on
/// it.
pub fn scan_at_width(
    root: &Path,
    options: &LensOptions,
    progress: &LensProgress,
    seed: &[String],
    width: Width,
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
        plan: None,
        width,
        root: Mutex::new(None),
    };
    let item = context.run(PendingDir {
        path: root_path.clone(),
        package: is_package_name(&root_name),
        name: root_name,
        cached: None,
        force: false,
        reuse: false,
        seems_empty: false,
        rank: (0, 0),
    });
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
        plan: Some(plan),
        width: Width::for_this_mac(),
        root: Mutex::new(None),
    };
    let item = context.run(PendingDir {
        path: root_path.clone(),
        package: is_package_name(&root_name),
        name: root_name,
        cached: Some(cached.root),
        force: false,
        reuse: false,
        seems_empty: false,
        rank: (0, 0),
    });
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(root: &Path, relative: &str, bytes: usize) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![1u8; bytes]).unwrap();
    }

    fn scan_at(root: &Path, width: Width) -> (LensResult, LensSnapshot) {
        let progress = LensProgress::new();
        let result = scan_at_width(root, &LensOptions::default(), &progress, &[], width);
        (result, progress.snapshot())
    }

    fn assert_same(left: &LensItem, right: &LensItem) {
        assert_eq!(left.path, right.path);
        assert_eq!(left.name, right.name, "{}", left.path);
        assert_eq!(
            (left.bytes, left.files, left.folders, left.unreadable),
            (right.bytes, right.files, right.folders, right.unreadable),
            "{}",
            left.path
        );
        assert_eq!(
            (left.is_directory, left.is_package, left.is_aggregate, left.aggregate_count, left.kind),
            (right.is_directory, right.is_package, right.is_aggregate, right.aggregate_count, right.kind),
            "{}",
            left.path
        );
        assert_eq!(left.modified, right.modified, "{}", left.path);
        assert_eq!(left.kind_bytes, right.kind_bytes, "{}", left.path);
        assert_eq!(left.children.len(), right.children.len(), "{}", left.path);
        for (left, right) in left.children.iter().zip(right.children.iter()) {
            assert_same(left, right);
        }
    }

    /// Folders of every shape the walk treats differently: wide, deep, empty,
    /// packages, files above and below each threshold.
    fn varied_tree() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let base = root.path();
        for folder in 0..24 {
            for file in 0..(folder % 7) {
                write(base, &format!("wide/d{folder}/f{file}.txt"), 100 + folder * 31 + file);
            }
            fs::create_dir_all(base.join(format!("wide/d{folder}/empty{folder}"))).unwrap();
        }
        let deep: String = (0..40).map(|level| format!("l{level}/")).collect();
        write(base, &format!("deep/{deep}bottom.bin"), 5_000);
        for file in 0..30 {
            write(base, &format!("many/small{file}.log"), 50 + file * 7);
        }
        write(base, "media/film.MOV", 3_000_000);
        write(base, "media/song.mp3", 1_500_000);
        write(base, "media/huge.dmg", 21 * 1024 * 1024);
        write(base, "Thing.app/Contents/MacOS/thing", 200_000);
        write(base, "Thing.app/Contents/Resources/icon.png", 40_000);
        fs::create_dir_all(base.join("empty/inside/another")).unwrap();
        fs::create_dir(base.join("hollow")).unwrap();
        root
    }

    #[test]
    fn the_map_is_the_same_on_one_thread_or_many() {
        let root = varied_tree();
        let (one, one_progress) = scan_at(root.path(), Width::fixed(1));
        assert!(one.root.files > 100 && one.root.folders > 80);
        assert_eq!(one.largest.len(), 1);
        for width in [Width::fixed(2), Width::fixed(8), Width::new(2, 8), Width::new(4, 8)] {
            for _ in 0..6 {
                let (many, progress) = scan_at(root.path(), width);
                assert_same(&one.root, &many.root);
                assert_eq!(one.largest[0].path, many.largest[0].path);
                assert_eq!(progress.files, one_progress.files);
                assert_eq!(progress.bytes, one_progress.bytes);
                assert_eq!(progress.folders, one_progress.folders);
            }
        }
    }

    #[test]
    fn a_file_with_two_names_is_counted_once_whichever_folder_is_read_first() {
        let root = varied_tree();
        let (before, _) = scan_at(root.path(), Width::fixed(1));
        fs::hard_link(
            root.path().join("media/song.mp3"),
            root.path().join("many/song-again.mp3"),
        )
        .unwrap();
        for width in [Width::fixed(1), Width::fixed(8), Width::new(2, 8)] {
            for _ in 0..6 {
                let (after, progress) = scan_at(root.path(), width);
                assert_eq!(after.root.bytes, before.root.bytes, "its bytes are in the total once");
                assert_eq!(after.root.files, before.root.files + 1);
                assert_eq!(progress.bytes, after.root.bytes);
            }
        }
    }

    #[test]
    fn what_the_scan_counted_is_what_the_map_holds() {
        let root = varied_tree();
        let (result, progress) = scan_at(root.path(), Width::new(2, 4));
        assert_eq!(progress.files, result.root.files);
        assert_eq!(progress.bytes, result.root.bytes);
        assert_eq!(progress.folders, result.root.folders + 1, "the root is a folder too");
        assert_eq!(progress.unreadable, 0);
        assert!(!progress.current.is_empty());
    }

    #[test]
    fn an_empty_folder_is_in_the_map_without_being_opened() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("a/empty")).unwrap();
        fs::create_dir(root.path().join("hollow")).unwrap();
        fs::create_dir(root.path().join("Empty.app")).unwrap();
        write(root.path(), "a/file.bin", 2_000_000);
        let (result, progress) = scan_at(root.path(), Width::fixed(2));
        let tree = &result.root;
        assert_eq!(tree.folders, 4);
        assert_eq!(tree.files, 1);
        assert_eq!(progress.folders, 5);
        let hollow = tree.find(&format!("{}/hollow", tree.path)).unwrap();
        assert!(hollow.is_directory && hollow.children.is_empty());
        assert_eq!((hollow.bytes, hollow.files, hollow.folders, hollow.unreadable), (0, 0, 0, 0));
        assert_eq!(hollow.kind_bytes, vec![0i64; LensKind::ALL.len()]);
        assert_eq!(hollow.modified, None);
        let app = tree.find(&format!("{}/Empty.app", tree.path)).unwrap();
        assert!(app.is_package);
        assert_eq!(app.kind, LensKind::Apps);
        assert!(tree.find(&format!("{}/a/empty", tree.path)).is_some());
    }

    #[test]
    fn a_folder_that_may_not_be_read_is_reported_even_when_it_is_empty() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "open/file.bin", 1000);
        let empty = root.path().join("locked-empty");
        let full = root.path().join("locked-full");
        fs::create_dir(&empty).unwrap();
        write(root.path(), "locked-full/secret.bin", 1000);
        fs::set_permissions(&empty, fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&full, fs::Permissions::from_mode(0o000)).unwrap();
        let (result, progress) = scan_at(root.path(), Width::fixed(2));
        fs::set_permissions(&empty, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&full, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(result.root.unreadable, 2);
        assert_eq!(progress.unreadable, 2);
        assert_eq!(result.unreadable_samples.len(), 2);
        assert_eq!(result.root.files, 1);
    }

    #[test]
    fn a_stored_map_is_not_trusted_where_a_folder_could_not_be_read() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        write(root.path(), "open/a/file.bin", 4_000);
        write(root.path(), "open/b/file.bin", 5_000);
        write(root.path(), "guarded/inner/secret.bin", 3_000_000);
        write(root.path(), "guarded/beside.bin", 1_000);
        let inner = root.path().join("guarded/inner");
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o000)).unwrap();
        let (first, _) = scan_at(root.path(), Width::fixed(2));
        fs::set_permissions(&inner, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(first.root.unreadable, 1);
        assert_eq!(first.root.files, 3);

        // Nothing is reported changed: access was granted, no file was touched.
        let plan = RefreshPlan::from_changes(&first.root.path, &[]);
        let progress = LensProgress::new();
        let again = refresh(root.path(), &LensOptions::default(), &progress, first, &plan);
        assert_eq!(again.root.unreadable, 0);
        assert_eq!(again.root.files, 4);
        assert!(again.root.bytes >= 3_000_000);
        // Read again: the root, the folder above the one that was closed, and
        // that one. The rest came from the stored map.
        assert_eq!(progress.snapshot().folders, 3);
        let (fresh, _) = scan_at(root.path(), Width::fixed(1));
        assert_same(&fresh.root, &again.root);
    }

    #[test]
    fn a_cancelled_scan_ends_at_once_on_any_width() {
        let root = varied_tree();
        for width in [Width::fixed(1), Width::new(4, 8)] {
            let progress = LensProgress::new();
            progress.cancel();
            let result = scan_at_width(root.path(), &LensOptions::default(), &progress, &[], width);
            assert!(result.cancelled);
            assert_eq!(result.root.files, 0);
            assert!(result.root.children.is_empty());
        }
    }

    #[test]
    fn the_walk_says_which_threads_it_used() {
        let root = varied_tree();
        let progress = LensProgress::new();
        assert!(progress.walk_report().is_none());
        let result = scan_at_width(root.path(), &LensOptions::default(), &progress, &[], Width::fixed(3));
        let report = progress.walk_report().unwrap();
        assert_eq!((report.lean, report.wide), (3, 3));
        assert!(report.threads >= 1 && report.threads <= 3);
        // Empty folders are settled by their parent and are no job of their own.
        assert!(report.jobs >= 1 && report.jobs <= result.root.folders as u64 + 1);
    }

    #[test]
    fn the_kind_of_a_file_does_not_depend_on_the_case_of_its_extension() {
        assert_eq!(LensKind::classify("Film.MOV", false), LensKind::Video);
        assert_eq!(LensKind::classify("film.mov", false), LensKind::Video);
        assert_eq!(LensKind::classify("archive.tar.GZ", false), LensKind::Archives);
        assert_eq!(LensKind::classify("Photos Library.PhotosLibrary", true), LensKind::Images);
        assert_eq!(LensKind::classify("Xcode.app", true), LensKind::Apps);
        assert_eq!(LensKind::classify("Xcode.app", false), LensKind::Other);
        assert_eq!(LensKind::classify("no-extension", false), LensKind::Other);
        assert_eq!(LensKind::classify(".hidden", false), LensKind::Other);
        assert_eq!(LensKind::classify("odd.", false), LensKind::Other);
        assert_eq!(LensKind::classify("x.averyveryverylongextension", false), LensKind::Other);
        // The Kelvin sign lowers to an ordinary k, as it did when every
        // extension was lowered in a string of its own.
        assert_eq!(LensKind::classify("driver.\u{212A}ext", true), LensKind::Apps);
        assert!(is_package_name("Thing.APP"));
        assert!(is_package_name("notes.rtfd"));
        assert!(!is_package_name("Thing.application"));
        assert!(!is_package_name("app"));
    }

    #[test]
    fn only_the_largest_small_files_keep_their_names() {
        let mut small = Vec::new();
        let mut folded = Folded::default();
        for (name, bytes) in [("c", 5), ("a", 9), ("b", 9), ("d", 1), ("e", 7)] {
            offer_small(&mut small, &mut folded, 3, name, LensKind::Other, bytes, None);
        }
        let kept: Vec<(&str, i64)> = small.iter().map(|file| (file.name.as_str(), file.bytes)).collect();
        assert_eq!(kept, vec![("a", 9), ("b", 9), ("e", 7)]);
        assert_eq!((folded.count, folded.bytes, folded.files), (2, 6, 2));
        let mut none = Vec::new();
        let mut all = Folded::default();
        offer_small(&mut none, &mut all, 0, "x", LensKind::Other, 4, None);
        assert!(none.is_empty());
        assert_eq!((all.count, all.bytes), (1, 4));
    }
}
