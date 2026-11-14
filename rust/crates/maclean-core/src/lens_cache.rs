//! Repeat-scan support for `maclean lens`.
//!
//! A scan stores the map it produced together with the volume's FSEvents
//! history point it was taken at. On the next run the cache is reused only
//! when the event source can prove that nothing on the volume changed since
//! that point; anything else falls back to a full scan. That keeps the fast
//! path exactly equal to a fresh scan by construction, which the hidden
//! verify mode checks by running both.

use crate::lens_archive;
use crate::lens_tree::LensResult;
use std::fs;
use std::path::{Path, PathBuf};

/// Where a cached map came from. Written next to the archive so a stale or
/// foreign map is never served.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Marker {
    pub root: String,
    pub device: u64,
    pub volume_uuid: String,
    /// Last FSEvents id on the volume before this scan started.
    pub event_id: u64,
}

/// What the cache needs from the platform.
pub trait EventSource {
    /// Stable identity of the volume holding `path`, if it can be read.
    fn volume_uuid(&self, path: &Path) -> Option<String>;

    /// Last event id recorded on the volume before now. `None` means the
    /// journal is unavailable or empty, which forces a full scan.
    fn current_event_id(&self, path: &Path) -> Option<u64>;

    /// Paths that changed after `since`, or `None` when the history needed to
    /// answer is no longer available.
    fn changes_since(&self, path: &Path, since: u64) -> Option<Vec<String>>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheOutcome {
    /// The stored map was still valid and was served.
    Hit,
    /// No usable map: scan the tree.
    Miss,
}

/// Decides whether the stored map for `root` can be served.
///
/// Every uncertain case returns `Miss`, so the caller scans and the answer
/// stays exact.
pub fn lookup(
    source: &dyn EventSource,
    root: &str,
    device: u64,
) -> (CacheOutcome, Option<LensResult>) {
    let marker_path = marker_path(root);
    let archive = lens_archive::file_for(root);
    let Ok(text) = fs::read_to_string(&marker_path) else {
        return (CacheOutcome::Miss, None);
    };
    let Ok(marker) = serde_json::from_str::<Marker>(&text) else {
        return (CacheOutcome::Miss, None);
    };
    if marker.root != root || marker.device != device || marker.event_id == 0 {
        return (CacheOutcome::Miss, None);
    }
    let Some(uuid) = source.volume_uuid(Path::new(root)) else {
        return (CacheOutcome::Miss, None);
    };
    if uuid != marker.volume_uuid {
        return (CacheOutcome::Miss, None);
    }
    match source.changes_since(Path::new(root), marker.event_id) {
        Some(changes) if changes.is_empty() => {
            let Some((_, result)) = lens_archive::read(&archive) else {
                return (CacheOutcome::Miss, None);
            };
            (CacheOutcome::Hit, Some(result))
        }
        _ => (CacheOutcome::Miss, None),
    }
}

/// Records the history point for a map that was just written.
pub fn remember(source: &dyn EventSource, root: &str, device: u64) {
    let Some(uuid) = source.volume_uuid(Path::new(root)) else {
        return;
    };
    let Some(event_id) = source.current_event_id(Path::new(root)) else {
        return;
    };
    if event_id == 0 {
        return;
    }
    let marker = Marker {
        root: root.to_string(),
        device,
        volume_uuid: uuid,
        event_id,
    };
    let Ok(json) = serde_json::to_vec(&marker) else {
        return;
    };
    let path = marker_path(root);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let temporary = path.with_extension("tmp");
    if fs::write(&temporary, json).is_ok() {
        let _ = fs::rename(&temporary, &path);
    }
}

pub fn forget(root: &str) {
    let _ = fs::remove_file(marker_path(root));
}

fn marker_path(root: &str) -> PathBuf {
    let archive = lens_archive::file_for(root);
    archive.with_extension("mlens.marker")
}

/// Compares two scans: totals, file counts, folder counts, then every node's
/// path, kind, child count and bytes, in order. Any difference is reported.
///
/// Note that which member of a hard-link group carries the bytes depends on
/// walk order in every version of this scan, so two scans of an unchanged tree
/// can differ here. The verify mode re-scans to tell that apart from a cache
/// that actually served the wrong tree.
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

fn compare_items(left: &crate::lens_tree::LensItem, right: &crate::lens_tree::LensItem) -> Result<(), String> {
    if left.path != right.path {
        return Err(format!("path differs: {} vs {}", left.path, right.path));
    }
    if left.bytes != right.bytes || left.files != right.files || left.is_directory != right.is_directory {
        return Err(format!(
            "node differs: {} ({} B / {} files) vs ({} B / {} files)",
            left.path, left.bytes, left.files, right.bytes, right.files
        ));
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

    /// `changes` is `None` when the journal cannot answer for the asked id.
    struct Fake {
        uuid: Option<String>,
        event_id: Option<u64>,
        changes: Option<Vec<String>>,
    }

    impl Fake {
        fn new(uuid: &str, event_id: u64, changes: Vec<String>) -> Fake {
            Fake {
                uuid: Some(uuid.to_string()),
                event_id: Some(event_id),
                changes: Some(changes),
            }
        }
        fn unavailable() -> Fake {
            Fake {
                uuid: None,
                event_id: None,
                changes: None,
            }
        }
    }

    impl EventSource for Fake {
        fn volume_uuid(&self, _path: &Path) -> Option<String> {
            self.uuid.clone()
        }
        fn current_event_id(&self, _path: &Path) -> Option<u64> {
            self.event_id
        }
        fn changes_since(&self, _path: &Path, since: u64) -> Option<Vec<String>> {
            if since == 0 {
                return None;
            }
            self.changes.clone()
        }
    }

    struct CacheDir {
        _guard: tempfile::TempDir,
    }

    // `MACLEAN_LENS_CACHE` is process-wide, so these tests take a lock instead
    // of racing each other for it.
    static CACHE_ENV: Mutex<()> = Mutex::new(());

    fn with_cache<T>(body: impl FnOnce(&Path) -> T) -> T {
        let _guard = CACHE_ENV.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let previous = std::env::var("MACLEAN_LENS_CACHE").ok();
        std::env::set_var("MACLEAN_LENS_CACHE", dir.path());
        let value = body(dir.path());
        match previous {
            Some(value) => std::env::set_var("MACLEAN_LENS_CACHE", value),
            None => std::env::remove_var("MACLEAN_LENS_CACHE"),
        }
        drop(CacheDir { _guard: dir });
        value
    }

    fn scanned_tree(dir: &Path) -> LensResult {
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/big.bin"), vec![7u8; 200_000]).unwrap();
        std::fs::write(dir.join("a/b/small.txt"), b"hello").unwrap();
        crate::lens_tree::scan(dir, &Default::default(), &crate::lens_tree::LensProgress::new())
    }

    #[test]
    fn hits_only_when_nothing_changed() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            let result = scanned_tree(tree.path());
            lens_archive::write(&result, crate::date::Date::now(), 8).unwrap();
            remember(&Fake::new("vol-1", 500, vec![]), &root, 0);

            let (outcome, cached) = lookup(&Fake::new("vol-1", 600, vec![]), &root, 0);
            assert_eq!(outcome, CacheOutcome::Hit);
            let cached = cached.expect("cached map");
            same_result(&result, &cached).unwrap();

            let (changed, _) = lookup(&Fake::new("vol-1", 600, vec!["a".into()]), &root, 0);
            assert_eq!(changed, CacheOutcome::Miss);
        });
    }

    #[test]
    fn falls_back_when_history_is_unavailable() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            let result = scanned_tree(tree.path());
            lens_archive::write(&result, crate::date::Date::now(), 8).unwrap();
            remember(&Fake::new("vol-1", 500, vec![]), &root, 0);

            let (outcome, _) = lookup(&Fake::unavailable(), &root, 0);
            assert_eq!(outcome, CacheOutcome::Miss);
        });
    }

    #[test]
    fn falls_back_on_volume_change_and_device_change() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            let result = scanned_tree(tree.path());
            lens_archive::write(&result, crate::date::Date::now(), 8).unwrap();
            remember(&Fake::new("vol-1", 500, vec![]), &root, 0);

            let (other_uuid, _) = lookup(&Fake::new("vol-2", 600, vec![]), &root, 0);
            assert_eq!(other_uuid, CacheOutcome::Miss);
            let (other_device, _) = lookup(&Fake::new("vol-1", 600, vec![]), &root, 99);
            assert_eq!(other_device, CacheOutcome::Miss);
        });
    }

    #[test]
    fn zero_event_id_is_never_trusted() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let root = tree.path().to_string_lossy().into_owned();
            let result = scanned_tree(tree.path());
            lens_archive::write(&result, crate::date::Date::now(), 8).unwrap();
            remember(&Fake::new("vol-1", 0, vec![]), &root, 0);
            let (outcome, _) = lookup(&Fake::new("vol-1", 600, vec![]), &root, 0);
            assert_eq!(outcome, CacheOutcome::Miss);
        });
    }

    #[test]
    fn same_result_detects_a_changed_total() {
        with_cache(|_| {
            let tree = tempfile::tempdir().unwrap();
            let left = scanned_tree(tree.path());
            let right = scanned_tree(tree.path());
            same_result(&left, &right).unwrap();

            let mut altered = scanned_tree(tree.path());
            altered.root.bytes += 1;
            assert!(same_result(&left, &altered).is_err());
        });
    }
}
