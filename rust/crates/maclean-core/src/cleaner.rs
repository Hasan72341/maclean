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
                result.skipped.push(CleanFailure {
                    path: item.path.clone(),
                    reason: error.to_string(),
                });
                continue;
            }

            if !options.apply {
                result.planned.push(item.clone());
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
        safety::validate(
            &item.path,
            &self.roots.roots(rule),
            &self.home,
            rule.targets_root_itself(),
        )?;
        safety::validate_identity(&item.path, item.device, item.inode)
    }
}
