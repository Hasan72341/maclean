//! The interactive menu, selection lists and summaries.
//!
//! Every action here ends in a command that the caller runs through the normal
//! flag path. Selection lists only choose *what* to pass; the confirmation and
//! removal rules live in the command implementations, so an interactive run
//! can never bypass `--dry-run` or the explicit confirmation step.

use crate::config::{self, ConfigPaths, Mode, Whitelist};
use crate::tui::{self, Choice, MenuItem};
use maclean_core::artifact::{Artifact, ArtifactCleanResult};
use maclean_core::models::JunkItem;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Clean,
    Uninstall,
    Optimize,
    Analyze,
    Status,
    Purge,
    Dev,
    Installer,
    History,
    TouchId,
    Completion,
    Duplicates,
    LargeFiles,
    Help,
    Quit,
}

/// How this run's removals are described: deleting is the default, the
/// Trash is a setting (`--to-trash` for one run).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Removal {
    pub permanent: bool,
}

impl Removal {
    pub fn preferred() -> Removal {
        Removal { permanent: maclean_core::removal::preferred_permanent() }
    }

    /// "Delete these 3 items?" or "Move these 3 items to the Trash?"
    pub fn question(&self, what: &str) -> String {
        if self.permanent {
            format!("Delete {}?", what)
        } else {
            format!("Move {} to the Trash?", what)
        }
    }

    /// What happens to `count` items: "It is deleted permanently…" or
    /// "They go to the Trash…".
    pub fn promise(&self, count: usize) -> &'static str {
        match (self.permanent, count == 1) {
            (true, true) => "It is deleted permanently and cannot be recovered.",
            (true, false) => "They are deleted permanently and cannot be recovered.",
            (false, true) => "It goes to the Trash, so it can be put back.",
            (false, false) => "They go to the Trash, so they can be put back.",
        }
    }

    /// The two answers of a removal confirmation, naming what each does.
    pub fn answers(&self, count: usize) -> (&'static str, &'static str) {
        (
            if self.permanent { "Yes, delete permanently" } else { "Yes, move to the Trash" },
            if count == 1 { "No, keep it" } else { "No, keep them" },
        )
    }

    pub fn doing(&self) -> &'static str {
        if self.permanent {
            "Deleting…"
        } else {
            "Moving to the Trash…"
        }
    }

    /// "Deleted" or "Moved to the Trash", to start a result line.
    pub fn done(&self) -> &'static str {
        if self.permanent {
            "Deleted"
        } else {
            "Moved to the Trash"
        }
    }

    /// The key hint: "delete" or "move to Trash".
    pub fn key(&self) -> &'static str {
        if self.permanent {
            "delete"
        } else {
            "move to Trash"
        }
    }

    /// The hint under a dry run.
    pub fn rerun(&self) -> &'static str {
        // Under mo, running the command without --dry-run removes.
        if crate::mole_compat::entered_as_mole() {
            return if self.permanent {
                "Run it again without --dry-run to delete them."
            } else {
                "Run it again without --dry-run to move them to the Trash."
            };
        }
        if self.permanent {
            "Re-run with --apply --yes to delete them (add --to-trash to move them to the Trash instead)."
        } else {
            "Re-run with --apply --yes to move them to the Trash (add --permanent to delete them)."
        }
    }
}

/// What the menu's actions work on. Shift+Tab cycles this folder → system →
/// user, skipping this folder when the menu was not opened in one that is
/// safe to clean.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Scope {
    Folder(PathBuf),
    System,
    User,
}

impl Scope {
    pub fn starting(folder: Option<&Path>) -> Scope {
        match folder {
            Some(folder) => Scope::Folder(folder.to_path_buf()),
            None => Scope::User,
        }
    }

    pub fn next(&self, folder: Option<&Path>) -> Scope {
        match self {
            Scope::Folder(_) => Scope::System,
            Scope::System => Scope::User,
            Scope::User => Scope::starting(folder).or_system(),
        }
    }

    fn or_system(self) -> Scope {
        if self == Scope::User {
            Scope::System
        } else {
            self
        }
    }

