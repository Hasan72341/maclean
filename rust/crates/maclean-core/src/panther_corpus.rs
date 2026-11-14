use crate::macho;
use crate::safety;
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::time::Duration;

#[derive(Debug)]
pub enum PantherCorpusError {
    Open(String),
    Query(String),
}

impl fmt::Display for PantherCorpusError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PantherCorpusError::Open(message) => {
                write!(formatter, "could not open corpus: {}", message)
            }
            PantherCorpusError::Query(message) => {
                write!(formatter, "corpus query failed: {}", message)
            }
        }
    }
}

impl std::error::Error for PantherCorpusError {}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorpusInfo {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub update_date: Option<String>,
    pub hash_rules: usize,
    pub path_rules: usize,
    pub launch_agent_rules: usize,
    pub safari_extension_rules: usize,
    pub chrome_extension_rules: usize,
    pub homepage_rules: usize,
    pub profile_rules: usize,
    #[serde(rename = "teamIDRules")]
    pub team_id_rules: usize,
    pub section_hash_rules: usize,
    pub yara_rules: usize,
    pub scan_targets: usize,
}

#[derive(Clone, Debug)]
pub struct MalwareInfo {
    pub name: String,
    pub kind: String,
    pub info_link: Option<String>,
}

#[derive(Clone, Debug)]
pub struct HashRule {
    pub rule_id: String,
    pub size: i64,
    pub hash: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct PathRule {
    pub rule_id: String,
    pub path: String,
    pub name_regex: Option<String>,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct LaunchAgentRule {
    pub rule_id: String,
    pub regex: String,
    pub contents: Option<String>,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct SafariExtensionRule {
    pub rule_id: String,
    pub regex: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct ChromeExtensionRule {
    pub rule_id: String,
    pub extension_id: String,
    pub contents_regex: Option<String>,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct HomepageRule {
    pub rule_id: String,
    pub regex: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct ProfileRule {
    pub rule_id: String,
    pub regex: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct TeamIDRule {
    pub rule_id: String,
    pub team_id: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct SectionHashRule {
    pub rule_id: String,
    pub segment: String,
    pub section: String,
    pub size: i64,
    pub hash: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct YaraRule {
    pub rule_id: String,
    pub category: String,
    pub text: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct ScanTarget {
    pub path_id: String,
    pub path: String,
    pub risk_score: i64,
    pub depth_limit: Option<i64>,
    pub requires_root: bool,
    pub exclusions: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct PantherCorpus {
    pub path: String,
    pub version: Option<String>,
    pub update_date: Option<String>,
    pub malware: HashMap<i64, MalwareInfo>,
    pub known_sizes: HashSet<i64>,
    pub hash_rules_by_size_and_hash: HashMap<i64, HashMap<String, Vec<HashRule>>>,
    pub exact_path_rules: HashMap<String, Vec<PathRule>>,
    pub parent_path_rules: HashMap<String, Vec<PathRule>>,
    pub launch_agent_rules: Vec<LaunchAgentRule>,
    pub safari_extension_rules: Vec<SafariExtensionRule>,
    pub chrome_extension_rules: Vec<ChromeExtensionRule>,
    pub homepage_rules: Vec<HomepageRule>,
    pub profile_rules: Vec<ProfileRule>,
    pub team_id_rules: HashMap<String, Vec<TeamIDRule>>,
    pub section_rules: HashMap<String, Vec<SectionHashRule>>,
    pub section_keys: HashSet<String>,
    pub yara_rules: Vec<YaraRule>,
    pub yara_dependencies: Vec<String>,
    pub scan_targets: Vec<ScanTarget>,
    pub info: CorpusInfo,
}

struct Loader<'a> {
    connection: &'a Connection,
    home: &'a Path,
    include_extended: bool,
}

impl PantherCorpus {
    pub fn load(
        path: &str,
        home: &Path,
        include_extended: bool,
    ) -> Result<PantherCorpus, PantherCorpusError> {
        let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|error| PantherCorpusError::Open(error.to_string()))?;
        let _ = connection.busy_timeout(Duration::from_millis(2000));
        let loader = Loader {
            connection: &connection,
            home,
            include_extended,
        };
        loader.load(path)
    }
}

impl<'a> Loader<'a> {
    fn load(&self, path: &str) -> Result<PantherCorpus, PantherCorpusError> {
        let mut malware: HashMap<i64, MalwareInfo> = HashMap::new();
        self.query(
            "SELECT ID, Name, Type, InfoLink FROM Malware",
            |row| {
                let Ok(Some(id)) = row.get::<_, Option<i64>>(0) else {
                    return;
                };
                malware.insert(
                    id,
                    MalwareInfo {
                        name: row
                            .get::<_, Option<String>>(1)
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| "Unknown".to_string()),
                        kind: row
                            .get::<_, Option<String>>(2)
                            .ok()
                            .flatten()
                            .unwrap_or_else(|| "unknown".to_string()),
                        info_link: row.get::<_, Option<String>>(3).ok().flatten(),
                    },
                );
            },
        )?;

        let mut known_sizes = HashSet::new();
        let mut hash_index: HashMap<i64, HashMap<String, Vec<HashRule>>> = HashMap::new();
        self.load_hashes("MalwareRuleHash", &mut known_sizes, &mut hash_index)?;
        if self.include_extended {
            self.load_hashes(
                "MalwareRuleHash_Extended",
                &mut known_sizes,
                &mut hash_index,
            )?;
        }

        let mut exact_path_rules: HashMap<String, Vec<PathRule>> = HashMap::new();
        let mut parent_path_rules: HashMap<String, Vec<PathRule>> = HashMap::new();
        self.load_paths("MalwareRulePath", &mut exact_path_rules, &mut parent_path_rules)?;
        if self.include_extended {
            self.load_paths(
                "MalwareRulePath_Extended",
                &mut exact_path_rules,
                &mut parent_path_rules,
            )?;
        }

        let mut launch_agent_rules = Vec::new();
        self.load_launch_agents("MalwareRuleLaunchAgent", &mut launch_agent_rules)?;
        if self.include_extended {
            self.load_launch_agents(
                "MalwareRuleLaunchAgent_Extended",
                &mut launch_agent_rules,
            )?;
        }

        let mut safari_extension_rules = Vec::new();
        self.load_safari_extensions("MalwareRuleSafariExtension", &mut safari_extension_rules)?;
        if self.include_extended {
            self.load_safari_extensions(
                "MalwareRuleSafariExtension_Extended",
                &mut safari_extension_rules,
            )?;
        }

        let mut chrome_extension_rules = Vec::new();
        self.load_chrome_extensions("MalwareRuleChromeExtension", &mut chrome_extension_rules)?;
        if self.include_extended {
            self.load_chrome_extensions(
                "MalwareRuleChromeExtension_Extended",
                &mut chrome_extension_rules,
            )?;
        }

        let mut homepage_rules = Vec::new();
        self.load_homepages("MalwareRuleHomepage", &mut homepage_rules)?;
        if self.include_extended {
            self.load_homepages("MalwareRuleHomepage_Extended", &mut homepage_rules)?;
        }

        let mut profile_rules = Vec::new();
        self.load_profiles("MalwareRuleProfile", &mut profile_rules)?;
        if self.include_extended {
            self.load_profiles("MalwareRuleProfile_Extended", &mut profile_rules)?;
        }

        let mut team_id_rules: HashMap<String, Vec<TeamIDRule>> = HashMap::new();
        self.load_team_ids("MalwareRuleTeamID", &mut team_id_rules)?;
        if self.include_extended {
            self.load_team_ids("MalwareRuleTeamID_Extended", &mut team_id_rules)?;
        }

        let mut section_rules: HashMap<String, Vec<SectionHashRule>> = HashMap::new();
        let mut section_keys = HashSet::new();
        self.load_sections(
            "MalwareRuleSectionHashData",
            "MalwareRuleSectionHash",
            &mut section_rules,
            &mut section_keys,
        )?;
        if self.include_extended {
            self.load_sections(
                "MalwareRuleSectionHashData_Extended",
                "MalwareRuleSectionHash_Extended",
                &mut section_rules,
                &mut section_keys,
            )?;
        }

        let mut yara_rules = Vec::new();
        self.load_yara("MalwareRuleYara", &mut yara_rules)?;
        if self.include_extended {
            self.load_yara("MalwareRuleYara_Extended", &mut yara_rules)?;
        }

        let mut yara_dependencies = Vec::new();
        let mut seen_dependencies = HashSet::new();
        self.query("SELECT Dependency FROM MalwareRuleYaraDependencies", |row| {
            let Ok(Some(dependency)) = row.get::<_, Option<String>>(0) else {
                return;
            };
            let trimmed = dependency.trim().to_string();
            if !trimmed.is_empty() && seen_dependencies.insert(trimmed.clone()) {
                yara_dependencies.push(trimmed);
            }
        })?;

        let mut exclusions: HashMap<String, Vec<String>> = HashMap::new();
        self.query(
            "SELECT ScanPathID, ExclusionPatterns FROM ScanExclusionPath",
            |row| {
                let Ok(Some(path_id)) = row.get::<_, Option<String>>(0) else {
                    return;
                };
                let Ok(Some(pattern)) = row.get::<_, Option<String>>(1) else {
                    return;
                };
                if pattern.is_empty() {
                    return;
                }
                exclusions
                    .entry(path_id)
                    .or_default()
                    .push(normalize_path(&pattern, self.home));
            },
        )?;

        let mut scan_targets = Vec::new();
        self.query(
            "SELECT PathID, PathPattern, RiskScore, ScanDepthLimit, IsRootRequired FROM ScanTargetPath",
            |row| {
                let Ok(Some(path_id)) = row.get::<_, Option<String>>(0) else {
                    return;
                };
                let Ok(Some(raw_path)) = row.get::<_, Option<String>>(1) else {
                    return;
                };
                if raw_path.is_empty() {
                    return;
                }
                let depth_limit = row.get::<_, Option<i64>>(3).ok().flatten();
                scan_targets.push(ScanTarget {
                    path: normalize_path(&raw_path, self.home),
                    risk_score: row.get::<_, Option<i64>>(2).ok().flatten().unwrap_or(0),
                    depth_limit,
                    requires_root: row.get::<_, Option<i64>>(4).ok().flatten().unwrap_or(0) != 0,
                    exclusions: exclusions.get(&path_id).cloned().unwrap_or_default(),
                    path_id,
                });
            },
        )?;

        let mut version = None;
        let mut update_date = None;
        self.query("SELECT Version, UpdateDate FROM Metadata LIMIT 1", |row| {
            version = row.get::<_, Option<String>>(0).ok().flatten();
            update_date = row.get::<_, Option<String>>(1).ok().flatten();
        })?;

        let hash_rule_count = hash_index
            .values()
            .map(|by_hash| by_hash.values().map(Vec::len).sum::<usize>())
            .sum();
        let info = CorpusInfo {
            path: path.to_string(),
            version: version.clone(),
            update_date: update_date.clone(),
            hash_rules: hash_rule_count,
            path_rules: exact_path_rules.values().map(Vec::len).sum::<usize>()
                + parent_path_rules.values().map(Vec::len).sum::<usize>(),
            launch_agent_rules: launch_agent_rules.len(),
            safari_extension_rules: safari_extension_rules.len(),
            chrome_extension_rules: chrome_extension_rules.len(),
            homepage_rules: homepage_rules.len(),
            profile_rules: profile_rules.len(),
            team_id_rules: team_id_rules.values().map(Vec::len).sum(),
            section_hash_rules: section_rules.values().map(Vec::len).sum(),
            yara_rules: yara_rules.len(),
            scan_targets: scan_targets.len(),
        };

        scan_targets.sort_by_key(|target| std::cmp::Reverse(target.risk_score));

        Ok(PantherCorpus {
            path: path.to_string(),
            version,
            update_date,
            malware,
            known_sizes,
            hash_rules_by_size_and_hash: hash_index,
            exact_path_rules,
            parent_path_rules,
            launch_agent_rules,
            safari_extension_rules,
            chrome_extension_rules,
            homepage_rules,
            profile_rules,
            team_id_rules,
            section_rules,
            section_keys,
            yara_rules,
            yara_dependencies,
            scan_targets,
            info,
        })
    }

    fn load_hashes(
        &self,
        table: &str,
        known_sizes: &mut HashSet<i64>,
        hash_index: &mut HashMap<i64, HashMap<String, Vec<HashRule>>>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, Size, Hash, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(size)) = row.get::<_, Option<i64>>(1) else {
                return;
            };
            let Ok(Some(raw_hash)) = row.get::<_, Option<String>>(2) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(3) else {
                return;
            };
            if size <= 0 {
                return;
            }
            let hash = raw_hash.trim().to_lowercase();
            if hash.len() != 64 || !hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return;
            }
            let rule = HashRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                size,
                hash: hash.clone(),
                malware_id,
            };
            known_sizes.insert(size);
            hash_index
                .entry(size)
                .or_default()
                .entry(hash)
                .or_default()
                .push(rule);
        })
    }

    fn load_paths(
        &self,
        table: &str,
        exact: &mut HashMap<String, Vec<PathRule>>,
        parent: &mut HashMap<String, Vec<PathRule>>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, Path, NameRegex, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(raw_path)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(3) else {
                return;
            };
            if raw_path.is_empty() {
                return;
            }
            let normalized = normalize_path(&raw_path, self.home);
            let name_regex = row
                .get::<_, Option<String>>(2)
                .ok()
                .flatten()
                .filter(|value| !value.is_empty());
            let rule = PathRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                path: normalized.clone(),
                name_regex: name_regex.clone(),
                malware_id,
            };
            if name_regex.is_none() {
                exact.entry(normalized).or_default().push(rule);
            } else {
                parent.entry(normalized).or_default().push(rule);
            }
        })
    }

