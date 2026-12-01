use crate::artifact::component_count;
use crate::models::{JunkCategory, JunkItem, ScanReport};
use crate::removal::{self, RemovalOutcome};
use crate::rules::{self, JunkRule, RuleRoots};
use crate::safety;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct CleanFailure {
    pub path: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct CleanResult {
    pub planned: Vec<JunkItem>,
    pub moved_to_trash: Vec<JunkItem>,
    pub deleted: Vec<JunkItem>,
    pub skipped: Vec<CleanFailure>,
    pub failed: Vec<CleanFailure>,
}

impl CleanResult {
    pub fn reclaimed_bytes(&self) -> i64 {
        self.deleted.iter().map(|item| item.bytes).sum()
    }

    pub fn trashed_bytes(&self) -> i64 {
        self.moved_to_trash.iter().map(|item| item.bytes).sum()
    }
}

#[derive(Clone, Debug, Default)]
pub struct CleanOptions {
    pub apply: bool,
    pub permanent: bool,
    pub include_caution: bool,
    pub categories: Option<HashSet<JunkCategory>>,
}

impl CleanOptions {
    pub fn select(&self, report: &ScanReport) -> Vec<JunkItem> {
        report
            .items
            .iter()
            .filter(|item| {
                if let Some(categories) = &self.categories {
                    if !categories.contains(&item.category) {
                        return false;
                    }
                }
                let Some(rule) = rules::rule(&item.rule_id) else {
                    return false;
                };
                if rule.scan_only {
                    let selected_category = self
                        .categories
                        .as_ref()
                        .map(|categories| categories.contains(&rule.category))
                        .unwrap_or(false);
                    if !selected_category || !self.include_caution {
                        return false;
                    }
                }
                if !rule.autoselect && !self.include_caution {
                    return false;
                }
                if rule.requires_root && unsafe { libc::geteuid() } != 0 {
                    return false;
                }
                true
            })
            .cloned()
            .collect()
    }
}

/// Why an entry planned for removal stayed: looked at again just before
/// removing, it no longer meets its rule's condition.
pub const CONDITION_CHANGED: &str = "it no longer meets its rule's condition, so it was kept";

/// Why a version folder planned for removal stayed.
pub const KEPT_VERSION: &str = "it is now the version in use or one of the newest, so it was kept";

pub struct Cleaner {
    home: PathBuf,
    roots: RuleRoots,
}

impl Cleaner {
    pub fn new(home: PathBuf, include_system_paths: bool) -> Cleaner {
        Cleaner {
            roots: RuleRoots::new(home.clone(), include_system_paths),
            home,
        }
    }

    pub fn clean(&self, items: &[JunkItem], options: &CleanOptions) -> CleanResult {
        let mut result = CleanResult::default();
        let mut ordered: Vec<&JunkItem> = items.iter().collect();
        ordered.sort_by_key(|item| std::cmp::Reverse(component_count(&item.path)));
        // One look at what is open, just before removing: the scan may be
        // minutes old, and an app may have started since.
        let in_use = if options.apply { Some(crate::in_use::InUse::now()) } else { None };
        let _removing = options.apply.then(crate::interrupt::Removing::start);
        // Each tool runs once, however many of its folders are listed.
        let mut tool_runs: std::collections::HashMap<String, Result<Option<i64>, String>> = std::collections::HashMap::new();

        for item in ordered {
            let Some(rule) = rules::rule(&item.rule_id) else {
                result.skipped.push(CleanFailure {
                    path: item.path.clone(),
                    reason: format!("unknown rule {}", item.rule_id),
                });
                continue;
            };
            if rule.requires_root && unsafe { libc::geteuid() } != 0 {
                result.skipped.push(CleanFailure {
                    path: item.path.clone(),
                    reason: "requires root".to_string(),
                });
                continue;
            }

            if let Err(error) = self.validate(item, &rule) {
                let reason = match error {
                    safety::SafetyError::Changed(text) if text == CONDITION_CHANGED => text,
                    // The version folders to keep are worked out again now:
                    // this one has since become the one in use, or a newer one.
                    safety::SafetyError::OutsideAllowedRoot(_) if rule.keep.is_some() => KEPT_VERSION.to_string(),
                    error => error.to_string(),
                };
                result.skipped.push(CleanFailure { path: item.path.clone(), reason });
                continue;
            }

            if !options.apply {
                result.planned.push(item.clone());
                continue;
            }
            if crate::interrupt::stop_requested() {
                result.skipped.push(CleanFailure { path: item.path.clone(), reason: crate::interrupt::NOT_REACHED.to_string() });
                continue;
            }
            let busy = match &in_use {
                // A tool knows which of its own entries are in use.
                Some(Some(now)) => now
                    .running_owner(&rule.owners)
                    .map(|owner| format!("{} is running", owner))
                    .or_else(|| if matches!(rule.location, rules::Location::Tool(_)) { None } else { now.reason(&item.path, &self.home) }),
                Some(None) => Some("could not check whether it is in use".to_string()),
                None => None,
            };
            if let Some(reason) = busy {
                result.skipped.push(CleanFailure { path: item.path.clone(), reason: format!("{}; left for a later clean", reason) });
                continue;
            }

            if let rules::Location::Tool(id) = &rule.location {
                // The tool cleans its own folder; nothing is removed here.
                let first = !tool_runs.contains_key(id);
                // Docker's and Nix's stores are not measured: the tool says.
                let measured = !matches!(id.as_str(), "tool-docker" | "tool-nix");
                let before = if measured { crate::file_sizer::measure(Path::new(&item.path)).bytes } else { 0 };
                let outcome = tool_runs.entry(id.clone()).or_insert_with(|| crate::tool_cleanups::run(id, Path::new(&item.path), &self.home)).clone();
                match outcome {
                    Ok(reported) => {
                        let freed = match reported {
                            Some(bytes) => if first { bytes } else { 0 },
                            None if measured => (before - crate::file_sizer::measure(Path::new(&item.path)).bytes).max(0),
                            None => item.bytes,
                        };
                        let mut cleaned = item.clone();
                        cleaned.bytes = freed;
                        result.deleted.push(cleaned);
                    }
                    Err(reason) => result.failed.push(CleanFailure { path: item.path.clone(), reason }),
                }
                continue;
            }

            match removal::remove(Path::new(&item.path), options.permanent, &self.home) {
                Ok(RemovalOutcome::Deleted) => result.deleted.push(item.clone()),
                Ok(RemovalOutcome::Trashed) => result.moved_to_trash.push(item.clone()),
                Err(error) => result.failed.push(CleanFailure {
                    path: item.path.clone(),
                    reason: error.to_string(),
                }),
            }
        }

        result
    }

    fn validate(&self, item: &JunkItem, rule: &JunkRule) -> Result<(), safety::SafetyError> {
        let roots = self.roots.roots(rule);
        safety::validate(&item.path, &roots, &self.home, rule.targets_root_itself())?;
        safety::validate_identity(&item.path, item.device, item.inode)?;
        if let Some(filter) = rule.filter {
            // The condition, looked at again among the entries there now.
            let path = Path::new(&item.path);
            let root = if rule.targets_root_itself() { Some(path) } else { path.parent() };
            let still = root.map_or(false, |root| {
                roots.iter().any(|candidate| safety::resolve(&candidate.to_string_lossy()) == safety::resolve(&root.to_string_lossy()))
                    && filter
                        .select(&self.home, root, crate::scanner::candidates(rule, root, i64::MAX))
                        .iter()
                        .any(|left| safety::resolve(&left.to_string_lossy()) == safety::resolve(&item.path))
            });
            if !still {
                return Err(safety::SafetyError::Changed(CONDITION_CHANGED.to_string()));
            }
        }
        Ok(())
    }
}
