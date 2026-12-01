use crate::date::Date;
use crate::fastwalk;
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Clone, Debug, Default)]
pub struct SizeInfo {
    pub bytes: i64,
    pub files: i64,
    pub is_directory: bool,
    pub modified: Option<Date>,
    pub is_symbolic_link: bool,
    pub device: Option<u64>,
    pub inode: Option<u64>,
    /// Folders inside that could not be read: their size is unknown, so
    /// `bytes` and `files` are then only what could be counted.
    pub unreadable: i64,
}

impl SizeInfo {
    pub fn empty() -> SizeInfo {
        SizeInfo::default()
    }
}

fn allocated(bytes_blocks: u64) -> i64 {
    (bytes_blocks as i64).saturating_mul(512)
}

#[derive(Default)]
struct MeasureState {
    seen_links: Mutex<HashSet<(u64, u64)>>,
    unreadable: std::sync::atomic::AtomicI64,
    /// Past this, folders not yet entered are counted as unknown.
    deadline: Option<std::time::Instant>,
}

fn count_file(
    state: &MeasureState,
    info: &fastwalk::EntryInfo,
    bytes: &mut i64,
    files: &mut i64,
) {
    *files += 1;
    if info.link_count > 1 {
        let mut seen = match state.seen_links.lock() {
            Ok(seen) => seen,
            Err(poisoned) => poisoned.into_inner(),
        };
        if !seen.insert((info.device, info.inode)) {
            return;
        }
    }
    *bytes += info.alloc_size;
}

fn measure_dir(path: &Path, state: &MeasureState) -> (i64, i64) {
    if state.deadline.map_or(false, |deadline| std::time::Instant::now() >= deadline) {
        state.unreadable.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return (0, 0);
    }
    let entries = match fastwalk::read_dir_result(path) {
        Ok(entries) => entries,
        Err(_) => {
            state.unreadable.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            return (0, 0);
        }
    };
    let mut bytes = 0i64;
    let mut files = 0i64;
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in &entries {
        if entry.is_symlink {
            continue;
        }
        if entry.is_dir {
            // An iCloud folder kept online only holds nothing on this disk,
            // and listing it would start downloading it.
            if !entry.dataless {
                subdirs.push(path.join(&entry.name));
            }
            continue;
        }
        count_file(state, entry, &mut bytes, &mut files);
    }

    let children: Vec<(i64, i64)> = subdirs
        .par_iter()
        .map(|child| measure_dir(child, state))
        .collect();
    for (child_bytes, child_files) in children {
        bytes += child_bytes;
        files += child_files;
    }
    (bytes, files)
}

/// Measures a file or directory the way `URLResourceValues` does: the allocated
/// size of regular files, with hard-linked data counted once. Directories are
/// walked with `getattrlistbulk` and their children measured in parallel.
pub fn measure(path: &Path) -> SizeInfo {
    measure_within(path, None)
}

/// Like [`measure`], but stops walking after `limit`: what was not reached
/// is counted in `unreadable`, so the size is reported as a lower bound
/// rather than as the whole.
pub fn measure_within(path: &Path, limit: Option<std::time::Duration>) -> SizeInfo {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return SizeInfo::empty(),
    };

    if metadata.file_type().is_symlink() {
        return SizeInfo {
            is_symbolic_link: true,
            ..SizeInfo::default()
        };
    }

    let is_directory = metadata.is_dir();
    let compressed = std::os::macos::fs::MetadataExt::st_flags(&metadata) & 0x20 != 0;
    let mut bytes = if is_directory {
        0
    } else if compressed {
        crate::fastwalk::single_alloc_size(path).unwrap_or_else(|| allocated(metadata.blocks()))
    } else {
        allocated(metadata.blocks())
    };
    let mut files = if is_directory { 0 } else { 1 };
    let mut unreadable = 0;

    if is_directory {
        let state = MeasureState { deadline: limit.map(|limit| std::time::Instant::now() + limit), ..MeasureState::default() };
        let (child_bytes, child_files) = measure_dir(path, &state);
        bytes += child_bytes;
        files += child_files;
        unreadable = state.unreadable.load(std::sync::atomic::Ordering::Relaxed);
    }

    SizeInfo {
        bytes,
        files,
        is_directory,
        modified: metadata.modified().ok().map(Date::from_system_time),
        is_symbolic_link: false,
        device: Some(metadata.dev()),
        inode: Some(metadata.ino()),
        unreadable,
    }
}

#[cfg(test)]
mod tests {

    /// Past its time limit, sizing stops and says the size is a lower bound.
    #[test]
    fn sizing_past_its_limit_is_a_lower_bound() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("inner")).unwrap();
        fs::write(dir.path().join("inner/file.bin"), b"x").unwrap();
        let size = measure_within(dir.path(), Some(std::time::Duration::ZERO));
        assert_eq!((size.files, size.unreadable), (0, 1));
        assert_eq!(measure_within(dir.path(), Some(std::time::Duration::from_secs(60))).unreadable, 0);
    }

    /// A folder that cannot be read is counted as unknown, not as empty.
    #[test]
    fn an_unreadable_folder_is_unknown_not_empty() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("seen.bin"), b"x").unwrap();
        let closed = dir.path().join("closed");
        fs::create_dir(&closed).unwrap();
        fs::write(closed.join("hidden.bin"), b"y").unwrap();
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o000)).unwrap();
        let size = measure(dir.path());
        let alone = measure(&closed);
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!((size.files, size.unreadable), (1, 1));
        assert_eq!((alone.files, alone.unreadable), (0, 1));
        assert_eq!(measure(dir.path()).unreadable, 0);
    }
    use super::*;
    use std::io::Write;

    #[test]
    fn counts_files_and_deduplicates_hard_links() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first.bin");
        let mut handle = fs::File::create(&first).unwrap();
        handle.write_all(&[1u8; 65536]).unwrap();
        drop(handle);
        let nested = dir.path().join("nested");
        fs::create_dir(&nested).unwrap();
        fs::hard_link(&first, nested.join("second.bin")).unwrap();

        let size = measure(dir.path());
        assert!(size.is_directory);
        assert_eq!(size.files, 2);
        assert!(size.bytes >= 65536);
        assert!(size.bytes < 65536 * 2 + 16384);
    }

    #[test]
    fn skips_symbolic_links() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        fs::write(&file, b"payload").unwrap();
        std::os::unix::fs::symlink(&file, dir.path().join("link")).unwrap();
        let size = measure(dir.path());
        assert_eq!(size.files, 1);
        assert!(measure(&dir.path().join("link")).is_symbolic_link);
    }
}