    /// The mode line under the menu.
    pub fn label(&self, home: &Path) -> String {
        match self {
            Scope::Folder(folder) => format!(
                "{} {} {}",
                tui::tone(tui::Tone::Accent, "⏵"),
                tui::tone(tui::Tone::Bold, "this folder"),
                tui::tone(tui::Tone::Dim, &format!("· {}", short_path(&folder.to_string_lossy(), home)))
            ),
            Scope::User => format!(
                "{} {} {}",
                tui::tone(tui::Tone::Accent, "⏵⏵"),
                tui::tone(tui::Tone::Bold, "user"),
                tui::tone(tui::Tone::Dim, &format!("· {} and your apps", short_path(&home.to_string_lossy(), home)))
            ),
            Scope::System => format!(
                "{} {} {}",
                tui::tone(tui::Tone::Warning, "⏵⏵⏵"),
                tui::tone(tui::Tone::Warning, "system"),
                tui::tone(tui::Tone::Dim, "· the whole Mac, admin asked when needed")
            ),
        }
    }
}

/// The folder the menu may work inside: the working directory when it sits
/// below the home folder (or on another disk) and outside the places apps
/// and the system keep their data.
pub fn folder_scope(cwd: &Path, home: &Path) -> Option<PathBuf> {
    let cwd = std::fs::canonicalize(cwd).ok()?;
    let home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    if let Ok(rest) = cwd.strip_prefix(&home) {
        let first = rest.components().next()?.as_os_str().to_string_lossy().into_owned();
        if matches!(first.as_str(), "Library" | ".Trash" | "Applications") {
            return None;
        }
        return Some(cwd);
    }
    // A folder on an external disk, never the disk itself.
    if let Ok(rest) = cwd.strip_prefix("/Volumes") {
        if rest.components().count() >= 2 {
            return Some(cwd);
        }
    }
    None
}

/// The menu for a scope. This folder has no apps, Homebrew or system
/// tasks; system has no per-user tools.
pub fn menu_for(scope: &Scope) -> Vec<(Action, MenuItem)> {
    let entries: Vec<(Action, &str, &str)> = match scope {
        Scope::Folder(_) => vec![
            (Action::Purge, "Purge", "Rebuildable build folders in this folder"),
            (Action::Clean, "Junk", ".DS_Store, crash logs, editor and temporary files"),
            (Action::Analyze, "Analyze", "What takes space here; remove from the browser"),
            (Action::LargeFiles, "Large files", "Files of 50 MB or more in this folder, biggest first"),
            (Action::Installer, "Installer", "Disk images, packages and archives in this folder"),
            (Action::Duplicates, "Duplicates", "Identical files in this folder"),
            (Action::Help, "Help", "Show the command reference"),
            (Action::Quit, "Quit", "Leave without changing anything"),
        ],
        Scope::System => vec![
            (Action::Clean, "Clean", "System caches, logs and downloaded updates (admin)"),
            (Action::Analyze, "Analyze", "Folder sizes from / down, by kind"),
            (Action::Optimize, "Optimize", "Refresh caches and services"),
            (Action::Status, "Status", "CPU, memory, disk, network, battery and the busiest processes"),
            (Action::TouchId, "Touch ID", "Configure Touch ID for sudo"),
            (Action::History, "History", "Past cleanups and the files each one removed"),
            (Action::Help, "Help", "Show the command reference"),
            (Action::Quit, "Quit", "Leave without changing anything"),
        ],
        Scope::User => return menu(),
    };
    entries
        .into_iter()
        .map(|(action, title, detail)| (action, MenuItem { title: title.to_string(), detail: detail.to_string() }))
        .collect()
}

pub fn menu() -> Vec<(Action, MenuItem)> {
    [
        (Action::Clean, "Clean", "Free up disk space: caches, logs and leftovers"),
        (Action::Uninstall, "Uninstall", "Remove apps completely, with their files"),
        (Action::Optimize, "Optimize", "Refresh caches and services"),
        (Action::Analyze, "Analyze", "Folder sizes in your home, by kind; remove from the browser"),
        (Action::Status, "Status", "CPU, memory, disk, network, battery and the busiest processes"),
        (Action::Purge, "Purge", "Remove rebuildable build folders, project by project"),
        (Action::Dev, "Developer", "Xcode, Android, package and editor caches"),
        (Action::Installer, "Installer", "Find and remove installer files"),
        (Action::History, "History", "Past cleanups and the files each one removed"),
        (Action::TouchId, "Touch ID", "Configure Touch ID for sudo"),
        (Action::Completion, "Completion", "Print a shell completion script"),
        (Action::Help, "Help", "Show the command reference"),
        (Action::Quit, "Quit", "Leave without changing anything"),
    ]
    .into_iter()
    .map(|(action, title, detail)| {
        (
            action,
            MenuItem {
                title: title.to_string(),
                detail: detail.to_string(),
            },
        )
    })
    .collect()
}

