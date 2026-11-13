use crate::date::Date;
use crate::file_sizer;
use crate::models::{JunkCategory, JunkItem, ScanReport};
use crate::rules::{self, JunkRule, RuleMode, RuleRoots};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Excluded,
    Claimed,
    SymbolicLink,
    Empty,
    BelowMinimum(i64),
}

impl SkipReason {
    pub fn text(&self) -> &'static str {
        match self {
            SkipReason::Excluded => "excluded by rule",
            SkipReason::Claimed => "already claimed by another rule",
            SkipReason::SymbolicLink => "symbolic link",
            SkipReason::Empty => "empty",
            SkipReason::BelowMinimum(_) => "below minimum size",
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

            let started = Instant::now();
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

                let list = candidates(rule, root, self.large_file_threshold);
                emit(ScanEvent::RootEntered {
                    rule_id: rule.id.clone(),
                    path: root.to_string_lossy().into_owned(),
                    entries: list.len(),
                });

                for candidate in list {
                    if is_cancelled() {
                        break;
                    }
                    examined += 1;
                    let path = crate::safety::standardized(&candidate.to_string_lossy());
                    let name = candidate
                        .file_name()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if rule.is_excluded(&name) {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::Excluded,
                        });
                        continue;
                    }
                    if is_claimed(&path, &claimed) {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::Claimed,
                        });
                        continue;
                    }

                    emit(ScanEvent::Measuring {
                        rule_id: rule.id.clone(),
                        path: path.clone(),
                    });
                    let size = file_sizer::measure(&candidate);
                    if size.is_symbolic_link {
                        emit(ScanEvent::EntrySkipped {
                            rule_id: rule.id.clone(),
                            path,
                            reason: SkipReason::SymbolicLink,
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
                    };
                    items.push(item.clone());
                    rule_items += 1;
                    rule_bytes += size.bytes;
                    rule_files += size.files;
                    emit(ScanEvent::ItemFound(item));
                }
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
        ScanReport::new(items)
    }
}

fn candidates(rule: &JunkRule, root: &Path, large_file_threshold: i64) -> Vec<PathBuf> {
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
    let mut matches = Vec::new();
    collect_large_files(root, rule, cutoff, threshold, &mut matches);
    matches
}

fn collect_large_files(
    dir: &Path,
    rule: &JunkRule,
    cutoff: Option<Date>,
    threshold: i64,
    matches: &mut Vec<PathBuf>,
) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if rule.is_excluded(&name) {
            continue;
        }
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
        if metadata.file_type().is_dir() {
            collect_large_files(&path, rule, cutoff, threshold, matches);
            continue;
        }
        if let Some(cutoff) = cutoff {
            if let Ok(modified) = metadata.modified() {
                if Date::from_system_time(modified) > cutoff {
                    continue;
                }
            }
        }
        let size = (metadata.blocks() as i64).saturating_mul(512);
        if size >= threshold {
            matches.push(path);
        }
    }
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
