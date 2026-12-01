//! Junk inside one folder: Finder and Windows metadata, crash logs, editor
//! leftovers and temporary files.
//!
//! This is the folder-scoped counterpart of the rule scanner, which only
//! knows the fixed places apps keep caches. Every result is an [`Artifact`]
//! whose allowed root is the scanned folder, so removal goes through the
//! same checks as purge. Files Git tracks are never listed: deleting one
//! would show up as a change in the repository.

use crate::artifact::{Artifact, ArtifactBuilder};
use crate::date::Date;
use crate::models::Risk;
use crate::process_runner;
use crate::project_artifacts::{is_package, GitProbe};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Stops a scan of a huge tree from running for minutes.
const MAX_ENTRIES: usize = 400_000;
const MAX_DEPTH: usize = 24;

/// Folders whose contents belong to a tool, not to the person.
/// Disk housekeeping folders are skipped too: they belong to macOS.
const SKIPPED_FOLDERS: [&str; 11] = [
    ".git", ".hg", ".svn", "node_modules", ".Trash", ".Trashes", ".Spotlight-V100", ".fseventsd",
    ".TemporaryItems", ".DocumentRevisions-V100", ".MobileBackups",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Kind {
    pub group: &'static str,
    pub detail: &'static str,
    pub safe: bool,
}

const FINDER: Kind = Kind { group: "Finder metadata", detail: "Finder view settings; Finder writes a new one when needed", safe: true };
const APPLE_DOUBLE: Kind = Kind { group: "Finder metadata", detail: "AppleDouble copy of file attributes, left by zip files and other disks", safe: true };
const WINDOWS: Kind = Kind { group: "Windows metadata", detail: "Thumbnail and folder settings written by Windows", safe: true };
const CRASH: Kind = Kind { group: "Crash logs", detail: "Crash report a program wrote next to its files", safe: true };
const PACKAGE_LOG: Kind = Kind { group: "Crash logs", detail: "Error log a package manager wrote after a failed run", safe: true };
const SWAP: Kind = Kind { group: "Editor leftovers", detail: "Vim swap file; an open editor may still use it", safe: false };
const BACKUP: Kind = Kind { group: "Editor leftovers", detail: "Editor backup copy", safe: false };
const TEMPORARY: Kind = Kind { group: "Temporary files", detail: "Temporary file; check it is not still being written", safe: false };

/// What kind of junk a file is, from its name alone.
pub fn classify(name: &str) -> Option<Kind> {
    let lower = name.to_ascii_lowercase();
    if name == ".DS_Store" {
        return Some(FINDER);
    }
    if name.starts_with("._") && name.len() > 2 {
        return Some(APPLE_DOUBLE);
    }
    if lower == "thumbs.db" || lower == "ehthumbs.db" || lower == "desktop.ini" {
        return Some(WINDOWS);
    }
    if lower.starts_with("hs_err_pid") && lower.ends_with(".log") {
        return Some(CRASH);
    }
    if let Some(pid) = lower.strip_prefix("core.") {
        if !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit()) {
            return Some(CRASH);
        }
    }
    if lower.starts_with("npm-debug.log") || lower == "yarn-error.log" || lower.starts_with("pnpm-debug.log") {
        return Some(PACKAGE_LOG);
    }
    let extension = lower.rsplit_once('.').map(|(stem, ext)| (stem, ext));
    if let Some((stem, ext)) = extension {
        if !stem.is_empty() && matches!(ext, "swp" | "swo") && stem.starts_with('.') {
            return Some(SWAP);
        }
        if !stem.is_empty() && matches!(ext, "tmp" | "temp") {
            return Some(TEMPORARY);
        }
        if !stem.is_empty() && matches!(ext, "bak" | "orig") {
            return Some(BACKUP);
        }
    }
    if name.ends_with('~') && name.len() > 1 && !name.starts_with('~') {
        return Some(BACKUP);
    }
    None
}

pub struct FolderJunkReport {
    pub artifacts: Vec<Artifact>,
    /// The walk stopped at [`MAX_ENTRIES`]; the list is not complete.
    pub truncated: bool,
}