/// Junk grouped by category, the biggest category first and the biggest
/// item first inside it. The order is the one the rows are shown in, so the
/// returned items line up with the choices.
pub fn order_junk(items: Vec<JunkItem>) -> Vec<JunkItem> {
    let mut totals: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for item in &items {
        *totals.entry(item.category.title().to_string()).or_default() += item.bytes;
    }
    let mut items = items;
    items.sort_by(|a, b| {
        let (ta, tb) = (totals[a.category.title()], totals[b.category.title()]);
        tb.cmp(&ta)
            .then_with(|| a.category.title().cmp(b.category.title()))
            .then_with(|| b.bytes.cmp(&a.bytes))
    });
    items
}

/// Turns junk items into rows, keeping the size that will be reported.
pub fn junk_choices(items: &[JunkItem], home: &Path) -> Vec<Choice> {
    items
        .iter()
        .map(|item| Choice {
            path: short_path(&item.path, home),
            bytes: item.bytes,
            preselected: item.autoselect,
            detail: if item.autoselect {
                item.rule_title.clone()
            } else {
                format!("{} · review", item.rule_title)
            },
            group: Some(item.category.title().to_string()),
        })
        .collect()
}

/// The project a build folder belongs to: the nearest folder at or above
/// the engine's project folder that holds `.git` (a repository or a
/// worktree), so `src/__pycache__` and `tests/__pycache__` of one repository
/// sit together. Without one, the engine's project folder.
pub fn project_of(allowed_root: &str) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    project_of_within(allowed_root, home.as_deref())
}

/// [`project_of`], never climbing to `home` or above it: a repository there
/// is a dotfiles repository, not the project, and would lump every project
/// without its own `.git` under one heading.
pub fn project_of_within(allowed_root: &str, home: Option<&Path>) -> String {
    let start = Path::new(allowed_root);
    for folder in start.ancestors().take(8) {
        if folder.parent().is_none() || home.is_some_and(|home| home.starts_with(folder)) {
            break;
        }
        if folder.join(".git").exists() {
            return folder.to_string_lossy().to_string();
        }
    }
    allowed_root.to_string()
}

/// Build folders grouped by project, the biggest project first, the way
/// `mo purge` lists them.
pub fn order_by_project(artifacts: Vec<Artifact>) -> Vec<Artifact> {
    let mut projects: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut totals: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for artifact in &artifacts {
        let project = projects
            .entry(artifact.allowed_root.clone())
            .or_insert_with(|| project_of(&artifact.allowed_root))
            .clone();
        *totals.entry(project).or_default() += artifact.bytes;
    }
    let key = |artifact: &Artifact| projects[&artifact.allowed_root].clone();
    let mut artifacts = artifacts;
    artifacts.sort_by(|a, b| {
        let (pa, pb) = (key(a), key(b));
        totals[&pb]
            .cmp(&totals[&pa])
            .then_with(|| pa.cmp(&pb))
            .then_with(|| b.bytes.cmp(&a.bytes))
    });
    artifacts
}

/// What a build folder is and why it was or wasn't picked, without the
/// project name the engine's detail starts with.
pub fn artifact_note(artifact: &Artifact, by_project: bool) -> String {
    if !by_project {
        return if artifact.detail.is_empty() {
            artifact.group.clone()
        } else {
            format!("{} · {}", artifact.group, artifact.detail)
        };
    }
    let mut parts = vec![artifact.group.clone()];
    parts.extend(artifact.detail.split(" · ").skip(1).map(str::to_string));
    parts.join(" · ")
}

/// A build folder's path inside its project.
pub fn path_in_project(path: &str, project: &str, home: &Path) -> String {
    path.strip_prefix(&format!("{}/", project))
        .map(str::to_string)
        .unwrap_or_else(|| short_path(path, home))
}

