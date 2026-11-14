use crate::file_sizer;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LensNode {
    pub path: String,
    pub name: String,
    pub bytes: i64,
    pub files: i64,
    pub is_directory: bool,
    pub children: Vec<LensNode>,
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn node(path: &Path, remaining_depth: i64, min_bytes: i64) -> LensNode {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => {
            return LensNode {
                path: path.to_string_lossy().into_owned(),
                name: name_of(path),
                bytes: 0,
                files: 0,
                is_directory: false,
                children: Vec::new(),
            }
        }
    };
    if metadata.file_type().is_symlink() {
        return LensNode {
            path: path.to_string_lossy().into_owned(),
            name: name_of(path),
            bytes: 0,
            files: 0,
            is_directory: false,
            children: Vec::new(),
        };
    }

    if !metadata.is_dir() {
        let size = file_sizer::measure(path);
        return LensNode {
            path: path.to_string_lossy().into_owned(),
            name: name_of(path),
            bytes: size.bytes,
            files: 1,
            is_directory: false,
            children: Vec::new(),
        };
    }

    if remaining_depth == 0 {
        let size = file_sizer::measure(path);
        return LensNode {
            path: path.to_string_lossy().into_owned(),
            name: name_of(path),
            bytes: size.bytes,
            files: size.files,
            is_directory: true,
            children: Vec::new(),
        };
    }

    let entries = match std::fs::read_dir(path) {
        Ok(entries) => entries,
        Err(_) => {
            return LensNode {
                path: path.to_string_lossy().into_owned(),
                name: name_of(path),
                bytes: 0,
                files: 0,
                is_directory: true,
                children: Vec::new(),
            }
        }
    };

    let mut children = Vec::new();
    let mut bytes = 0i64;
    let mut files = 0i64;
    for entry in entries.flatten() {
        let child = node(&entry.path(), remaining_depth - 1, min_bytes);
        if child.bytes < min_bytes && child.files == 0 {
            continue;
        }
        bytes += child.bytes;
        files += child.files;
        children.push(child);
    }
    children.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });

    LensNode {
        path: path.to_string_lossy().into_owned(),
        name: name_of(path),
        bytes,
        files,
        is_directory: true,
        children,
    }
}

pub fn scan(root: &Path, depth: i64, min_bytes: i64) -> LensNode {
    node(root, depth.max(0), min_bytes)
}
