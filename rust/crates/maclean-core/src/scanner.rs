use crate::date::Date;
use crate::fastwalk;
use crate::file_sizer;
use crate::models::{JunkCategory, JunkItem, ScanReport};
use crate::rules::{self, JunkRule, RuleMode, RuleRoots};
use rayon::prelude::*;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Excluded,
    Claimed,
    SymbolicLink,
    Empty,
    BelowMinimum(i64),
    /// The rule's time budget ran out before this entry was measured.
    TimeLimit,
    /// Nothing in it could be read, so it is not known to be empty.
    Unreadable,
    /// Changed more recently than the rule's minimum age.
    TooRecent,
}

impl SkipReason {
    pub fn text(&self) -> &'static str {
        match self {
            SkipReason::Excluded => "excluded by rule",
            SkipReason::Claimed => "already claimed by another rule",
            SkipReason::SymbolicLink => "symbolic link",
            SkipReason::Empty => "empty",
            SkipReason::BelowMinimum(_) => "below minimum size",
            SkipReason::TimeLimit => "time limit reached",
            SkipReason::Unreadable => "could not be read, so its size is unknown",
            SkipReason::TooRecent => "changed too recently",
        }
    }
}

#[derive(Clone, Debug)]
pub enum ScanEvent {
    RuleStarted {
        rule_id: String,
        title: String,
        category: JunkCategory,
        roots: usize,
    },
    RuleSkipped {
        rule_id: String,
        title: String,
        reason: String,
    },
    RootMissing {
        rule_id: String,
        path: String,
    },
    RootEntered {
        rule_id: String,
        path: String,
        entries: usize,
    },
    Measuring {
        rule_id: String,
        path: String,
    },
    EntrySkipped {
        rule_id: String,
        path: String,
        reason: SkipReason,
    },
    ItemFound(JunkItem),
    RuleFinished {
        rule_id: String,
        title: String,
        items: i64,
        files: i64,
        bytes: i64,
        examined: i64,
        seconds: f64,
    },
    Cancelled,
}

#[derive(Default)]
pub struct ScanOptions<'a> {
    pub categories: Option<&'a HashSet<JunkCategory>>,
    pub min_bytes: i64,
    pub rules: Option<Vec<JunkRule>>,
    pub observer: Option<&'a mut dyn FnMut(&ScanEvent)>,
    pub is_cancelled: Option<&'a dyn Fn() -> bool>,
}

pub struct JunkScanner {
    large_file_threshold: i64,
    roots: RuleRoots,
}

impl JunkScanner {
    pub fn new(
        home: PathBuf,
        include_system_paths: bool,
        large_file_threshold: i64,
    ) -> JunkScanner {
        JunkScanner {
            roots: RuleRoots::new(home, include_system_paths),
            large_file_threshold,
        }
    }

    pub fn scan(&self, categories: Option<&HashSet<JunkCategory>>, min_bytes: i64) -> ScanReport {
        self.scan_with(ScanOptions {
            categories,
            min_bytes,
            rules: None,
            observer: None,
            is_cancelled: None,
        })
    }

