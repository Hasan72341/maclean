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
    /// What else was done or could not be done, for the person to read.
    pub notes: Vec<String>,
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
        let _removing = apply.then(crate::interrupt::Removing::start);
        // One look at what is open, just before removing: the plan may be
        // old, and an app may have been opened since.
        let in_use = if apply { Some(crate::in_use::InUse::now()) } else { None };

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
            if crate::interrupt::stop_requested() {
                result.skipped.push(CleanFailure { path: artifact.path.clone(), reason: crate::interrupt::NOT_REACHED.to_string() });
                continue;
            }

            let busy = if artifact.group == "Application" {
                match crate::uninstaller::running_from(&artifact.path) {
                    Some(pids) if pids.is_empty() => None,
                    Some(_) => Some("the app is running; quit it first".to_string()),
                    None => Some("could not check whether the app is running; quit it first".to_string()),
                }
            } else {
                match &in_use {
                    Some(Some(now)) => now.reason(&artifact.path, &self.home).map(|reason| format!("{}; left for a later clean", reason)),
                    Some(None) => Some("could not check whether it is in use; left for a later clean".to_string()),
                    None => None,
                }
            };
            if let Some(reason) = busy {
                result.skipped.push(CleanFailure { path: artifact.path.clone(), reason });
                continue;
            }
            if let Err(reason) = stop_user_agent(&artifact.path, &self.home) {
                result.failed.push(CleanFailure { path: artifact.path.clone(), reason });
                continue;
            }
            // Found before the app goes: the cask's link names where it was.
            let cask = (artifact.group == "Application")
                .then(crate::brew::Brew::locate)
                .flatten()
                .and_then(|brew| brew.cask_for_app(&artifact.path).map(|token| (brew, token)));
            match removal::remove_detailed(Path::new(&artifact.path), permanent, &self.home) {
                Ok(detail) => {
                    if artifact.group == "Application" {
                        self.after_app_removed(&artifact.path, &mut result.notes);
                    }
                    if let Some((brew, token)) = cask {
                        result.notes.push(match brew.forget_cask(&token) {
                            Ok(_) => format!("Homebrew no longer lists the {} cask.", token),
                            Err(error) => format!(
                                "Homebrew still lists the {} cask ({}); run brew uninstall --cask {} to update it.",
                                token,
                                error.lines().next().unwrap_or_default(),
                                token
                            ),
                        });
                    }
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
                    reason: if error.raw_os_error() == Some(libc::EPERM)
                        && self.is_container(&artifact.path)
                        && !crate::permissions::has_full_disk_access(&self.home)
                    {
                        PROTECTED_CONTAINER.to_string()
                    } else {
                        error.to_string()
                    },
                }),
            }
        }

        let containers = result.planned.iter().filter(|artifact| self.is_container(&artifact.path)).count();
        if !apply && containers > 0 && !crate::permissions::has_full_disk_access(&self.home) {
            result.notes.push(format!(
                "MacLean has no Full Disk Access, so macOS may keep {} app {}. Give it Full Disk Access in System Settings › Privacy & Security to remove {}.",
                containers,
                if containers == 1 { "container" } else { "containers" },
                if containers == 1 { "it" } else { "them" }
            ));
        }
        result
    }

    /// An app's sandbox or group container, which macOS protects.
    fn is_container(&self, path: &str) -> bool {
        let library = format!("{}/Library/", safety::resolve(&self.home.to_string_lossy()));
        let resolved = safety::resolve(path);
        ["Containers/", "Group Containers/"]
            .iter()
            .any(|folder| resolved.starts_with(&format!("{}{}", library, folder)))
    }

    /// What goes with an app once its bundle is gone: the login items that
    /// opened it and its Dock tile. Each step that fails says so in `notes`.
    fn after_app_removed(&self, app_path: &str, notes: &mut Vec<String>) {
        if !crate::dock::app_gone(app_path) {
            return;
        }
        if let Err(note) = crate::uninstaller::remove_login_items(app_path) {
            notes.push(note);
        }
        match crate::dock::remove_app(app_path) {
            Ok(0) => {}
            Ok(_) => notes.push("Removed it from the Dock.".to_string()),
            Err(note) => notes.push(format!("{}; remove it from the Dock by hand", note)),
        }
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

/// Why a container is left: macOS refused to let it go.
pub const PROTECTED_CONTAINER: &str =
    "kept by macOS, which protects app containers; give MacLean Full Disk Access in System Settings › Privacy & Security, then remove it again";

/// The label of a user launch agent: a plist directly in the person's
/// `~/Library/LaunchAgents`. None for anything else.
fn user_agent_label(path: &str, home: &Path) -> Option<String> {
    let resolved = safety::resolve(path);
    let agents = format!("{}/Library/LaunchAgents/", safety::resolve(&home.to_string_lossy()));
    let name = resolved.strip_prefix(&agents)?;
    if name.contains('/') || !name.to_lowercase().ends_with(".plist") {
        return None;
    }
    let plist = crate::plist_reader::dictionary(Path::new(&resolved))?;
    crate::plist_reader::string("Label", &plist).filter(|label| !label.is_empty() && !label.contains('/'))
}

/// Stops a user launch agent before its plist is removed. Removing only the
/// file leaves the agent loaded, running and restarting until the next log
/// in. An agent that will not stop keeps its plist, so it is not left
/// running with nothing on disk to say what it is.
fn stop_user_agent(path: &str, home: &Path) -> Result<(), String> {
    if unsafe { libc::geteuid() } == 0 {
        return Ok(());
    }
    let Some(label) = user_agent_label(path, home) else { return Ok(()) };
    let service = format!("gui/{}/{}", unsafe { libc::getuid() }, label);
    let wait = std::time::Duration::from_secs(10);
    let loaded = crate::process_runner::run("/bin/launchctl", &["print".to_string(), service.clone()], wait);
    if loaded.status != 0 {
        return Ok(());
    }
    let stopped = crate::process_runner::run("/bin/launchctl", &["bootout".to_string(), service.clone()], wait);
    let still = crate::process_runner::run("/bin/launchctl", &["print".to_string(), service], wait);
    if stopped.status == 0 || still.status != 0 {
        Ok(())
    } else {
        Err(format!("launch agent {} could not be stopped, so it was kept: {}", label, stopped.stderr.trim()))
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

#[cfg(test)]
mod agent_tests {
    use super::*;

    /// A plist directly in the person's LaunchAgents is an agent, by its
    /// label; anything else is left to the ordinary removal.
    #[test]
    fn only_a_user_launch_agent_plist_is_stopped_first() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let agents = home.join("Library/LaunchAgents");
        std::fs::create_dir_all(agents.join("nested")).unwrap();
        let plist = "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>Label</key><string>test.maclean.never-loaded</string></dict></plist>";
        std::fs::write(agents.join("agent.plist"), plist).unwrap();
        std::fs::write(agents.join("nested/agent.plist"), plist).unwrap();
        assert_eq!(user_agent_label(&agents.join("agent.plist").to_string_lossy(), &home).as_deref(), Some("test.maclean.never-loaded"));
        assert_eq!(user_agent_label(&agents.join("nested/agent.plist").to_string_lossy(), &home), None);
        assert_eq!(user_agent_label("/Library/LaunchAgents/agent.plist", &home), None);
        // Not loaded, so nothing is stopped and the removal goes ahead.
        assert_eq!(stop_user_agent(&agents.join("agent.plist").to_string_lossy(), &home), Ok(()));
    }
}

#[cfg(test)]
mod container_tests {
    use super::*;

    /// Without Full Disk Access a refused container is reported as kept by
    /// macOS, and the preview says so before anything is removed.
    #[test]
    fn a_container_macos_keeps_is_reported_as_kept() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let containers = home.join("Library/Containers");
        let container = containers.join("com.example.kept");
        std::fs::create_dir_all(&container).unwrap();
        let locked = container.join("data.bin");
        std::fs::write(&locked, b"x").unwrap();
        let name = std::ffi::CString::new(locked.to_string_lossy().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::chflags(name.as_ptr(), libc::UF_IMMUTABLE as _) }, 0);
        let artifact = ArtifactBuilder::make(
            &container.to_string_lossy(),
            &containers.to_string_lossy(),
            "Sandbox container",
            "",
            Risk::Caution,
            true,
        )
        .unwrap();
        let cleaner = ArtifactCleaner::new(home.clone());
        let preview = cleaner.clean(std::slice::from_ref(&artifact), false, true, true);
        let result = cleaner.clean(std::slice::from_ref(&artifact), true, true, true);
        unsafe { libc::chflags(name.as_ptr(), 0) };
        assert!(preview.notes.iter().any(|note| note.contains("Full Disk Access")), "{:?}", preview.notes);
        assert!(result.deleted.is_empty());
        assert_eq!(result.failed.len(), 1);
        assert_eq!(result.failed[0].reason, PROTECTED_CONTAINER);
    }
}
