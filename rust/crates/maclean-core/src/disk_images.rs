use crate::artifact::{Artifact, ArtifactBuilder};
use crate::date::Date;
use crate::models::Risk;
use crate::project_artifacts::is_package;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const EXTENSIONS: [&str; 4] = ["dmg", "iso", "sparseimage", "toast"];

/// Installers in the wider sense Mole's `installer` command uses.
pub const INSTALLER_EXTENSIONS: [&str; 6] = ["dmg", "pkg", "mpkg", "iso", "xip", "zip"];

pub fn scan(
    home: &Path,
    directories: Option<Vec<PathBuf>>,
    older_than_days: i64,
    min_bytes: i64,
) -> Vec<Artifact> {
    scan_extensions(
        home,
        directories,
        older_than_days,
        min_bytes,
        &EXTENSIONS,
        "Unused disk image",
    )
}

/// The same scan over an explicit extension list, used by `installer`.
pub fn scan_extensions(
    home: &Path,
    directories: Option<Vec<PathBuf>>,
    older_than_days: i64,
    min_bytes: i64,
    extensions: &[&str],
    group: &str,
) -> Vec<Artifact> {
    let roots = directories.unwrap_or_else(|| {
        vec![
            home.join("Downloads"),
            home.join("Desktop"),
            home.join("Documents"),
            home.join("Movies"),
        ]
    });
    let cutoff = Date::now().adding_days(-older_than_days);
    let mut artifacts: Vec<Artifact> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    for root in roots {
        let mut matches: Vec<PathBuf> = Vec::new();
        collect(&root, &mut matches);
        for url in matches {
            let extension = url
                .extension()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !extensions.contains(&extension.as_str()) {
                continue;
            }
            let metadata = match fs::symlink_metadata(&url) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if metadata.file_type().is_symlink() || metadata.is_dir() {
                continue;
            }
            if let Ok(modified) = metadata.modified() {
                if Date::from_system_time(modified) > cutoff {
                    continue;
                }
            }
            let size = metadata.len() as i64;
            if size < min_bytes {
                continue;
            }
            let path_text = url.to_string_lossy().into_owned();
            if !seen.insert(path_text.clone()) {
                continue;
            }
            if let Some(artifact) = ArtifactBuilder::make(
                &path_text,
                &root.to_string_lossy(),
                group,
                &extension.to_uppercase(),
                Risk::Caution,
                false,
            ) {
                artifacts.push(artifact);
            }
        }
    }

    artifacts.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    artifacts
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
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
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            if !is_package(&path) {
                collect(&path, out);
            }
            continue;
        }
        out.push(path);
    }
}
