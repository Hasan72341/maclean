use crate::date::Date;
use crate::file_sizer;
use crate::models::Risk;
use crate::removal::{self, RemovalOutcome, TrashMove};
use crate::safety::{self, SafetyError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub path: String,
    pub bytes: i64,
    pub files: i64,
    pub group: String,
    pub detail: String,
    pub risk: Risk,
    pub autoselect: bool,
    pub allowed_root: String,
    pub is_directory: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<Date>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inode: Option<u64>,
}

pub struct ArtifactBuilder;

impl ArtifactBuilder {
    #[allow(clippy::too_many_arguments)]
    pub fn make(
        path: &str,
        allowed_root: &str,
        group: &str,
        detail: &str,
        risk: Risk,
        autoselect: bool,
    ) -> Option<Artifact> {
        if !Path::new(path).exists() {
            return None;
        }
        let size = file_sizer::measure(Path::new(path));
        if size.is_symbolic_link {
            return None;
        }
        if size.files == 0 && size.bytes == 0 {
            return None;
        }
        Some(Artifact {
            path: safety::resolve(path),
            bytes: size.bytes,
            files: size.files,
            group: group.to_string(),
            detail: detail.to_string(),
            risk,
            autoselect,
            allowed_root: safety::resolve(allowed_root),
            is_directory: size.is_directory,
            modified: size.modified,
            device: size.device,
            inode: size.inode,
        })
    }
}

#[derive(Clone, Debug)]
pub struct CleanFailure {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct ArtifactCleanResult {
    pub planned: Vec<Artifact>,
    pub moved_to_trash: Vec<Artifact>,
    pub deleted: Vec<Artifact>,
    pub skipped: Vec<CleanFailure>,
    pub failed: Vec<CleanFailure>,
    /// Where each trashed artifact landed, for an in-app undo.
    pub trash_moves: Vec<TrashMove>,
}

impl ArtifactCleanResult {
    pub fn reclaimed_bytes(&self) -> i64 {
        self.deleted.iter().map(|artifact| artifact.bytes).sum()
    }

    pub fn trashed_bytes(&self) -> i64 {
        self.moved_to_trash
            .iter()
            .map(|artifact| artifact.bytes)
            .sum()
    }
}

pub struct ArtifactCleaner {
    home: PathBuf,
}

impl ArtifactCleaner {
    pub fn new(home: PathBuf) -> ArtifactCleaner {
        ArtifactCleaner { home }
    }

    pub fn clean(
        &self,
        artifacts: &[Artifact],
        apply: bool,
        permanent: bool,
        include_caution: bool,
    ) -> ArtifactCleanResult {
        let mut result = ArtifactCleanResult::default();
        let mut ordered: Vec<&Artifact> = artifacts.iter().collect();
        ordered.sort_by_key(|artifact| std::cmp::Reverse(component_count(&artifact.path)));

        for artifact in ordered {
            if !artifact.autoselect && !include_caution {
                continue;
            }

            if let Err(error) = self.validate(artifact) {
                result.skipped.push(CleanFailure {
                    path: artifact.path.clone(),
                    reason: error.to_string(),
                });
                continue;
            }

            if !apply {
                result.planned.push(artifact.clone());
                continue;
            }

            match removal::remove_detailed(Path::new(&artifact.path), permanent, &self.home) {
                Ok(detail) => {
                    if let Some(item) = detail.trash_move {
                        result.trash_moves.push(item);
                    }
                    match detail.outcome {
                        RemovalOutcome::Deleted => result.deleted.push(artifact.clone()),
                        RemovalOutcome::Trashed => result.moved_to_trash.push(artifact.clone()),
                    }
                }
                Err(error) => result.failed.push(CleanFailure {
                    path: artifact.path.clone(),
                    reason: error.to_string(),
                }),
            }
        }

        result
    }

    fn validate(&self, artifact: &Artifact) -> Result<(), SafetyError> {
        let root = safety::resolve(&artifact.allowed_root);
        if !is_allowed_root(&root, &self.home) {
            return Err(SafetyError::ForbiddenPath(root));
        }
        safety::validate(&artifact.path, &[PathBuf::from(&root)], &self.home, true)?;
        safety::validate_identity(&artifact.path, artifact.device, artifact.inode)
    }
}

pub fn component_count(path: &str) -> usize {
    path.split('/').filter(|part| !part.is_empty()).count()
}

fn is_allowed_root(path: &str, home: &Path) -> bool {
    let home_path = safety::resolve(&safety::standardized(&home.to_string_lossy()));
    if path == home_path {
        return false;
    }
    if path.starts_with(&format!("{}/", home_path)) {
        return true;
    }
    let prefixes = [
        "/Applications",
        "/Library",
        "/var/db/receipts",
        "/private/var/db/receipts",
        "/usr/local",
        "/opt",
        "/Volumes",
    ];
    prefixes
        .iter()
        .map(|prefix| safety::resolve(prefix))
        .any(|prefix| path == prefix || path.starts_with(&format!("{}/", prefix)))
}
