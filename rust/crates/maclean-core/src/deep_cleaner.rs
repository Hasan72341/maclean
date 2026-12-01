use crate::protected_stores::ProtectedStoreReport;
use crate::removal::{self, RemovalOutcome};
use crate::safety;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanFailure {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeepCleanResult {
    pub planned: Vec<String>,
    pub moved_to_trash: Vec<String>,
    pub deleted: Vec<String>,
    pub failed: Vec<DeepCleanFailure>,
}

impl DeepCleanResult {
    pub fn removed_count(&self) -> usize {
        self.moved_to_trash.len() + self.deleted.len()
    }
}

pub struct ProtectedStoreCleanOptions {
    pub deleted_users_root: PathBuf,
    pub document_versions_root: PathBuf,
}

impl Default for ProtectedStoreCleanOptions {
    fn default() -> ProtectedStoreCleanOptions {
        ProtectedStoreCleanOptions {
            deleted_users_root: PathBuf::from("/Users/DeletedUsers"),
            document_versions_root: PathBuf::from("/.DocumentRevisions-V100"),
        }
    }
}

pub fn clean_protected_stores(
    report: &ProtectedStoreReport,
    kinds: &HashSet<String>,
    apply: bool,
    permanent: bool,
    require_root: bool,
    options: &ProtectedStoreCleanOptions,
) -> DeepCleanResult {
    let _removing = apply.then(crate::interrupt::Removing::start);
    let mut result = DeepCleanResult::default();
    if require_root && unsafe { libc::geteuid() } != 0 {
        result.failed.push(DeepCleanFailure {
            path: "system".to_string(),
            reason: "protected-store cleanup requires root; run with sudo".to_string(),
        });
        return result;
    }
    if apply && !permanent {
        result.failed.push(DeepCleanFailure {
            path: "system".to_string(),
            reason: "protected-store cleanup requires --permanent".to_string(),
        });
        return result;
    }

    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let groups: [(
        String,
        String,
        &Vec<crate::protected_stores::ProtectedStoreItem>,
    ); 3] = [
        (
            "deleted-user".to_string(),
            options.deleted_users_root.to_string_lossy().into_owned(),
            &report.deleted_users,
        ),
        (
            "document-version".to_string(),
            options
                .document_versions_root
                .to_string_lossy()
                .into_owned(),
            &report.document_versions,
        ),
        (
            "system-cache".to_string(),
            String::new(),
            &report.system_caches,
        ),
    ];

    for (kind, root_path, items) in groups.iter() {
        if !kinds.contains(kind) {
            continue;
        }
        for item in items.iter() {
            let root = if root_path.is_empty() {
                item.detail.clone()
            } else {
                root_path.clone()
            };
            let canonical_root = safety::resolve(&root);
            let canonical = safety::resolve(&item.path);
            if canonical == canonical_root
                || !canonical.starts_with(&format!("{}/", canonical_root))
                || is_symbolic_link(&canonical)
            {
                result.failed.push(DeepCleanFailure {
                    path: item.path.clone(),
                    reason: "outside allowed root or symbolic link".to_string(),
                });
                continue;
            }
            result.planned.push(canonical.clone());
            if !apply {
                continue;
            }
            if crate::interrupt::stop_requested() {
                result.failed.push(DeepCleanFailure { path: canonical, reason: crate::interrupt::NOT_REACHED.to_string() });
                continue;
            }
            if let Err(error) = safety::validate_identity(&canonical, item.device, item.inode) {
                result.failed.push(DeepCleanFailure {
                    path: canonical,
                    reason: error.to_string(),
                });
                continue;
            }
            match removal::remove(Path::new(&canonical), permanent, &home) {
                Ok(RemovalOutcome::Trashed) => result.moved_to_trash.push(canonical),
                Ok(RemovalOutcome::Deleted) => result.deleted.push(canonical),
                Err(error) => result.failed.push(DeepCleanFailure {
                    path: canonical,
                    reason: error.to_string(),
                }),
            }
        }
    }
    result
}

fn is_symbolic_link(path: &str) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

fn is_symbolic_link_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn clean_mail_trash(
    report: &crate::mail_trash::MailTrashReport,
    apply: bool,
    permanent: bool,
    home: &Path,
) -> DeepCleanResult {
    let _removing = apply.then(crate::interrupt::Removing::start);
    let mut result = DeepCleanResult::default();
    for mailbox in &report.mailboxes {
        let mailbox_path = safety::resolve(&mailbox.path);
        let mut files: Vec<PathBuf> = Vec::new();
        collect_emlx(Path::new(&mailbox_path), &mut files);
        for file in files {
            let path = safety::resolve(&file.to_string_lossy());
            if !path.starts_with(&format!("{}/", mailbox_path)) {
                result.failed.push(DeepCleanFailure {
                    path: file.to_string_lossy().into_owned(),
                    reason: "outside mailbox".to_string(),
                });
                continue;
            }
            result.planned.push(path.clone());
            if !apply {
                continue;
            }
            if crate::interrupt::stop_requested() {
                result.failed.push(DeepCleanFailure { path, reason: crate::interrupt::NOT_REACHED.to_string() });
                continue;
            }
            match removal::remove(Path::new(&path), permanent, home) {
                Ok(RemovalOutcome::Trashed) => result.moved_to_trash.push(path),
                Ok(RemovalOutcome::Deleted) => result.deleted.push(path),
                Err(error) => result.failed.push(DeepCleanFailure {
                    path,
                    reason: error.to_string(),
                }),
            }
        }
    }
    result
}

fn collect_emlx(directory: &Path, out: &mut Vec<PathBuf>) {
    for entry in crate::fastwalk::read_dir(directory) {
        if entry.is_symlink || entry.name.starts_with('.') {
            continue;
        }
        let path = directory.join(&entry.name);
        if entry.is_dir {
            collect_emlx(&path, out);
            continue;
        }
        if path
            .extension()
            .map(|value| value.to_string_lossy().eq_ignore_ascii_case("emlx"))
            .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

pub fn clean_photos_duplicates(
    report: &crate::photos::PhotosDuplicateReport,
    apply: bool,
    permanent: bool,
    home: &Path,
) -> DeepCleanResult {
    let _removing = apply.then(crate::interrupt::Removing::start);
    let mut result = DeepCleanResult::default();
    let mut seen: HashSet<String> = HashSet::new();
    for group in &report.exact_groups {
        let mut ordered = group.paths.clone();
        ordered.sort();
        if ordered.len() <= 1 {
            continue;
        }
        for path in ordered.into_iter().skip(1) {
            if !seen.insert(path.clone()) {
                continue;
            }
            let canonical = safety::resolve(&path);
            if !canonical.contains(".photoslibrary/originals/") {
                result.failed.push(DeepCleanFailure {
                    path,
                    reason: "outside Photos originals".to_string(),
                });
                continue;
            }
            if is_symbolic_link_path(Path::new(&canonical)) {
                result.failed.push(DeepCleanFailure {
                    path,
                    reason: "symbolic link".to_string(),
                });
                continue;
            }
            result.planned.push(canonical.clone());
            if !apply {
                continue;
            }
            if crate::interrupt::stop_requested() {
                result.failed.push(DeepCleanFailure { path: canonical, reason: crate::interrupt::NOT_REACHED.to_string() });
                continue;
            }
            match removal::remove(Path::new(&canonical), permanent, home) {
                Ok(RemovalOutcome::Trashed) => result.moved_to_trash.push(canonical),
                Ok(RemovalOutcome::Deleted) => result.deleted.push(canonical),
                Err(error) => result.failed.push(DeepCleanFailure {
                    path: canonical,
                    reason: error.to_string(),
                }),
            }
        }
    }
    result
}
