//! Repeat-scan support for `maclean lens`.
//!
//! A scan stores the map it produced together with a point in the volume's
//! FSEvents journal captured *before* the scan started. On the next run the
//! journal is replayed from that point: no events means the stored map is
//! served as-is, reported paths are rescanned and patched in, and a dropped or
//! reset journal means a full scan. Because every uncertain case falls back to
//! the walk, the cached answer stays exactly equal to a fresh one, which the
//! hidden verify mode checks.

use crate::date::Date;
use crate::lens_archive;
use crate::lens_tree::{LensOptions, LensProgress, LensResult, RefreshPlan};
use std::path::Path;
use std::time::Instant;

/// Identity of the FSEvents journal that covers a path. The UUID changes when
/// the journal is discarded, so an event id from an old journal is never
/// replayed against the new one.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    pub device: u64,
    pub uuid: String,
    /// Most recently generated event id, captured before the scan started.
    pub event_id: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    /// The journal only proves that something inside this subtree changed.
    pub deep: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    pub full: bool,
    pub paths: Vec<Change>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryError {
    Unavailable,
    Dropped,
    Timeout,
}

/// What the cache needs from the platform.
pub trait EventSource {
    /// Lets the daemon hand over events it is still holding, so a marker taken
    /// afterwards covers them.
    fn flush(&self, path: &Path) {
        let _ = path;
    }

    /// Journal identity and the current event id for `path`, read before a
    /// scan. `None` means no trustworthy journal, which forces a full scan.
    fn journal(&self, path: &Path) -> Option<Journal>;

