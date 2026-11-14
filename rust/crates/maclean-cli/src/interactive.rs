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
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Clean,
    Uninstall,
    Optimize,
    Analyze,
    Status,
    Purge,
    Installer,
    History,
    TouchId,
    Completion,
    Help,
    Quit,
}

pub fn menu() -> Vec<(Action, MenuItem)> {
    [
        (Action::Clean, "Clean", "Free up disk space: caches, logs and leftovers"),
        (Action::Uninstall, "Uninstall", "Remove apps completely, with their files"),
        (Action::Optimize, "Optimize", "Refresh caches and services"),
        (Action::Analyze, "Analyze", "Explore disk usage"),
        (Action::Status, "Status", "Monitor system health"),
        (Action::Purge, "Purge", "Remove rebuildable project artifacts"),
        (Action::Installer, "Installer", "Find and remove installer files"),
        (Action::History, "History", "Review recent cleanup activity"),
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

/// Turns junk items into rows, keeping the size that will be reported.
pub fn junk_choices(items: &[JunkItem]) -> Vec<Choice> {
    items
        .iter()
        .map(|item| Choice {
            path: item.path.clone(),
            bytes: item.bytes,
            preselected: item.autoselect,
        })
        .collect()
}

pub fn artifact_choices(artifacts: &[Artifact]) -> Vec<Choice> {
    artifacts
        .iter()
        .map(|artifact| Choice {
            path: artifact.path.clone(),
            bytes: artifact.bytes,
            preselected: artifact.autoselect,
        })
        .collect()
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
        lines.push(format!("Removed {} item(s).", count));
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
            "Would remove {} item(s), {}.",
            result.planned.len(),
            tui::human_bytes(planned)
        ));
        lines.push("Nothing was changed.".to_string());
    }
    if !result.skipped.is_empty() {
        lines.push(format!(
            "{} item(s) skipped by safety checks.",
            result.skipped.len()
        ));
    }
    if !result.failed.is_empty() {
        lines.push(format!(
            "{} item(s) could not be removed.",
            result.failed.len()
        ));
    }
    lines
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Confirmation {
    pub title: String,
    pub lines: Vec<String>,
}

/// The explicit confirmation step before anything is removed.
pub fn confirmation(title: &str, result: &ArtifactCleanResult, permanent: bool) -> Confirmation {
    let planned: i64 = result.planned.iter().map(|artifact| artifact.bytes).sum();
    let mut lines = vec![format!(
        "{} item(s), {}.",
        result.planned.len(),
        tui::human_bytes(planned)
    )];
    lines.push(if permanent {
        "They will be deleted permanently, bypassing the Trash.".to_string()
    } else {
        "They will be moved to the Trash, so they can be recovered.".to_string()
    });
    for artifact in result.planned.iter().take(8) {
        lines.push(format!("  {}", artifact.path));
    }
    if result.planned.len() > 8 {
        lines.push(format!("  … and {} more", result.planned.len() - 8));
    }
    Confirmation {
        title: title.to_string(),
        lines,
    }
}

/// Reads the whitelist for `mode`, or returns an empty one when the file is
/// absent. A real read error is returned so the caller can stop.
pub fn whitelist(mode: Mode, home: &Path) -> Result<Whitelist, String> {
    let paths = ConfigPaths::from_environment();
    config::Whitelist::load(&paths, mode, home)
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
        assert_eq!(entries.len(), 12);
        let actions: Vec<Action> = entries.iter().map(|(action, _)| *action).collect();
        for action in [
            Action::Clean,
            Action::Uninstall,
            Action::Optimize,
            Action::Analyze,
            Action::Status,
            Action::Purge,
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
        let choices = junk_choices(&items);
        assert_eq!(choices.len(), 2);
        assert!(choices[0].preselected);
        assert!(!choices[1].preselected);
        assert_eq!(choices[1].bytes, 200);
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