/// Junk inside `folder`, biggest first. `git` is the executable used to
/// leave tracked files out; without one, nothing in a repository is picked.
pub fn scan(folder: &Path, git: Option<&str>) -> FolderJunkReport {
    // Canonical paths so they compare equal to the ones Git reports.
    let canonical = fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
    let folder = canonical.as_path();
    let mut found: Vec<(PathBuf, Kind)> = Vec::new();
    let mut visited = 0usize;
    let truncated = walk(folder, 0, &mut found, &mut visited);

    // One `ls-files` per repository instead of one per file.
    let mut tracked_by_repo: HashMap<PathBuf, Option<HashSet<PathBuf>>> = HashMap::new();
    let cutoff = Date::now().adding_days(-1);
    let root_text = folder.to_string_lossy().into_owned();
    let mut artifacts = Vec::new();
    for (path, kind) in found {
        let repository = path.parent().and_then(GitProbe::repository_root);
        let mut safe = kind.safe;
        let mut detail = kind.detail.to_string();
        if let Some(repository) = repository {
            let tracked = tracked_by_repo
                .entry(repository.clone())
                .or_insert_with(|| git.and_then(|git| tracked_files(&repository, git)));
            match tracked {
                Some(tracked) => {
                    // Git may spell accented names in another Unicode form;
                    // ask it about those files directly.
                    let listed = tracked.contains(&path)
                        || (!path.to_string_lossy().is_ascii() && git.map_or(true, |git| is_tracked(&path, git)));
                    if listed {
                        continue;
                    }
                }
                None => {
                    safe = false;
                    detail.push_str(" · could not check Git");
                }
            }
        }
        let Some(mut artifact) = ArtifactBuilder::make(
            &path.to_string_lossy(),
            &root_text,
            kind.group,
            &detail,
            if safe { Risk::Safe } else { Risk::Caution },
            safe,
        ) else {
            continue;
        };
        // Something written in the last day may still be in use.
        if artifact.autoselect && kind.group != "Finder metadata" && artifact.modified.map_or(false, |modified| modified > cutoff) {
            artifact.autoselect = false;
            artifact.risk = Risk::Caution;
            artifact.detail.push_str(" · changed in the last day");
        }
        artifacts.push(artifact);
    }
    artifacts.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    FolderJunkReport { artifacts, truncated }
}

/// Returns true when the walk stopped early.
fn walk(dir: &Path, depth: usize, found: &mut Vec<(PathBuf, Kind)>, visited: &mut usize) -> bool {
    if depth > MAX_DEPTH {
        return false;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        *visited += 1;
        if *visited > MAX_ENTRIES {
            return true;
        }
        let Ok(file_type) = entry.file_type() else { continue };
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if file_type.is_dir() {
            if SKIPPED_FOLDERS.contains(&name.as_str()) || is_package(&path) {
                continue;
            }
            if walk(&path, depth + 1, found, visited) {
                return true;
            }
        } else if file_type.is_file() {
            if let Some(kind) = classify(&name) {
                found.push((path, kind));
            }
        }
    }
    false
}

/// Every file Git tracks in `repository`, as absolute paths; None when Git
/// could not answer, so the caller treats the files as unknown.
fn tracked_files(repository: &Path, git: &str) -> Option<HashSet<PathBuf>> {
    let result = process_runner::run(
        git,
        &[
            "-C".to_string(),
            repository.to_string_lossy().into_owned(),
            "ls-files".to_string(),
            "-z".to_string(),
        ],
        Duration::from_secs(30),
    );
    if result.status != 0 || result.timed_out {
        return None;
    }
    Some(
        result
            .stdout
            .split('\0')
            .filter(|line| !line.is_empty())
            .map(|relative| repository.join(relative))
            .collect(),
    )
}

/// One file's Git state; unknown counts as tracked so it is left alone.
fn is_tracked(path: &Path, git: &str) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return true;
    };
    let result = process_runner::run(
        git,
        &[
            "-C".to_string(),
            parent.to_string_lossy().into_owned(),
            "ls-files".to_string(),
            "-z".to_string(),
            "--".to_string(),
            name.to_string_lossy().into_owned(),
        ],
        Duration::from_secs(10),
    );
    result.status != 0 || result.timed_out || !result.stdout.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_classified_by_what_wrote_them() {
        assert_eq!(classify(".DS_Store"), Some(FINDER));
        assert_eq!(classify("._photo.jpg"), Some(APPLE_DOUBLE));
        assert_eq!(classify("Thumbs.db"), Some(WINDOWS));
        assert_eq!(classify("hs_err_pid4242.log"), Some(CRASH));
        assert_eq!(classify("core.1234"), Some(CRASH));
        assert_eq!(classify(".main.rs.swp"), Some(SWAP));
        assert_eq!(classify("notes.txt~"), Some(BACKUP));
        assert_eq!(classify("upload.tmp"), Some(TEMPORARY));
        assert_eq!(classify("npm-debug.log.123"), Some(PACKAGE_LOG));
        for kept in ["core", "core.rs", "README.md", "._", "~", ".tmp", "main.swp", "backup", "hs_err_pid.txt"] {
            assert_eq!(classify(kept), None, "{} must be left alone", kept);
        }
    }
}