    /// Paths that changed after `since`, with enough detail to decide whether
    /// the whole subtree has to be walked again.
    fn changes_since(&self, path: &Path, since: u64) -> Result<Changes, HistoryError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheOutcome {
    /// The stored map was still valid and was served.
    Hit,
    /// The stored map was patched with the reported changes and rewritten.
    Refresh,
    /// No usable map: scan the tree.
    Miss,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissReason {
    NoSnapshot,
    Corrupt,
    ShapeChanged,
    JournalUnavailable,
    VolumeChanged,
    MarkerMissing,
    HistoryUnavailable,
    HistoryDropped,
    HistoryTimeout,
    RootChanged,
}

impl MissReason {
    pub fn text(self) -> &'static str {
        match self {
            MissReason::NoSnapshot => "no snapshot",
            MissReason::Corrupt => "snapshot unreadable",
            MissReason::ShapeChanged => "snapshot was taken with different limits",
            MissReason::JournalUnavailable => "volume journal unavailable",
            MissReason::VolumeChanged => "volume journal changed",
            MissReason::MarkerMissing => "snapshot has no journal marker",
            MissReason::HistoryUnavailable => "journal history unavailable",
            MissReason::HistoryDropped => "journal dropped events",
            MissReason::HistoryTimeout => "journal replay timed out",
            MissReason::RootChanged => "scan root changed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct CacheReport {
    pub outcome: CacheOutcome,
    pub reason: Option<MissReason>,
    /// Directories walked again after a journal replay.
    pub rescanned: usize,
    /// The paths those rescans were rooted at, for diagnostics.
    pub rescanned_roots: Vec<String>,
    /// Journal point to store with a rewritten snapshot. Captured after the
    /// replay, so events the replay already accounted for are not replayed
    /// again next time.
    pub journal: Option<Journal>,
    pub elapsed: f64,
}

impl CacheReport {
    fn miss(reason: MissReason, started: Instant) -> CacheReport {
        CacheReport {
            outcome: CacheOutcome::Miss,
            reason: Some(reason),
            rescanned: 0,
            rescanned_roots: Vec::new(),
            journal: None,
            elapsed: started.elapsed().as_secs_f64(),
        }
    }
}

pub struct LoadRequest<'a> {
    pub root: &'a str,
    pub options: &'a LensOptions,
    /// Depth the caller will render. A hit reads only this many levels.
    pub depth: i64,
    /// Verify mode compares the whole map, so it needs every level.
    pub full: bool,
}

/// Serves the stored map for `request.root`, patching in journal changes.
///
/// `journal` must have been captured before the scan that follows, so changes
/// made during the run are replayed by the next one. Every uncertain case
/// returns `Miss`, and the caller walks the tree.
pub fn load(
    source: &dyn EventSource,
    request: &LoadRequest,
    progress: &LensProgress,
    keep: usize,
) -> (CacheReport, Option<LensResult>) {
    let started = Instant::now();
    let url = lens_archive::file_for(request.root);
    let Some(header) = lens_archive::header_at(&url) else {
        return (CacheReport::miss(MissReason::NoSnapshot, started), None);
    };
    if header.root != request.root {
        return (CacheReport::miss(MissReason::Corrupt, started), None);
    }
    if header.options != *request.options {
        return (CacheReport::miss(MissReason::ShapeChanged, started), None);
    }
    let Some(marker) = header.journal.clone() else {
        return (CacheReport::miss(MissReason::MarkerMissing, started), None);
    };
    source.flush(Path::new(request.root));
    let Some(journal) = source.journal(Path::new(request.root)) else {
        return (CacheReport::miss(MissReason::JournalUnavailable, started), None);
    };
    if marker.event_id == 0 || journal.event_id == 0 {
        return (CacheReport::miss(MissReason::MarkerMissing, started), None);
    }
    if marker.uuid != journal.uuid || marker.device != journal.device {
        return (CacheReport::miss(MissReason::VolumeChanged, started), None);
    }

    let changes = match source.changes_since(Path::new(request.root), marker.event_id) {
        Ok(changes) => changes,
        Err(HistoryError::Unavailable) => {
            return (CacheReport::miss(MissReason::HistoryUnavailable, started), None)
        }
        Err(HistoryError::Dropped) => {
            return (CacheReport::miss(MissReason::HistoryDropped, started), None)
        }
        Err(HistoryError::Timeout) => {
            return (CacheReport::miss(MissReason::HistoryTimeout, started), None)
        }
    };
    if changes.full {
        return (CacheReport::miss(MissReason::RootChanged, started), None);
    }
    // The replay above flushed the journal, so an id read now covers every
    // change the snapshot has just accounted for.
    let refreshed_journal = source.journal(Path::new(request.root));
    let plan = RefreshPlan::from_changes(request.root, &changes.paths);
    if plan.is_full() {
        return (CacheReport::miss(MissReason::RootChanged, started), None);
    }

    if plan.is_empty() {
        let depth = if request.full { i64::MAX } else { request.depth };
        let Some(mut result) = lens_archive::read_depth(&url, depth) else {
            return (CacheReport::miss(MissReason::Corrupt, started), None);
        };
        // The summary line reports how long this run took, not the scan that
        // first filled the cache.
        result.duration = started.elapsed().as_secs_f64();
        return (
            CacheReport {
                outcome: CacheOutcome::Hit,
                reason: None,
                rescanned: 0,
                rescanned_roots: Vec::new(),
                journal: None,
                elapsed: started.elapsed().as_secs_f64(),
            },
            Some(result),
        );
    }

    let Some(cached) = lens_archive::read(&url) else {
        return (CacheReport::miss(MissReason::Corrupt, started), None);
    };
    let rescanned_roots: Vec<String> = plan
        .rescan_roots()
        .into_iter()
        .map(|path| path.to_string())
        .collect();
    let rescanned = rescanned_roots.len();
    let result =
        crate::lens_tree::refresh(Path::new(request.root), request.options, progress, cached, &plan);
    // The new marker was read after the replay and before this refresh, so
    // changes made while the walk runs get a later id and are replayed next
    // time, while the events just applied are not.
    let stored_journal = refreshed_journal.clone().unwrap_or_else(|| journal.clone());
    lens_archive::write_snapshot(&result, Date::now(), keep, &stored_journal, request.options);
    (
        CacheReport {
            outcome: CacheOutcome::Refresh,
            reason: None,
            rescanned,
            rescanned_roots,
            journal: Some(stored_journal),
            elapsed: started.elapsed().as_secs_f64(),
        },
        Some(result),
    )
}

/// Compares the whole map: totals, every node's path, kind, flags, bytes,
/// counts, timestamps and kind totals, then the largest-file list.
pub fn same_result(left: &LensResult, right: &LensResult) -> Result<(), String> {
    if left.root.bytes != right.root.bytes {
        return Err(format!(
            "total bytes differ: {} vs {}",
            left.root.bytes, right.root.bytes
        ));
    }
    if left.root.files != right.root.files {
        return Err(format!(
            "file count differs: {} vs {}",
            left.root.files, right.root.files
        ));
    }
    if left.root.folders != right.root.folders {
        return Err(format!(
            "folder count differs: {} vs {}",
            left.root.folders, right.root.folders
        ));
    }
    compare_items(&left.root, &right.root)?;
    if left.largest.len() != right.largest.len() {
        return Err(format!(
            "largest-file count differs: {} vs {}",
            left.largest.len(),
            right.largest.len()
        ));
    }
    for (left_file, right_file) in left.largest.iter().zip(right.largest.iter()) {
        if left_file.path != right_file.path || left_file.bytes != right_file.bytes {
            return Err(format!(
                "largest file differs: {} ({} B) vs {} ({} B)",
                left_file.path, left_file.bytes, right_file.path, right_file.bytes
            ));
        }
    }
    Ok(())
}

fn compare_items(
    left: &crate::lens_tree::LensItem,
    right: &crate::lens_tree::LensItem,
) -> Result<(), String> {
    if left.path != right.path {
        return Err(format!("path differs: {} vs {}", left.path, right.path));
    }
    if left.bytes != right.bytes
        || left.files != right.files
        || left.folders != right.folders
        || left.is_directory != right.is_directory
        || left.is_package != right.is_package
        || left.kind != right.kind
    {
        return Err(format!(
            "node differs: {} ({} B / {} files) vs ({} B / {} files)",
            left.path, left.bytes, left.files, right.bytes, right.files
        ));
    }
    if left.modified != right.modified {
        return Err(format!("modified time differs at {}", left.path));
    }
    if left.kind_bytes != right.kind_bytes {
        return Err(format!("kind totals differ at {}", left.path));
    }
    if left.unreadable != right.unreadable {
        return Err(format!("unreadable count differs at {}", left.path));
    }
    if left.is_aggregate != right.is_aggregate || left.aggregate_count != right.aggregate_count {
        return Err(format!("aggregate differs at {}", left.path));
    }
    if left.children.len() != right.children.len() {
        return Err(format!(
            "child count differs at {}: {} vs {}",
            left.path,
            left.children.len(),
            right.children.len()
        ));
    }
    for (left_child, right_child) in left.children.iter().zip(right.children.iter()) {
        compare_items(left_child, right_child)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fake {
        journal: Option<Journal>,
        changes: Result<Changes, HistoryError>,
    }

    impl Fake {
        fn quiet(event_id: u64) -> Fake {
            Fake {
                journal: Some(Journal {
                    device: 1,
                    uuid: "vol-1".to_string(),
                    event_id,
                }),
                changes: Ok(Changes::default()),
            }
        }

        fn with(changes: Changes) -> Fake {
            Fake {
                journal: Some(Journal {
                    device: 1,
                    uuid: "vol-1".to_string(),
                    event_id: 10,
                }),
                changes: Ok(changes),
            }
        }
    }

    impl EventSource for Fake {
        fn journal(&self, _path: &Path) -> Option<Journal> {
            self.journal.clone()
        }

        fn changes_since(&self, _path: &Path, since: u64) -> Result<Changes, HistoryError> {
            if since == 0 {
                return Err(HistoryError::Unavailable);
            }
            self.changes.clone()
        }
    }

    // `MACLEAN_LENS_CACHE` is process-wide, so these tests take a lock instead
    // of racing each other for it.
    static CACHE_ENV: Mutex<()> = Mutex::new(());

    fn with_cache<T>(body: impl FnOnce(&Path) -> T) -> T {
        let _guard = CACHE_ENV
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let previous = std::env::var("MACLEAN_LENS_CACHE").ok();
        std::env::set_var("MACLEAN_LENS_CACHE", dir.path());
        let value = body(dir.path());
        match previous {
            Some(value) => std::env::set_var("MACLEAN_LENS_CACHE", value),
            None => std::env::remove_var("MACLEAN_LENS_CACHE"),
        }
        value
    }

    fn scanned_tree(dir: &Path) -> LensResult {
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/big.bin"), vec![7u8; 200_000]).unwrap();
        std::fs::write(dir.join("a/b/small.txt"), b"hello").unwrap();
        crate::lens_tree::scan(
            dir,
            &Default::default(),
            &crate::lens_tree::LensProgress::new(),
        )
    }

    fn store(result: &LensResult) {
        let journal = Journal {
            device: 1,
            uuid: "vol-1".to_string(),
            event_id: 5,
        };
        lens_archive::write_snapshot(
            result,
            crate::date::Date::now(),
            8,
            &journal,
            &LensOptions::default(),
        )
        .unwrap();
    }

    fn load_plain(source: &dyn EventSource, root: &str) -> (CacheReport, Option<LensResult>) {
        let options = LensOptions::default();
        load(
            source,
            &LoadRequest {
                root,
                options: &options,
                depth: 3,
                full: false,
            },
            &LensProgress::new(),
            8,
        )
    }

    #[test]
    fn hits_only_when_nothing_changed() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            let result = scanned_tree(tree.path());
            store(&result);

            let (report, cached) = load_plain(&Fake::quiet(10), &root);
            assert_eq!(report.outcome, CacheOutcome::Hit);
            let cached = cached.expect("cached map");
            same_result(&result, &cached).unwrap();

            let changed = Fake::with(Changes {
                full: false,
                paths: vec![Change {
                    path: format!("{}/a/b/small.txt", root),
                    deep: false,
                }],
            });
            let (report, _) = load_plain(&changed, &root);
            assert_eq!(report.outcome, CacheOutcome::Refresh);
            assert_eq!(report.rescanned, 1);
        });
    }