    fn load_launch_agents(
        &self,
        table: &str,
        rules: &mut Vec<LaunchAgentRule>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, Regex, Contents, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(regex)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(3) else {
                return;
            };
            if regex.is_empty() {
                return;
            }
            rules.push(LaunchAgentRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                regex,
                contents: row
                    .get::<_, Option<String>>(2)
                    .ok()
                    .flatten()
                    .filter(|value| !value.is_empty()),
                malware_id,
            });
        })
    }

    fn load_safari_extensions(
        &self,
        table: &str,
        rules: &mut Vec<SafariExtensionRule>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, Regex, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(regex)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(2) else {
                return;
            };
            if regex.is_empty() {
                return;
            }
            rules.push(SafariExtensionRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                regex,
                malware_id,
            });
        })
    }

    fn load_chrome_extensions(
        &self,
        table: &str,
        rules: &mut Vec<ChromeExtensionRule>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, ExtensionID, ContentsRegex, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(extension_id)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(3) else {
                return;
            };
            if extension_id.is_empty() {
                return;
            }
            rules.push(ChromeExtensionRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                extension_id,
                contents_regex: row
                    .get::<_, Option<String>>(2)
                    .ok()
                    .flatten()
                    .filter(|value| !value.is_empty()),
                malware_id,
            });
        })
    }

    fn load_homepages(
        &self,
        table: &str,
        rules: &mut Vec<HomepageRule>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, Regex, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(regex)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(2) else {
                return;
            };
            if regex.is_empty() {
                return;
            }
            rules.push(HomepageRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                regex,
                malware_id,
            });
        })
    }

    fn load_profiles(
        &self,
        table: &str,
        rules: &mut Vec<ProfileRule>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, IdentifierRegex, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(regex)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(2) else {
                return;
            };
            if regex.is_empty() {
                return;
            }
            rules.push(ProfileRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                regex,
                malware_id,
            });
        })
    }

    fn load_team_ids(
        &self,
        table: &str,
        rules: &mut HashMap<String, Vec<TeamIDRule>>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, TeamID, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(team_id)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(2) else {
                return;
            };
            if team_id.is_empty() {
                return;
            }
            let normalized = team_id.to_uppercase();
            rules.entry(normalized.clone()).or_default().push(TeamIDRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                team_id: normalized,
                malware_id,
            });
        })
    }

    fn load_sections(
        &self,
        data_table: &str,
        rule_table: &str,
        rules: &mut HashMap<String, Vec<SectionHashRule>>,
        keys: &mut HashSet<String>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!(
            "SELECT d.RuleID, d.Segment, d.Section, d.Size, d.Hash, r.MalwareID
             FROM {} d
             LEFT JOIN {} r ON r.RuleID = d.RuleID",
            data_table, rule_table
        );
        self.query(&sql, |row| {
            let Ok(Some(segment)) = row.get::<_, Option<String>>(1) else {
                return;
            };
            let Ok(Some(section)) = row.get::<_, Option<String>>(2) else {
                return;
            };
            let Ok(Some(size)) = row.get::<_, Option<i64>>(3) else {
                return;
            };
            let Ok(Some(raw_hash)) = row.get::<_, Option<String>>(4) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(5) else {
                return;
            };
            if segment.is_empty() || section.is_empty() || size <= 0 {
                return;
            }
            let hash = raw_hash.trim().to_lowercase();
            if hash.len() != 64 || !hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
                return;
            }
            let rule = SectionHashRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                segment: segment.clone(),
                section: section.clone(),
                size,
                hash: hash.clone(),
                malware_id,
            };
            rules
                .entry(macho::section_key_with_hash(
                    &segment, &section, size, &hash,
                ))
                .or_default()
                .push(rule);
            keys.insert(macho::section_key(&segment, &section, size));
        })
    }

    fn load_yara(
        &self,
        table: &str,
        rules: &mut Vec<YaraRule>,
    ) -> Result<(), PantherCorpusError> {
        let sql = format!("SELECT RuleID, Category, YaraRule, MalwareID FROM {}", table);
        self.query(&sql, |row| {
            let Ok(Some(text)) = row.get::<_, Option<String>>(2) else {
                return;
            };
            let Ok(Some(malware_id)) = row.get::<_, Option<i64>>(3) else {
                return;
            };
            if text.is_empty() {
                return;
            }
            rules.push(YaraRule {
                rule_id: row
                    .get::<_, Option<String>>(0)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                category: row
                    .get::<_, Option<String>>(1)
                    .ok()
                    .flatten()
                    .unwrap_or_default(),
                text,
                malware_id,
            });
        })
    }

    fn query(
        &self,
        sql: &str,
        mut body: impl FnMut(&rusqlite::Row<'_>),
    ) -> Result<(), PantherCorpusError> {
        let mut statement = self
            .connection
            .prepare(sql)
            .map_err(|error| PantherCorpusError::Query(error.to_string()))?;
        let mut rows = statement
            .query([])
            .map_err(|error| PantherCorpusError::Query(error.to_string()))?;
        while let Some(row) = rows
            .next()
            .map_err(|error| PantherCorpusError::Query(error.to_string()))?
        {
            body(row);
        }
        Ok(())
    }
}

pub fn normalize_path(path: &str, home: &Path) -> String {
    let expanded = crate::rules::expand_tilde(path);
    let _ = home;
    safety::resolve(&expanded)
}
