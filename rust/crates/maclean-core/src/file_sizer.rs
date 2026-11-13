use crate::date::Date;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct SizeInfo {
    pub bytes: i64,
    pub files: i64,
    pub is_directory: bool,
    pub modified: Option<Date>,
    pub is_symbolic_link: bool,
    pub device: Option<u64>,
    pub inode: Option<u64>,
}

impl SizeInfo {
    pub fn empty() -> SizeInfo {
        SizeInfo::default()
    }
}

fn allocated(bytes_blocks: u64) -> i64 {
    (bytes_blocks as i64).saturating_mul(512)
}

/// Measures a file or directory the way `URLResourceValues` does: the allocated
/// size of regular files, with hard-linked data counted once.
pub fn measure(path: &Path) -> SizeInfo {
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
    let mut bytes = if is_directory {
        0
    } else {
        allocated(metadata.blocks())
    };
    let mut files = if is_directory { 0 } else { 1 };

    if is_directory {
        let mut seen: HashSet<(u64, u64)> = HashSet::new();
        walk_files(path, &mut seen, &mut bytes, &mut files);
    }

    SizeInfo {
        bytes,
        files,
        is_directory,
        modified: metadata.modified().ok().map(Date::from_system_time),
        is_symbolic_link: false,
        device: Some(metadata.dev()),
        inode: Some(metadata.ino()),
    }
}

fn walk_files(dir: &Path, seen: &mut HashSet<(u64, u64)>, bytes: &mut i64, files: &mut i64) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let child = entry.path();
        let metadata = match fs::symlink_metadata(&child) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            walk_files(&child, seen, bytes, files);
            continue;
        }
        *files += 1;
        if !seen.insert((metadata.dev(), metadata.ino())) {
            continue;
        }
        *bytes += allocated(metadata.blocks());
    }
}