    #[test]
    fn falls_back_when_history_is_unavailable() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            store(&scanned_tree(tree.path()));
            let mut fake = Fake::quiet(10);
            fake.changes = Err(HistoryError::Timeout);
            let (report, _) = load_plain(&fake, &root);
            assert_eq!(report.outcome, CacheOutcome::Miss);
            assert_eq!(report.reason, Some(MissReason::HistoryTimeout));
        });
    }

    #[test]
    fn falls_back_on_volume_change_and_missing_marker() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            store(&scanned_tree(tree.path()));

            let mut fake = Fake::quiet(10);
            fake.journal = Some(Journal {
                device: 1,
                uuid: "vol-2".to_string(),
                event_id: 10,
            });
            let (report, _) = load_plain(&fake, &root);
            assert_eq!(report.reason, Some(MissReason::VolumeChanged));

            let mut fake = Fake::quiet(10);
            fake.journal = None;
            let (report, _) = load_plain(&fake, &root);
            assert_eq!(report.reason, Some(MissReason::JournalUnavailable));
        });
    }

    #[test]
    fn root_change_forces_a_full_scan() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            store(&scanned_tree(tree.path()));
            let fake = Fake::with(Changes {
                full: true,
                paths: Vec::new(),
            });
            let (report, _) = load_plain(&fake, &root);
            assert_eq!(report.reason, Some(MissReason::RootChanged));
        });
    }

    #[test]
    fn same_result_detects_a_changed_total() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let left = scanned_tree(tree.path());
            let right = left.clone();
            same_result(&left, &right).unwrap();

            let mut altered = left.clone();
            altered.root.bytes += 1;
            assert!(same_result(&left, &altered).is_err());
        });
    }
}