pub fn artifact_choices(artifacts: &[Artifact], home: &Path, by_project: bool) -> Vec<Choice> {
    artifacts
        .iter()
        .map(|artifact| {
            let project = by_project.then(|| project_of(&artifact.allowed_root));
            Choice {
                path: match &project {
                    Some(project) => path_in_project(&artifact.path, project, home),
                    None => short_path(&artifact.path, home),
                },
                bytes: artifact.bytes,
                preselected: artifact.autoselect,
                detail: artifact_note(artifact, by_project),
                group: project.map(|project| short_path(&project, home)),
            }
        })
        .collect()
}

/// `~/…` for paths in the home folder.
pub fn short_path(path: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    if path == home {
        return "~".to_string();
    }
    match path.strip_prefix(&format!("{}/", home)) {
        Some(rest) => format!("~/{}", rest),
        None => path.to_string(),
    }
}

/// Applies the picked indices back onto the items so the command path sees a
/// normal, validated list. Never widens what the command will accept.
pub fn pick_items(items: &[JunkItem], indices: &[usize]) -> Vec<JunkItem> {
    indices
        .iter()
        .filter_map(|index| items.get(*index))
        .cloned()
        .collect()
}

pub fn pick_artifacts(artifacts: &[Artifact], indices: &[usize]) -> Vec<Artifact> {
    indices
        .iter()
        .filter_map(|index| artifacts.get(*index))
        .cloned()
        .collect()
}

