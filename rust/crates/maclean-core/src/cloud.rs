use crate::date::Date;
use crate::file_sizer;
use crate::safety::standardized;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudLocation {
    pub name: String,
    pub path: String,
    pub bytes: i64,
    pub files: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CloudFile {
    pub path: String,
    pub bytes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<Date>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudScan {
    pub locations: Vec<CloudLocation>,
    pub large_files: Vec<CloudFile>,
}

pub fn scan(home: &Path, min_large_bytes: i64) -> CloudScan {
    let mut roots: Vec<(String, PathBuf)> = vec![
        ("Dropbox".to_string(), home.join("Dropbox")),
        ("OneDrive".to_string(), home.join("OneDrive")),
        ("Google Drive".to_string(), home.join("Google Drive")),
        (
            "iCloud Drive".to_string(),
            home.join("Library/Mobile Documents/com~apple~CloudDocs"),
        ),
    ];

    let cloud_storage = home.join("Library/CloudStorage");
    if let Ok(entries) = fs::read_dir(&cloud_storage) {
        for entry in entries.flatten() {
            let path = entry.path();
            let is_directory = fs::symlink_metadata(&path)
                .map(|metadata| metadata.is_dir())
                .unwrap_or(false);
            if is_directory {
                roots.push((entry.file_name().to_string_lossy().into_owned(), path));
            }
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut locations: Vec<CloudLocation> = Vec::new();
    let mut large_files: Vec<CloudFile> = Vec::new();

    for (name, root) in roots {
        let path = standardized(&root.to_string_lossy());
        if !seen.insert(path.clone()) {
            continue;
        }
        if !Path::new(&path).exists() {
            continue;
        }
        let size = file_sizer::measure(Path::new(&path));
        locations.push(CloudLocation {
            name,
            path: path.clone(),
            bytes: size.bytes,
            files: size.files,
        });
        large_files.extend(files_under(Path::new(&path), min_large_bytes));
    }

    locations.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    large_files.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    CloudScan {
        locations,
        large_files,
    }
}

fn files_under(root: &Path, min_bytes: i64) -> Vec<CloudFile> {
    let mut results: Vec<CloudFile> = Vec::new();
    let mut scanned: usize = 0;
    walk(root, min_bytes, &mut scanned, &mut results);
    results
}

fn walk(dir: &Path, min_bytes: i64, scanned: &mut usize, results: &mut Vec<CloudFile>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        *scanned += 1;
        if *scanned > 200_000 {
            return;
        }
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            walk(&path, min_bytes, scanned, results);
            continue;
        }
        let size = metadata.len() as i64;
        if size < min_bytes {
            continue;
        }
        results.push(CloudFile {
            path: path.to_string_lossy().into_owned(),
            bytes: size,
            modified: metadata.modified().ok().map(Date::from_system_time),
        });
    }
}