    /// Scans with optional verbose events. `rules` defaults to the active rule
    /// set; `is_cancelled` is polled between entries.
    pub fn scan_with(&self, options: ScanOptions<'_>) -> ScanReport {
        let all_rules = match options.rules {
            Some(rules) => rules,
            None => rules::all(),
        };
        let cancelled = options.is_cancelled;
        let is_cancelled = || cancelled.map(|probe| probe()).unwrap_or(false);
        let mut observer = options.observer;
        let mut emit = |event: ScanEvent| {
            if let Some(callback) = observer.as_mut() {
                (**callback)(&event);
            }
        };

        let mut items: Vec<JunkItem> = Vec::new();
        let mut claimed: HashSet<String> = HashSet::new();
        let mut timed_out: Vec<String> = Vec::new();
        // Taken once, when the first rule with owners is reached.
        let mut in_use: Option<Option<crate::in_use::InUse>> = None;

        for rule in &all_rules {
            if is_cancelled() {
                emit(ScanEvent::Cancelled);
                break;
            }
            if let Some(categories) = options.categories {
                if !categories.contains(&rule.category) {
                    continue;
                }
            }
            if rule.requires_root && unsafe { libc::geteuid() } != 0 {
                emit(ScanEvent::RuleSkipped {
                    rule_id: rule.id.clone(),
                    title: rule.title.clone(),
                    reason: "needs administrator rights".to_string(),
                });
                continue;
            }

            if !rule.owners.is_empty() {
                let now = in_use.get_or_insert_with(crate::in_use::InUse::now);
                let reason = match now {
                    None => Some("could not tell whether its app is running".to_string()),
                    Some(now) => now.running_owner(&rule.owners).map(|owner| format!("{} is running", owner)),
                };
                if let Some(reason) = reason {
                    emit(ScanEvent::RuleSkipped { rule_id: rule.id.clone(), title: rule.title.clone(), reason });
                    continue;
                }
            }
            let cutoff = rule.min_age_hours.map(|hours| crate::date::Date::now().secs - i64::from(hours) * 3_600);

            let started = Instant::now();
            // Mole bounds its Cloud & Office section as a whole.
            let deadline = (rule.id == crate::rules::CLOUD_OFFICE_RULE)
                .then(|| started + crate::timeouts::cloud_office_budget(std::time::Duration::from_secs(300)));
            let mut out_of_time = false;
            let rule_roots = self.roots.roots(rule);
            emit(ScanEvent::RuleStarted {
                rule_id: rule.id.clone(),
                title: rule.title.clone(),
                category: rule.category,
                roots: rule_roots.len(),
            });
            let mut rule_items = 0;
            let mut rule_bytes: i64 = 0;
            let mut rule_files: i64 = 0;
            let mut examined: i64 = 0;

            for root in &rule_roots {
                if is_cancelled() {
                    break;
                }
                if !root.exists() {
                    emit(ScanEvent::RootMissing {
                        rule_id: rule.id.clone(),
                        path: root.to_string_lossy().into_owned(),
                    });
                    continue;
                }

                let mut list = candidates(rule, root, self.large_file_threshold);
                if let Some(filter) = rule.filter {
                    list = filter.select(&self.roots.home, root, list);
                }
                emit(ScanEvent::RootEntered {
                    rule_id: rule.id.clone(),
                    path: root.to_string_lossy().into_owned(),
                    entries: list.len(),
                });

                let mut filtered: Vec<(PathBuf, String)> = Vec::new();
                for candidate in list {
                    examined += 1;
                    let name = candidate
                        .file_name()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if rule.is_excluded(&name)
                        || rule.kept_if_holding.iter().any(|inside| fs::symlink_metadata(candidate.join(inside)).is_ok())
                    {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path: crate::safety::standardized(&candidate.to_string_lossy()),
                            reason: SkipReason::Excluded,
                        });
                        continue;
                    }
                    filtered.push((candidate, name));
                }

                for (candidate, _) in &filtered {
                    emit(ScanEvent::Measuring {
                        rule_id: rule.id.clone(),
                        path: crate::safety::standardized(&candidate.to_string_lossy()),
                    });
                }
                let tool = match &rule.location {
                    crate::rules::Location::Tool(id) => Some(id.as_str()),
                    _ => None,
                };
                let home = &self.roots.home;
                let sizes: Vec<Option<file_sizer::SizeInfo>> = filtered
                    .par_iter()
                    .map(|(candidate, _)| {
                        let late = deadline.map_or(false, |deadline| Instant::now() >= deadline);
                        if late {
                            return None;
                        }
                        // What the tool would free, where that is not the whole folder.
                        if let Some(size) = tool.and_then(|id| crate::tool_cleanups::estimate(id, candidate, home)) {
                            return Some(size);
                        }
                        Some(file_sizer::measure_within(candidate, Some(ITEM_SIZE_LIMIT)))
                    })
                    .collect();

                for ((candidate, _name), size) in filtered.into_iter().zip(sizes) {
                    if is_cancelled() {
                        break;
                    }
                    let path = crate::safety::standardized(&candidate.to_string_lossy());
                    let Some(size) = size else {
                        // Claimed, so User caches does not list it after all:
                        // past the budget, the rest is left for the next clean.
                        out_of_time = true;
                        claimed.insert(path.clone());
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::TimeLimit,
                        });
                        continue;
                    };
                    if is_claimed(&path, &claimed) {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::Claimed,
                        });
                        continue;
                    }

                    if size.is_symbolic_link {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::SymbolicLink,
                        });
                        continue;
                    }
                    if size.files == 0 && size.unreadable > 0 {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::Unreadable,
                        });
                        continue;
                    }
                    if size.files == 0 {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::Empty,
                        });
                        continue;
                    }
                    if let (Some(cutoff), Some(modified)) = (cutoff, size.modified) {
                        if modified.secs > cutoff {
                            emit(ScanEvent::EntrySkipped { rule_id: rule.id.clone(), path, reason: SkipReason::TooRecent });
                            continue;
                        }
                    }
                    if size.bytes < options.min_bytes {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::BelowMinimum(size.bytes),
                        });
                        continue;
                    }

                    claimed.insert(path.clone());
                    let item = JunkItem {
                        path,
                        bytes: size.bytes,
                        files: size.files,
                        rule_id: rule.id.clone(),
                        rule_title: rule.title.clone(),
                        category: rule.category,
                        risk: rule.risk,
                        autoselect: rule.autoselect,
                        requires_root: rule.requires_root,
                        is_directory: size.is_directory,
                        modified: size.modified,
                        device: size.device,
                        inode: size.inode,
                        partial: size.unreadable > 0,
                    };
                    items.push(item.clone());
                    rule_items += 1;
                    rule_bytes += size.bytes;
                    rule_files += size.files;
                    emit(ScanEvent::ItemFound(item));
                }
            }
            if out_of_time {
                timed_out.push(rule.title.clone());
                emit(ScanEvent::RuleSkipped {
                    rule_id: rule.id.clone(),
                    title: rule.title.clone(),
                    reason: "time limit reached, skipped remaining items".to_string(),
                });
            }
            emit(ScanEvent::RuleFinished {
                rule_id: rule.id.clone(),
                title: rule.title.clone(),
                items: rule_items,
                files: rule_files,
                bytes: rule_bytes,
                examined,
                seconds: started.elapsed().as_secs_f64(),
            });
        }

        items.sort_by(|lhs, rhs| {
            if lhs.category != rhs.category {
                return lhs.category.order().cmp(&rhs.category.order());
            }
            rhs.bytes.cmp(&lhs.bytes)
        });
        ScanReport { items, timed_out }
    }
}