/// The summary shown after a selection is confirmed. It states exactly what
/// happened: a preview is never described as freed space.
pub fn summary(applied: bool, result: &ArtifactCleanResult) -> Vec<String> {
    let planned: i64 = result.planned.iter().map(|artifact| artifact.bytes).sum();
    let trashed = result.trashed_bytes();
    let deleted = result.reclaimed_bytes();
    let mut lines: Vec<String> = Vec::new();
    if applied {
        let count = result.moved_to_trash.len() + result.deleted.len();
        lines.push(format!("Removed {}.", tui::amount(count, "item")));
        if trashed > 0 {
            lines.push(format!(
                "{} moved to the Trash; empty the Trash to reclaim it.",
                tui::human_bytes(trashed)
            ));
        }
        if deleted > 0 {
            lines.push(format!("{} deleted permanently.", tui::human_bytes(deleted)));
        }
    } else {
        lines.push(format!(
            "Would remove {}, {}.",
            tui::amount(result.planned.len(), "item"),
            tui::human_bytes(planned)
        ));
        lines.push("Nothing was changed.".to_string());
    }
    if !result.skipped.is_empty() {
        lines.push(format!(
            "{} skipped by safety checks.",
            tui::amount(result.skipped.len(), "item")
        ));
    }
    if !result.failed.is_empty() {
        lines.push(format!(
            "{} could not be removed.",
            tui::amount(result.failed.len(), "item")
        ));
    }
    lines
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirmation {
    pub title: String,
    pub lines: Vec<String>,
    pub count: usize,
}

/// The explicit confirmation step before anything is removed.
pub fn confirmation(title: &str, result: &ArtifactCleanResult, permanent: bool) -> Confirmation {
    let planned: i64 = result.planned.iter().map(|artifact| artifact.bytes).sum();
    let mut lines = vec![format!(
        "{}, {}.",
        tui::amount(result.planned.len(), "item"),
        tui::human_bytes(planned)
    )];
    lines.push(Removal { permanent }.promise(result.planned.len()).to_string());
    let mut biggest: Vec<&Artifact> = result.planned.iter().collect();
    biggest.sort_by_key(|artifact| std::cmp::Reverse(artifact.bytes));
    for artifact in biggest.into_iter().take(8) {
        lines.push(format!("  {}", artifact.path));
    }
    if result.planned.len() > 8 {
        lines.push(format!("  … and {} more", result.planned.len() - 8));
    }
    Confirmation {
        title: format!(
            "{} · {} {}?",
            title,
            if permanent { "delete" } else { "move to the Trash" },
            tui::amount(result.planned.len(), "item")
        ),
        lines,
        count: result.planned.len(),
    }
}

/// Reads the whitelist for `mode`, or returns an empty one when the file is
/// absent. A real read error is returned so the caller can stop.
pub fn whitelist(mode: Mode, home: &Path) -> Result<Whitelist, String> {
    let paths = ConfigPaths::from_environment();
    config::Whitelist::load(&paths, mode, home)
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    #[test]
    fn shift_tab_cycles_folder_system_user() {
        let folder = PathBuf::from("/Users/me/code");
        let start = Scope::starting(Some(&folder));
        assert_eq!(start, Scope::Folder(folder.clone()));
        let second = start.next(Some(&folder));
        assert_eq!(second, Scope::System);
        let third = second.next(Some(&folder));
        assert_eq!(third, Scope::User);
        assert_eq!(third.next(Some(&folder)), Scope::Folder(folder));
        // Without a usable folder the cycle is user ↔ system.
        assert_eq!(Scope::starting(None), Scope::User);
        assert_eq!(Scope::User.next(None), Scope::System);
        assert_eq!(Scope::System.next(None), Scope::User);
    }

    #[test]
    fn this_folder_hides_apps_and_system_tasks() {
        let actions: Vec<Action> = menu_for(&Scope::Folder(PathBuf::from("/x"))).into_iter().map(|(action, _)| action).collect();
        for hidden in [Action::Uninstall, Action::Optimize, Action::Dev, Action::Status, Action::TouchId] {
            assert!(!actions.contains(&hidden), "{:?} is not a folder action", hidden);
        }
        for shown in [Action::Purge, Action::Clean, Action::Analyze, Action::Installer, Action::LargeFiles] {
            assert!(actions.contains(&shown));
        }
        let system: Vec<Action> = menu_for(&Scope::System).into_iter().map(|(action, _)| action).collect();
        assert!(!system.contains(&Action::Purge) && !system.contains(&Action::Uninstall));
        assert_eq!(menu_for(&Scope::User).len(), menu().len());
    }

    #[test]
    fn only_ordinary_folders_can_be_the_scope() {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        for folder in ["code/app", "Library/Caches", ".Trash/x", "Applications/A"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        assert_eq!(folder_scope(&home.join("code/app"), &home), Some(home.join("code/app")));
        assert_eq!(folder_scope(&home, &home), None, "home itself is the user scope");
        assert_eq!(folder_scope(&home.join("Library/Caches"), &home), None);
        assert_eq!(folder_scope(&home.join(".Trash/x"), &home), None);
        assert_eq!(folder_scope(&home.join("Applications/A"), &home), None);
        assert_eq!(folder_scope(Path::new("/usr"), &home), None);
        assert_eq!(folder_scope(Path::new("/"), &home), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use maclean_core::models::{JunkCategory, Risk};

    fn item(path: &str, bytes: i64, autoselect: bool) -> JunkItem {
        JunkItem {
            path: path.to_string(),
            bytes,
            files: 1,
            rule_id: "test".to_string(),
            rule_title: "Test".to_string(),
            category: JunkCategory::System,
            risk: Risk::Safe,
            autoselect,
            requires_root: false,
            is_directory: false,
            modified: None,
            device: None,
            inode: None,
            partial: false,
        }
    }

    fn artifact(path: &str, bytes: i64) -> Artifact {
        Artifact {
            path: path.to_string(),
            bytes,
            files: 1,
            group: "Group".to_string(),
            detail: String::new(),
            risk: Risk::Safe,
            autoselect: true,
            allowed_root: "/tmp".to_string(),
            is_directory: false,
            modified: None,
            device: None,
            inode: None,
        }
    }

    #[test]
    fn menu_lists_every_destination_once() {
        let entries = menu();
        assert_eq!(entries.len(), 13);
        let actions: Vec<Action> = entries.iter().map(|(action, _)| *action).collect();
        for action in [
            Action::Clean,
            Action::Uninstall,
            Action::Optimize,
            Action::Analyze,
            Action::Status,
            Action::Purge,
            Action::Dev,
            Action::Installer,
            Action::History,
            Action::TouchId,
            Action::Completion,
            Action::Help,
            Action::Quit,
        ] {
            assert!(actions.contains(&action), "menu missing {:?}", action);
        }
    }

    #[test]
    fn choices_keep_preselection_and_size() {
        let items = vec![item("/a", 100, true), item("/b", 200, false)];
        let choices = junk_choices(&items, Path::new("/Users/me"));
        assert_eq!(choices.len(), 2);
        assert!(choices[0].preselected);
        assert!(!choices[1].preselected);
        assert_eq!(choices[1].bytes, 200);
    }

    #[test]
    fn a_dotfiles_repository_at_home_is_not_a_project() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".git")).unwrap();
        let site = home.path().join("code/site");
        std::fs::create_dir_all(&site).unwrap();
        let root = site.to_string_lossy().to_string();
        assert_eq!(project_of_within(&root, Some(home.path())), root);
        std::fs::create_dir_all(home.path().join("code/.git")).unwrap();
        assert_eq!(
            project_of_within(&root, Some(home.path())),
            home.path().join("code").to_string_lossy()
        );
    }

    #[test]
    fn purge_rows_group_by_project_biggest_first() {
        let mut small = artifact("/p/small/node_modules", 5);
        small.allowed_root = "/p/small".to_string();
        small.group = "node_modules".to_string();
        let mut big_a = artifact("/p/big/target", 50);
        big_a.allowed_root = "/p/big".to_string();
        big_a.detail = "big · ignored by Git · in use".to_string();
        big_a.group = "Cargo target".to_string();
        let mut big_b = artifact("/p/big/web/node_modules", 20);
        big_b.allowed_root = "/p/big".to_string();
        let ordered = order_by_project(vec![small, big_b, big_a]);
        let paths: Vec<&str> = ordered.iter().map(|a| a.path.as_str()).collect();
        assert_eq!(paths, vec!["/p/big/target", "/p/big/web/node_modules", "/p/small/node_modules"]);
        let choices = artifact_choices(&ordered, Path::new("/Users/me"), true);
        assert_eq!(choices[0].path, "target");
        assert_eq!(choices[0].detail, "Cargo target · ignored by Git · in use");
        assert_eq!(choices[0].group.as_deref(), Some("/p/big"));
        assert_eq!(choices[2].group.as_deref(), Some("/p/small"));
    }

    #[test]
    fn picking_maps_indices_back_to_items() {
        let items = vec![item("/a", 1, true), item("/b", 2, true), item("/c", 3, true)];
        let picked = pick_items(&items, &[0, 2]);
        assert_eq!(picked.len(), 2);
        assert_eq!(picked[0].path, "/a");
        assert_eq!(picked[1].path, "/c");
        assert!(pick_items(&items, &[7]).is_empty());
    }

    #[test]
    fn whitelisted_items_never_reach_the_cleaner() {
        let items = vec![item("/Users/me/keep", 1, true), item("/Users/me/drop", 2, true)];
        let whitelist = Whitelist {
            patterns: vec!["/Users/me/keep".to_string()],
            warnings: Vec::new(),
            finder_metadata: false,
        };
        let kept = config::filter_items(items, &whitelist);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "/Users/me/drop");
    }

    #[test]
    fn artifact_whitelist_is_applied_too() {
        let artifacts = vec![artifact("/Users/me/keep", 1), artifact("/Users/me/drop", 2)];
        let whitelist = Whitelist {
            patterns: vec!["/Users/me/keep".to_string()],
            warnings: Vec::new(),
            finder_metadata: false,
        };
        let kept = config::filter_artifacts(artifacts, &whitelist);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].path, "/Users/me/drop");
    }

    #[test]
    fn summary_never_claims_a_preview_freed_space() {
        let mut result = ArtifactCleanResult::default();
        result.planned.push(artifact("/a", 1_000));
        let lines = summary(false, &result);
        assert!(lines.iter().any(|line| line.contains("Nothing was changed")));
        assert!(lines.iter().any(|line| line.contains("Would remove 1")));
    }

    #[test]
    fn summary_reports_trash_separately_from_deletion() {
        let mut result = ArtifactCleanResult::default();
        result.moved_to_trash.push(artifact("/a", 2_000));
        let lines = summary(true, &result);
        assert!(lines.iter().any(|line| line.contains("Removed 1 item")));
        assert!(lines.iter().any(|line| line.contains("Trash")));
    }

    #[test]
    fn confirmation_states_the_permanent_case() {
        let mut result = ArtifactCleanResult::default();
        result.planned.push(artifact("/a", 10));
        let normal = confirmation("Clean", &result, false);
        assert!(normal.lines.iter().any(|line| line.contains("Trash")));
        let permanent = confirmation("Clean", &result, true);
        assert!(permanent.lines.iter().any(|line| line.contains("permanently")));
    }
}
