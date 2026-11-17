//! Finds files and folders by what they are: the large ones, the ones with
//! certain extensions, the folders with nothing in them, and how the room is
//! shared among kinds of file.
//!
//! One walk does it, on the pool the map uses, and says what it finds while
//! it goes. What is hidden is left alone, and so is what is inside a package:
//! an app or a photo library is one thing to the person looking at the list.

use crate::date::Date;
use crate::fastwalk::{self, COMMON_MASK, FILE_MASK};
use crate::file_sizer;
use crate::lens_tree::is_package_name;
use crate::safety;
use crate::walk_pool::{self, Width};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

/// Finder does not show a file with this flag.
const UF_HIDDEN: u32 = 0x0000_8000;
/// The contents are not on this Mac; opening the folder would fetch them.
const SF_DATALESS: u32 = 0x4000_0000;
/// What Finder leaves in a folder that is otherwise empty.
const FINDER_LEFTOVERS: [&str; 3] = [".DS_Store", ".localized", "Icon\r"];

/// Something the walk found.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub path: String,
    /// The room it takes on disk; for a folder, with everything in it.
    pub bytes: i64,
    pub is_directory: bool,
    /// One for a file; for a folder, the files in it.
    pub files: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<Date>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created: Option<Date>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accessed: Option<Date>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<Date>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<&'static str>,
}

impl Found {
    fn file(path: &Path, bytes: i64, modified: Option<Date>) -> Found {
        let times = fastwalk::file_times(path);
        Found {
            path: path.to_string_lossy().into_owned(),
            bytes,
            is_directory: false,
            files: 1,
            modified,
            created: times.created,
            accessed: times.accessed,
            added: times.added,
            note: None,
        }
    }

    fn folder(path: &Path, bytes: i64, files: i64, modified: Option<Date>) -> Found {
        Found {
            is_directory: true,
            files,
            ..Found::file(path, bytes, modified)
        }
    }
}

/// What to look for.
pub enum Wanted {
    /// Files that take at least this much room.
    Large { min_bytes: i64 },
    /// Files and folders whose name ends in one of these (lower case).
    Extensions(HashSet<String>),
    /// Folders that hold nothing, or only what Finder leaves behind, and
    /// that may be removed.
    Empty { home: String },
    /// Every file, counted by kind.
    Kinds(Kinds),
}

/// How files are sorted into kinds.
pub struct Kinds {
    /// The kind of each extension (lower case).
    pub of_extension: HashMap<String, String>,
    /// The kind of everything else.
    pub other: String,
    /// Files taking less room than this are counted and not listed.
    pub keep_bytes: i64,
    /// How many files of a kind are listed, the largest first.
    pub keep: usize,
}

pub struct Options {
    pub roots: Vec<PathBuf>,
    /// Folders that are not entered.
    pub skip: HashSet<PathBuf>,
    /// The walk ends after this many files and folders.
    pub limit: u64,
    pub width: Width,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct KindStat {
    pub bytes: i64,
    pub count: i64,
}

impl KindStat {
    fn add(&mut self, bytes: i64) {
        self.bytes += bytes;
        self.count += 1;
    }

    fn merge(&mut self, other: KindStat) {
        self.bytes += other.bytes;
        self.count += other.count;
    }
}

/// The room files take, by kind and by extension, and the largest of each
/// kind.
#[derive(Debug, Default, Serialize)]
pub struct KindReport {
    pub stats: BTreeMap<String, KindStat>,
    /// By extension; files without one are under `(none)`.
    pub extensions: BTreeMap<String, KindStat>,
    pub files: BTreeMap<String, Vec<Found>>,
}

/// How far a walk has got, read while it runs.
#[derive(Default)]
pub struct Progress {
    scanned: AtomicU64,
    matched: AtomicU64,
    stop: AtomicBool,
    limited: AtomicBool,
    current: Mutex<String>,
}

impl Progress {
    pub fn scanned(&self) -> u64 {
        self.scanned.load(Ordering::Relaxed)
    }