/// The longest one item is sized for. A folder bigger than can be walked in
/// this time is listed with the size counted so far, marked as a lower bound.
const ITEM_SIZE_LIMIT: std::time::Duration = std::time::Duration::from_secs(90);

pub(crate) fn candidates(rule: &JunkRule, root: &Path, large_file_threshold: i64) -> Vec<PathBuf> {
    match &rule.mode {
        RuleMode::Contents => match fs::read_dir(root) {
            Ok(entries) => entries.flatten().map(|entry| entry.path()).collect(),
            Err(_) => Vec::new(),
        },
        RuleMode::Whole => vec![root.to_path_buf()],
        RuleMode::LargeFiles(older_than_days) => {
            large_files(root, rule, *older_than_days, large_file_threshold)
        }
    }
}

fn large_files(
    root: &Path,
    rule: &JunkRule,
    older_than_days: Option<i64>,
    threshold: i64,
) -> Vec<PathBuf> {
    let cutoff = older_than_days.map(|days| Date::now().adding_days(-days));
    collect_large_files(root, rule, cutoff, threshold)
}

fn collect_large_files(
    dir: &Path,
    rule: &JunkRule,
    cutoff: Option<Date>,
    threshold: i64,
) -> Vec<PathBuf> {
    let mut matches: Vec<PathBuf> = Vec::new();
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in fastwalk::read_dir(dir) {
        if entry.name.starts_with('.') || rule.is_excluded(&entry.name) {
            continue;
        }
        let path = dir.join(&entry.name);
        if entry.is_symlink {
            continue;
        }
        if entry.is_dir {
            subdirs.push(path);
            continue;
        }
        if let Some(cutoff) = cutoff {
            if entry.modified.map(|modified| modified > cutoff).unwrap_or(false) {
                continue;
            }
        }
        if entry.alloc_size >= threshold {
            matches.push(path);
        }
    }
    let children: Vec<Vec<PathBuf>> = subdirs
        .par_iter()
        .map(|subdir| collect_large_files(subdir, rule, cutoff, threshold))
        .collect();
    for mut found in children {
        matches.append(&mut found);
    }
    matches
}

fn is_claimed(path: &str, claimed: &HashSet<String>) -> bool {
    if claimed.contains(path) {
        return true;
    }
    let mut current = PathBuf::from(path);
    loop {
        let parent = match current.parent() {
            Some(parent) => parent.to_path_buf(),
            None => return false,
        };
        if parent == current || parent.as_os_str() == "/" {
            return false;
        }
        if claimed.contains(&parent.to_string_lossy().into_owned()) {
            return true;
        }
        current = parent;
    }
}