    pub fn matched(&self) -> u64 {
        self.matched.load(Ordering::Relaxed)
    }

    /// The folder a worker read last.
    pub fn current(&self) -> String {
        self.current.lock().map(|text| text.clone()).unwrap_or_default()
    }

    /// Whether the walk ended at its limit, with more left unread.
    pub fn limited(&self) -> bool {
        self.limited.load(Ordering::Relaxed)
    }

    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// A file of a kind that may be listed, before its other times are read.
struct Kept {
    path: PathBuf,
    bytes: i64,
    modified: Option<Date>,
}

#[derive(Default)]
struct KindTotals {
    stats: HashMap<String, KindStat>,
    extensions: HashMap<String, KindStat>,
    kept: HashMap<String, Vec<Kept>>,
}

impl KindTotals {
    /// Keeps the largest `keep` of a kind once the list has grown well past
    /// that, so a walk of millions of files holds thousands.
    fn trim(list: &mut Vec<Kept>, keep: usize) {
        list.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
        list.truncate(keep);
    }
}

fn lower_extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// What one folder's listing held.
#[derive(Default)]
struct Listed {
    folders: Vec<PathBuf>,
    /// Entries that are not Finder's leftovers, hidden ones included.
    contents: u64,
    /// Entries of any sort.
    entries: u64,
    large: Vec<(PathBuf, i64, Option<Date>)>,
    named: Vec<(PathBuf, bool, i64, Option<Date>)>,
    stats: HashMap<String, KindStat>,
    extensions: HashMap<String, KindStat>,
    kept: Vec<(String, Kept)>,
    seen: u64,
}

/// Walks `options.roots` for `wanted`. `on_found` is called, from whichever
/// thread found it, for each match of the first three kinds of search; the
/// fourth answers with its report. A cancelled walk answers with what it had.
pub fn find(
    options: &Options,
    wanted: &Wanted,
    progress: &Progress,
    on_found: &(dyn Fn(Found) + Sync),
) -> Option<KindReport> {
    let totals = Mutex::new(KindTotals::default());
    let roots: HashSet<&PathBuf> = options.roots.iter().collect();

    for root in &options.roots {
        if progress.stopped() {
            break;
        }
        walk_pool::run(options.width, root.clone(), |hand, folder: PathBuf| {
            if progress.stopped() {
                return;
            }
            let Ok(fd) = fastwalk::open_dir(&folder) else {
                return;
            };
            let mut listed = Listed::default();
            let read = fastwalk::visit_dir(fd, COMMON_MASK, FILE_MASK, |entry| {
                let name = String::from_utf8_lossy(entry.name);
                listed.entries += 1;
                if !FINDER_LEFTOVERS.contains(&name.as_ref()) {
                    listed.contents += 1;
                }
                if entry.entry_error || name.starts_with('.') || entry.flags & UF_HIDDEN != 0 {
                    return;
                }
                listed.seen += 1;
                if entry.is_symlink {
                    return;
                }
                let path = folder.join(name.as_ref());
                if entry.is_dir {
                    if options.skip.contains(&path) {
                        return;
                    }
                    if let Wanted::Extensions(extensions) = wanted {
                        if extensions.contains(&lower_extension(&name)) {
                            listed.named.push((path.clone(), true, 0, entry.modified));
                        }
                    }
                    if !is_package_name(&name) && entry.flags & SF_DATALESS == 0 {
                        listed.folders.push(path);
                    }
                    return;
                }
                match wanted {
                    Wanted::Large { min_bytes } => {
                        if entry.alloc_size >= *min_bytes {
                            listed.large.push((path, entry.alloc_size, entry.modified));
                        }
                    }
                    Wanted::Extensions(extensions) => {
                        if extensions.contains(&lower_extension(&name)) {
                            listed
                                .named
                                .push((path, false, entry.alloc_size, entry.modified));
                        }
                    }
                    Wanted::Empty { .. } => {}
                    Wanted::Kinds(kinds) => {
                        let extension = lower_extension(&name);
                        let kind = kinds.of_extension.get(&extension).unwrap_or(&kinds.other);
                        match listed.stats.get_mut(kind) {
                            Some(stat) => stat.add(entry.alloc_size),
                            None => {
                                listed.stats.insert(
                                    kind.clone(),
                                    KindStat { bytes: entry.alloc_size, count: 1 },
                                );
                            }
                        }
                        if entry.alloc_size >= kinds.keep_bytes {
                            listed.kept.push((
                                kind.clone(),
                                Kept { path, bytes: entry.alloc_size, modified: entry.modified },
                            ));
                        }
                        let key = if extension.is_empty() { "(none)".to_string() } else { extension };
                        listed.extensions.entry(key).or_default().add(entry.alloc_size);
                    }
                }
            });
            fastwalk::close(fd);
            if read.is_err() {
                return;
            }

            // The listing is closed: what follows may read the disk again.
            let mut matched = 0u64;
            for (path, bytes, modified) in listed.large.drain(..) {
                matched += 1;
                on_found(Found::file(&path, bytes, modified));
            }
            for (path, is_folder, bytes, modified) in listed.named.drain(..) {
                matched += 1;
                if is_folder {
                    let size = file_sizer::measure(&path);
                    on_found(Found::folder(&path, size.bytes, size.files as i64, modified));
                } else {
                    on_found(Found::file(&path, bytes, modified));
                }
            }
            if let Wanted::Empty { home } = wanted {
                if listed.contents == 0 && !roots.contains(&folder) {
                    let resolved = safety::resolve(&folder.to_string_lossy());
                    if safety::removal_refusal(&resolved, home).is_none() {
                        matched += 1;
                        on_found(Found {
                            note: Some(if listed.entries == 0 {
                                "Empty"
                            } else {
                                "Only Finder metadata"
                            }),
                            ..Found::folder(&folder, 0, 0, None)
                        });
                    }
                }
            }
            if let Wanted::Kinds(kinds) = wanted {
                matched += listed.seen - listed.folders.len() as u64;
                if let Ok(mut totals) = totals.lock() {
                    for (kind, stat) in listed.stats.drain() {
                        totals.stats.entry(kind).or_default().merge(stat);
                    }
                    for (extension, stat) in listed.extensions.drain() {
                        totals.extensions.entry(extension).or_default().merge(stat);
                    }
                    for (kind, kept) in listed.kept.drain(..) {
                        let list = totals.kept.entry(kind).or_default();
                        list.push(kept);
                        if list.len() > kinds.keep.max(64) * 4 {
                            KindTotals::trim(list, kinds.keep);
                        }
                    }
                }
            }

            if matched > 0 {
                progress.matched.fetch_add(matched, Ordering::Relaxed);
            }
            let scanned = progress.scanned.fetch_add(listed.seen, Ordering::Relaxed) + listed.seen;
            if let Ok(mut current) = progress.current.lock() {
                current.clear();
                current.push_str(&folder.to_string_lossy());
            }
            if scanned > options.limit {
                progress.limited.store(true, Ordering::Relaxed);
                progress.cancel();
                return;
            }
            for sub in listed.folders {
                hand.push(sub);
            }
        });
    }

    let Wanted::Kinds(kinds) = wanted else {
        return None;
    };
    let totals = totals.into_inner().unwrap_or_default();
    let mut report = KindReport {
        stats: totals.stats.into_iter().collect(),
        extensions: totals.extensions.into_iter().collect(),
        files: BTreeMap::new(),
    };
    for (kind, mut kept) in totals.kept {
        KindTotals::trim(&mut kept, kinds.keep);
        report.files.insert(
            kind,
            kept.iter()
                .map(|file| Found::file(&file.path, file.bytes, file.modified))
                .collect(),
        );
    }
    Some(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Tree {
        _guard: tempfile::TempDir,
        root: PathBuf,
    }

    impl Tree {
        fn new() -> Tree {
            let guard = tempfile::tempdir().unwrap();
            let root = fs::canonicalize(guard.path()).unwrap().join("home");
            fs::create_dir_all(&root).unwrap();
            Tree { _guard: guard, root }
        }

        fn write(&self, relative: &str, bytes: usize) -> PathBuf {
            let path = self.root.join(relative);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, vec![9u8; bytes]).unwrap();
            path
        }

        fn folder(&self, relative: &str) -> PathBuf {
            let path = self.root.join(relative);
            fs::create_dir_all(&path).unwrap();
            path
        }

        fn options(&self) -> Options {
            Options {
                roots: vec![self.root.clone()],
                skip: [self.root.join("Library"), self.root.join(".Trash")]
                    .into_iter()
                    .collect(),
                limit: 3_000_000,
                width: Width::fixed(3),
            }
        }

        fn found(&self, options: &Options, wanted: &Wanted) -> (Vec<Found>, Option<KindReport>, Progress) {
            let progress = Progress::default();
            let out = Mutex::new(Vec::new());
            let report = find(options, wanted, &progress, &|found| out.lock().unwrap().push(found));
            let mut found = out.into_inner().unwrap();
            found.sort_by(|a, b| a.path.cmp(&b.path));
            (found, report, progress)
        }

        fn names(&self, found: &[Found]) -> Vec<String> {
            let prefix = format!("{}/", self.root.display());
            found
                .iter()
                .map(|item| item.path.trim_start_matches(&prefix).to_string())
                .collect()
        }
    }

    #[test]
    fn large_files_are_found_and_hidden_and_packaged_ones_are_not() {
        let tree = Tree::new();
        tree.write("Movies/film.mov", 300_000);
        tree.write("Movies/deep/er/clip.mov", 200_000);
        tree.write("Movies/small.txt", 1_000);
        tree.write("Movies/.hidden/secret.mov", 300_000);
        tree.write(".cache/blob.bin", 300_000);
        tree.write("Apps/Thing.app/Contents/big.bin", 300_000);
        tree.write("Library/Caches/blob.bin", 300_000);
        tree.write(".Trash/gone.bin", 300_000);
        std::os::unix::fs::symlink(tree.root.join("Movies/film.mov"), tree.root.join("Movies/link.mov"))
            .unwrap();

        let (found, report, progress) = tree.found(&tree.options(), &Wanted::Large { min_bytes: 100_000 });
        assert!(report.is_none());
        assert_eq!(tree.names(&found), ["Movies/deep/er/clip.mov", "Movies/film.mov"]);
        let film = &found[1];
        assert!(film.bytes >= 300_000 && !film.is_directory && film.files == 1);
        assert!(film.modified.is_some() && film.created.is_some() && film.accessed.is_some());
        assert_eq!(progress.matched(), 2);
        assert!(progress.scanned() >= 6);
        assert!(!progress.limited());
    }

    #[test]
    fn a_root_is_read_even_where_it_would_otherwise_be_passed_over() {
        let tree = Tree::new();
        tree.write("Library/Caches/blob.bin", 300_000);
        let mut options = tree.options();
        options.roots = vec![tree.root.join("Library")];
        let (found, _, _) = tree.found(&options, &Wanted::Large { min_bytes: 100_000 });
        assert_eq!(tree.names(&found), ["Library/Caches/blob.bin"]);
    }

    #[test]
    fn files_and_folders_are_found_by_extension_and_a_folder_is_measured() {
        let tree = Tree::new();
        tree.write("Downloads/a.ZIP", 5_000);
        tree.write("Downloads/b.dmg", 7_000);
        tree.write("Downloads/notes.txt", 7_000);
        tree.write("Downloads/Disk.sparseimage/band1", 40_000);
        tree.write("Downloads/Disk.sparseimage/band2", 40_000);
        tree.write("Downloads/Disk.sparseimage/inner.zip", 4_000);
        let extensions: HashSet<String> = ["zip", "dmg", "sparseimage"].iter().map(|e| e.to_string()).collect();

        let (found, _, _) = tree.found(&tree.options(), &Wanted::Extensions(extensions));
        assert_eq!(
            tree.names(&found),
            [
                "Downloads/Disk.sparseimage",
                "Downloads/Disk.sparseimage/inner.zip",
                "Downloads/a.ZIP",
                "Downloads/b.dmg"
            ]
        );
        let image = &found[0];
        assert!(image.is_directory);
        assert_eq!(image.files, 3);
        assert!(image.bytes >= 84_000);
    }

    #[test]
    fn empty_folders_are_found_and_the_ones_a_home_is_made_of_are_kept() {
        let tree = Tree::new();
        tree.folder("Documents/old/empty");
        tree.write("Documents/old/finder/.DS_Store", 10);
        tree.write("Documents/old/dotfile/.keep", 10);
        tree.write("Documents/old/full/a.txt", 10);
        tree.folder("Movies");
        tree.folder("Library/Caches/empty");
        tree.folder("Documents/Thing.app");
        tree.folder("Documents/.hidden/empty");
        let home = tree.root.to_string_lossy().into_owned();

        let (found, _, _) = tree.found(&tree.options(), &Wanted::Empty { home });
        assert_eq!(tree.names(&found), ["Documents/old/empty", "Documents/old/finder"]);
        assert_eq!(found[0].note, Some("Empty"));
        assert_eq!(found[1].note, Some("Only Finder metadata"));
        assert!(found.iter().all(|item| item.is_directory && item.bytes == 0 && item.files == 0));
    }

    #[test]
    fn files_are_counted_by_kind_and_the_largest_of_each_are_listed() {
        let tree = Tree::new();
        tree.write("Movies/a.mov", 300_000);
        tree.write("Movies/b.MOV", 200_000);
        tree.write("Movies/c.mp4", 100_000);
        tree.write("Movies/tiny.mov", 10);
        tree.write("Docs/a.pdf", 50_000);
        tree.write("Docs/README", 20_000);
        tree.write("Docs/.hidden.pdf", 50_000);
        let kinds = Kinds {
            of_extension: [("mov", "video"), ("mp4", "video"), ("pdf", "documents")]
                .iter()
                .map(|(e, k)| (e.to_string(), k.to_string()))
                .collect(),
            other: "other".to_string(),
            keep_bytes: 40_000,
            keep: 2,
        };

        let (found, report, progress) = tree.found(&tree.options(), &Wanted::Kinds(kinds));
        assert!(found.is_empty());
        let report = report.unwrap();
        assert_eq!(report.stats["video"].count, 4);
        assert!(report.stats["video"].bytes >= 600_010);
        assert_eq!(report.stats["documents"].count, 1);
        assert_eq!(report.stats["other"].count, 1);
        assert_eq!(report.extensions["mov"].count, 3);
        assert_eq!(report.extensions["(none)"].count, 1);
        assert_eq!(tree.names(&report.files["video"]), ["Movies/a.mov", "Movies/b.MOV"]);
        assert_eq!(tree.names(&report.files["documents"]), ["Docs/a.pdf"]);
        assert!(!report.files.contains_key("other"));
        assert!(report.files["video"][0].created.is_some());
        assert_eq!(progress.matched(), 6);
    }

    #[test]
    fn a_walk_ends_at_its_limit_and_says_so() {
        let tree = Tree::new();
        for folder in 0..20 {
            for file in 0..20 {
                tree.write(&format!("d{}/f{}.bin", folder, file), 10);
            }
        }
        let mut options = tree.options();
        options.limit = 100;
        options.width = Width::fixed(1);
        let (_, _, progress) = tree.found(&options, &Wanted::Large { min_bytes: 1 << 40 });
        assert!(progress.limited());
        assert!(progress.scanned() < 420);
    }
}
