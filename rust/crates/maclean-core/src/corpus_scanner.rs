use crate::corpus_yara;
use crate::macho;
use crate::panther_corpus::{CorpusInfo, PantherCorpus, ScanTarget};
use crate::plist_reader;
use crate::process_runner;
use crate::protection_config::{ScanConfiguration, ScanMode, ScanOption};
use crate::protection_scanner::{ProtectionFinding, Severity};
use crate::safety;
use crate::yara::YaraSummary;
use rayon::prelude::*;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

const MAX_FILES: usize = 200_000;
const MAX_FINDINGS: usize = 5_000;

#[derive(Clone, Debug)]
pub struct CorpusScanResult {
    pub findings: Vec<ProtectionFinding>,
    pub scanned_files: usize,
    pub info: CorpusInfo,
    pub yara: Option<YaraSummary>,
}

pub struct CorpusScanner<'a> {
    corpus: &'a PantherCorpus,
    configuration: &'a ScanConfiguration,
    home: &'a Path,
    run_yara: Option<bool>,
    yara_cache_directory: Option<PathBuf>,
    regex_cache: HashMap<String, Option<Regex>>,
    findings: Vec<ProtectionFinding>,
    seen: HashSet<String>,
    scanned_files: usize,
    yara_enabled: bool,
    yara_candidates: Vec<PathBuf>,
    yara_seen: HashSet<String>,
    excluded_scan_paths: HashSet<String>,
}

impl<'a> CorpusScanner<'a> {
    pub fn new(
        corpus: &'a PantherCorpus,
        configuration: &'a ScanConfiguration,
        home: &'a Path,
        run_yara: Option<bool>,
        yara_cache_directory: Option<PathBuf>,
    ) -> CorpusScanner<'a> {
        CorpusScanner {
            corpus,
            configuration,
            home,
            run_yara,
            yara_cache_directory,
            regex_cache: HashMap::new(),
            findings: Vec::new(),
            seen: HashSet::new(),
            scanned_files: 0,
            yara_enabled: false,
            yara_candidates: Vec::new(),
            yara_seen: HashSet::new(),
            excluded_scan_paths: HashSet::new(),
        }
    }

    pub fn scan(&mut self, extra_paths: &[PathBuf]) -> CorpusScanResult {
        self.findings.clear();
        self.seen.clear();
        self.scanned_files = 0;
        self.yara_candidates.clear();
        self.yara_seen.clear();

        self.excluded_scan_paths = HashSet::from([
            safety::resolve(&self.corpus.path),
            safety::resolve(&format!(
                "{}/Library/Application Support/MacLean",
                self.home.to_string_lossy()
            )),
        ]);
        if let Some(bundle) = application_bundle_path() {
            self.excluded_scan_paths.insert(safety::resolve(&bundle));
        }
        self.excluded_scan_paths.insert(safety::resolve(&format!(
            "{}/Library/Caches/maclean",
            self.home.to_string_lossy()
        )));
        if let Some(directory) = &self.yara_cache_directory {
            self.excluded_scan_paths
                .insert(safety::resolve(&directory.to_string_lossy()));
        }

        let only_explicit_paths = self.configuration.scan_option == ScanOption::DISK_URLS;
        self.yara_enabled = self.run_yara.unwrap_or(
            only_explicit_paths
                || self.configuration.scan_mode == ScanMode::Protected
                || self.configuration.scan_mode == ScanMode::Paranoid,
        );

        let mut targets: HashMap<String, ScanTarget> = HashMap::new();
        if !only_explicit_paths {
            for target in &self.corpus.scan_targets {
                match targets.get(&target.path) {
                    Some(existing) => {
                        targets.insert(
                            target.path.clone(),
                            ScanTarget {
                                path_id: existing.path_id.clone(),
                                path: existing.path.clone(),
                                risk_score: existing.risk_score.max(target.risk_score),
                                depth_limit: deeper(existing.depth_limit, target.depth_limit),
                                requires_root: existing.requires_root || target.requires_root,
                                exclusions: existing
                                    .exclusions
                                    .iter()
                                    .cloned()
                                    .chain(target.exclusions.iter().cloned())
                                    .collect::<HashSet<String>>()
                                    .into_iter()
                                    .collect(),
                            },
                        );
                    }
                    None => {
                        targets.insert(target.path.clone(), target.clone());
                    }
                }
            }
        }

        for extra in extra_paths {
            let path = safety::resolve(&extra.to_string_lossy());
            let target = ScanTarget {
                path_id: "user".to_string(),
                path: path.clone(),
                risk_score: 0,
                depth_limit: if self.configuration.max_enumeration_depth >= 0 {
                    Some(self.configuration.max_enumeration_depth)
                } else {
                    None
                },
                requires_root: false,
                exclusions: Vec::new(),
            };
            match targets.get(&path) {
                Some(existing) => {
                    targets.insert(
                        path.clone(),
                        ScanTarget {
                            path_id: existing.path_id.clone(),
                            path,
                            risk_score: existing.risk_score,
                            depth_limit: deeper(existing.depth_limit, target.depth_limit),
                            requires_root: existing.requires_root,
                            exclusions: existing.exclusions.clone(),
                        },
                    );
                }
                None => {
                    targets.insert(path, target);
                }
            }
        }

        let mut ordered: Vec<ScanTarget> = targets.into_values().collect();
        ordered.sort_by_key(|target| std::cmp::Reverse(target.risk_score));

        for target in ordered {
            if target.requires_root && unsafe { libc::geteuid() } != 0 {
                continue;
            }
            if self.scanned_files >= MAX_FILES || self.findings.len() >= MAX_FINDINGS {
                break;
            }
            if !Path::new(&target.path).exists() {
                continue;
            }

            let default_depth = self.configuration.max_enumeration_depth;
            let depth = match target.depth_limit {
                Some(limit) => {
                    if default_depth < 0 {
                        limit
                    } else {
                        limit.min(default_depth)
                    }
                }
                None => default_depth,
            };
            self.scan_target(&target, depth);
        }

        if !only_explicit_paths {
            if self
                .configuration
                .scan_option
                .contains(ScanOption::SAFARI_EXTENSIONS)
            {
                self.scan_safari_extension_roots();
            }
            if self
                .configuration
                .scan_option
                .contains(ScanOption::CHROME_EXTENSIONS)
            {
                self.scan_chrome_extension_roots();
            }
        }

        let mut yara_summary = None;
        if self.yara_enabled && !self.corpus.yara_rules.is_empty() {
            let cap: i64 = if self.configuration.scan_mode == ScanMode::Paranoid {
                300 * 1024 * 1024
            } else {
                50 * 1024 * 1024
            };
            match corpus_yara::export(self.corpus, self.yara_cache_directory.as_deref()) {
                Ok(bundle) => {
                    let result = corpus_yara::scan(
                        self.corpus,
                        &bundle,
                        &self.yara_candidates,
                        cap,
                    );
                    self.findings.extend(result.findings);
                    yara_summary = Some(result.summary);
                }
                Err(error) => {
                    yara_summary = Some(YaraSummary::new(None, None, 0, Some(error)));
                }
            }
        }

        self.scan_homepage_rules();
        self.scan_profile_rules();

        self.findings.sort_by(|lhs, rhs| {
            if lhs.severity != rhs.severity {
                return rhs.severity.rank().cmp(&lhs.severity.rank());
            }
            lhs.path
                .to_lowercase()
                .cmp(&rhs.path.to_lowercase())
                .then_with(|| lhs.path.cmp(&rhs.path))
        });

        CorpusScanResult {
            findings: self
                .findings
                .iter()
                .take(MAX_FINDINGS)
                .cloned()
                .collect(),
            scanned_files: self.scanned_files,
            info: self.corpus.info.clone(),
            yara: yara_summary,
        }
    }

    fn scan_target(&mut self, target: &ScanTarget, depth: i64) {
        let root = PathBuf::from(&target.path);
        let Ok(metadata) = fs::symlink_metadata(&root) else {
            return;
        };
        if metadata.file_type().is_symlink() {
            return;
        }

        if metadata.is_file() {
            let path = safety::resolve(&root.to_string_lossy());
            if self.is_excluded(&path, &target.exclusions)
                || self.is_scan_excluded(&path)
                || self.is_corpus_database(&root)
            {
                return;
            }
            self.scanned_files += 1;
            let name = root
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.match_path_rules(&path, &name, target.requires_root);
            self.match_hash_rule(&root, metadata.len() as i64, target.requires_root, None);
            self.match_macho_rules(&root, target.requires_root);
            self.match_launch_agent_rule(&root, target.requires_root);
            self.match_extension_rules(&root, target.requires_root);
            self.add_yara_candidate(&root);
            return;
        }

        if !metadata.is_dir() {
            return;
        }

        let base_depth = root.components().count();
        let mut entries = Vec::new();
        collect_entries(&root, base_depth, depth, &mut entries);

        // Hashing is the expensive part of the hash rules. Computing it up front
        // in parallel cannot change the result: the sequential pass below still
        // applies exclusions, the file caps and the finding order.
        let hashes: Vec<Option<String>> = entries
            .par_iter()
            .map(|entry| {
                if entry.is_file
                    && !entry.is_symlink
                    && entry.size > 0
                    && self.corpus.known_sizes.contains(&entry.size)
                {
                    sha256_file(&entry.path)
                } else {
                    None
                }
            })
            .collect();

        for (entry, hash) in entries.into_iter().zip(hashes) {
            if self.scanned_files >= MAX_FILES || self.findings.len() >= MAX_FINDINGS {
                break;
            }
            let path = safety::resolve(&entry.path.to_string_lossy());
            if entry.is_symlink {
                continue;
            }
            if self.is_excluded(&path, &target.exclusions) {
                continue;
            }
            if self.is_scan_excluded(&path) {
                continue;
            }
            if entry.is_file && self.is_corpus_database(&entry.path) {
                continue;
            }

            self.scanned_files += 1;
            let name = entry
                .path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.match_path_rules(&path, &name, target.requires_root);

            if !entry.is_file {
                continue;
            }
            self.match_hash_rule(
                &entry.path,
                entry.size,
                target.requires_root,
                hash.as_deref(),
            );
            self.match_macho_rules(&entry.path, target.requires_root);
            self.match_launch_agent_rule(&entry.path, target.requires_root);
            self.match_extension_rules(&entry.path, target.requires_root);
            self.add_yara_candidate(&entry.path);
        }
    }

    fn add_yara_candidate(&mut self, url: &Path) {
        if !self.yara_enabled || self.yara_candidates.len() >= MAX_FILES {
            return;
        }
        let path = safety::resolve(&url.to_string_lossy());
        if self.is_scan_excluded(&path)
            || self.is_corpus_database(url)
            || is_yara_rule_file(url)
        {
            return;
        }
        if self.yara_seen.insert(path.clone()) {
            self.yara_candidates.push(PathBuf::from(path));
        }
    }

    fn is_corpus_database(&self, url: &Path) -> bool {
        let extension = url
            .extension()
            .map(|value| value.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !["sqlite", "sqlite3", "db"].contains(&extension.as_str()) {
            return false;
        }
        let Ok(mut file) = fs::File::open(url) else {
            return false;
        };
        let mut head = vec![0u8; 64 * 1024];
        let Ok(read) = file.read(&mut head) else {
            return false;
        };
        head.truncate(read);
        if head.len() < 16 || !head.starts_with(b"SQLite format 3\0") {
            return false;
        }
        let sample = String::from_utf8_lossy(&head);
        if sample.contains("MalwareRule") || sample.contains("CREATE TABLE Malware") {
            return true;
        }
        let Ok(connection) = rusqlite::Connection::open_with_flags(
            url,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        ) else {
            return false;
        };
        let Ok(mut statement) = connection.prepare(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND (name = 'Malware' OR name LIKE 'MalwareRule%')",
        ) else {
            return false;
        };
        let count: i64 = statement
            .query_row([], |row| row.get(0))
            .unwrap_or(0);
        count >= 2
    }

    fn is_scan_excluded(&self, path: &str) -> bool {
        if path.contains("/maclean_MacLeanCore.bundle/")
            || path.ends_with("/maclean_MacLeanCore.bundle")
        {
            return true;
        }
        self.excluded_scan_paths
            .iter()
            .any(|excluded| path == excluded || path.starts_with(&format!("{}/", excluded)))
    }

    fn is_excluded(&self, path: &str, patterns: &[String]) -> bool {
        patterns
            .iter()
            .any(|pattern| path == pattern || path.starts_with(&format!("{}/", pattern)))
    }

    fn match_path_rules(&mut self, path: &str, name: &str, requires_root: bool) {
        if let Some(rules) = self.corpus.exact_path_rules.get(path) {
            for rule in rules.clone() {
                self.add(
                    path,
                    "malware-path",
                    &rule.rule_id,
                    rule.malware_id,
                    requires_root,
                    "",
                );
            }
        }

        let parent = Path::new(path)
            .parent()
            .map(|value| safety::resolve(&value.to_string_lossy()))
            .unwrap_or_default();
        if let Some(rules) = self.corpus.parent_path_rules.get(&parent) {
            for rule in rules.clone() {
                let pattern = rule.name_regex.clone();
                if self.regex_matches(pattern.as_deref(), name, false, true) {
                    self.add(
                        path,
                        "malware-path",
                        &rule.rule_id,
                        rule.malware_id,
                        requires_root,
                        "",
                    );
                }
            }
        }
    }

    fn match_hash_rule(
        &mut self,
        url: &Path,
        size: i64,
        requires_root: bool,
        precomputed: Option<&str>,
    ) {
        if size <= 0 || !self.corpus.known_sizes.contains(&size) {
            return;
        }
        let Some(hash) = precomputed
            .map(str::to_string)
            .or_else(|| sha256_file(url))
        else {
            return;
        };
        let Some(rules) = self
            .corpus
            .hash_rules_by_size_and_hash
            .get(&size)
            .and_then(|by_hash| by_hash.get(&hash))
        else {
            return;
        };
        for rule in rules.clone() {
            self.add(
                &url.to_string_lossy(),
                "malware-hash",
                &rule.rule_id,
                rule.malware_id,
                requires_root,
                &format!("size {}", size),
            );
        }
    }

    fn match_macho_rules(&mut self, url: &Path, requires_root: bool) {
        if self.corpus.team_id_rules.is_empty() && self.corpus.section_rules.is_empty() {
            return;
        }
        let Some(info) = macho::analyze(
            url,
            Some(&self.corpus.section_keys),
            !self.corpus.team_id_rules.is_empty(),
        ) else {
            return;
        };

        if let Some(team_id) = &info.team_id {
            let normalized = team_id.to_uppercase();
            if let Some(rules) = self.corpus.team_id_rules.get(&normalized) {
                for rule in rules.clone() {
                    self.add(
                        &url.to_string_lossy(),
                        "malware-team-id",
                        &rule.rule_id,
                        rule.malware_id,
                        requires_root,
                        &format!("team {}", team_id),
                    );
                }
            }
        }

        for section in info.sections {
            let key = macho::section_key_with_hash(
                &section.segment,
                &section.section,
                section.size,
                &section.hash,
            );
            if let Some(rules) = self.corpus.section_rules.get(&key) {
                for rule in rules.clone() {
                    self.add(
                        &url.to_string_lossy(),
                        "malware-section",
                        &rule.rule_id,
                        rule.malware_id,
                        requires_root,
                        &format!(
                            "{},{} size {}",
                            section.segment, section.section, section.size
                        ),
                    );
                }
            }
        }
    }

    fn match_launch_agent_rule(&mut self, url: &Path, requires_root: bool) {
        if url.extension().and_then(|value| value.to_str()) != Some("plist") || !is_launch_item(url)
        {
            return;
        }
        let plist = plist_reader::dictionary(url).unwrap_or_default();
        let label = plist_reader::string("Label", &plist).unwrap_or_else(|| {
            url.file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
        let base_name = url
            .file_stem()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let needs_contents = self
            .corpus
            .launch_agent_rules
            .iter()
            .any(|rule| rule.contents.is_some());
        let contents = if needs_contents {
            read_text(url, 1 << 20)
        } else {
            None
        };

        for rule in self.corpus.launch_agent_rules.clone() {
            if !self.regex_matches(Some(&rule.regex), &base_name, false, true) {
                continue;
            }
            if let Some(pattern) = &rule.contents {
                if !pattern.is_empty() {
                    let Some(contents) = &contents else {
                        continue;
                    };
                    if !self.regex_matches(Some(pattern), contents, true, false) {
                        continue;
                    }
                }
            }
            self.add(
                &url.to_string_lossy(),
                "malware-launch-item",
                &rule.rule_id,
                rule.malware_id,
                requires_root,
                &label,
            );
        }
    }

    fn match_extension_rules(&mut self, url: &Path, requires_root: bool) {
        let text = url.to_string_lossy();
        if text.contains("/Safari/Extensions/") {
            let name = url
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let base = url
                .file_stem()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            for rule in self.corpus.safari_extension_rules.clone() {
                if self.regex_matches(Some(&rule.regex), &name, false, true)
                    || self.regex_matches(Some(&rule.regex), &base, false, true)
                {
                    self.add(
                        &text,
                        "malware-safari-extension",
                        &rule.rule_id,
                        rule.malware_id,
                        requires_root,
                        "",
                    );
                }
            }
        }

        let is_manifest = url
            .file_name()
            .map(|value| value.to_string_lossy() == "manifest.json")
            .unwrap_or(false);
        if !is_manifest || !text.contains("/Extensions/") {
            return;
        }
        let components: Vec<String> = url
            .components()
            .map(|value| value.as_os_str().to_string_lossy().into_owned())
            .collect();
        let Some(index) = components.iter().rposition(|value| value == "Extensions") else {
            return;
        };
        if index + 1 >= components.len() {
            return;
        }
        let extension_id = components[index + 1].clone();
        let contents = read_text(url, 1 << 20);

        for rule in self.corpus.chrome_extension_rules.clone() {
            if rule.extension_id != extension_id {
                continue;
            }
            if let Some(pattern) = &rule.contents_regex {
                if !pattern.is_empty() {
                    let Some(contents) = &contents else {
                        continue;
                    };
                    if !self.regex_matches(Some(pattern), contents, true, false) {
                        continue;
                    }
                }
            }
            self.add(
                &text,
                "malware-chrome-extension",
                &rule.rule_id,
                rule.malware_id,
                requires_root,
                &extension_id,
            );
        }
    }

    fn scan_safari_extension_roots(&mut self) {
        let roots = [
            self.home.join("Library/Safari/Extensions"),
            self.home
                .join("Library/Containers/com.apple.Safari/Data/Library/Safari/Extensions"),
        ];
        for root in roots {
            let Ok(entries) = fs::read_dir(&root) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.file_type().is_symlink() {
                    continue;
                }
                self.scanned_files += 1;
                self.match_extension_rules(&path, false);
                self.add_yara_candidate(&path);
            }
        }
    }

    fn scan_chrome_extension_roots(&mut self) {
        let roots = [
            self.home
                .join("Library/Application Support/Google/Chrome"),
            self.home
                .join("Library/Application Support/Microsoft Edge"),
            self.home
                .join("Library/Application Support/BraveSoftware/Brave-Browser"),
            self.home.join("Library/Application Support/Chromium"),
            self.home
                .join("Library/Application Support/Arc/User Data"),
        ];

        for root in roots {
            let mut stack = vec![root];
            while let Some(directory) = stack.pop() {
                let Ok(entries) = fs::read_dir(&directory) else {
                    continue;
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Ok(metadata) = fs::symlink_metadata(&path) else {
                        continue;
                    };
                    if metadata.file_type().is_symlink() {
                        continue;
                    }
                    if metadata.is_dir() {
                        stack.push(path);
                        continue;
                    }
                    if !path
                        .file_name()
                        .map(|value| value.to_string_lossy() == "manifest.json")
                        .unwrap_or(false)
                        || !path.to_string_lossy().contains("/Extensions/")
                    {
                        continue;
                    }
                    self.scanned_files += 1;
                    self.match_extension_rules(&path, false);
                    self.add_yara_candidate(&path);
                }
            }
        }
    }

    fn scan_homepage_rules(&mut self) {
        if self.corpus.homepage_rules.is_empty() {
            return;
        }
        let candidates = [
            self.home.join("Library/Preferences/com.apple.Safari.plist"),
            self.home.join(
                "Library/Containers/com.apple.Safari/Data/Library/Preferences/com.apple.Safari.plist",
            ),
        ];
        for candidate in candidates {
            let Some(plist) = plist_reader::dictionary(&candidate) else {
                continue;
            };
            let homepage = plist_reader::string("HomePage", &plist)
                .or_else(|| plist_reader::string("HomePageURL", &plist))
                .unwrap_or_default();
            if homepage.is_empty() {
                return;
            }
            for rule in self.corpus.homepage_rules.clone() {
                if self.regex_matches(Some(&rule.regex), &homepage, false, false) {
                    self.add(
                        &candidate.to_string_lossy(),
                        "malware-homepage",
                        &rule.rule_id,
                        rule.malware_id,
                        false,
                        &homepage,
                    );
                }
            }
            return;
        }
    }

    fn scan_profile_rules(&mut self) {
        if self.corpus.profile_rules.is_empty() {
            return;
        }
        let result = process_runner::run(
            "/usr/bin/profiles",
            &[
                "show".to_string(),
                "-type".to_string(),
                "configuration".to_string(),
            ],
            Duration::from_secs(20),
        );
        if result.status != 0 || result.stdout.is_empty() {
            return;
        }
        for rule in self.corpus.profile_rules.clone() {
            if self.regex_matches(Some(&rule.regex), &result.stdout, false, false) {
                self.add(
                    "/",
                    "malware-profile",
                    &rule.rule_id,
                    rule.malware_id,
                    false,
                    "",
                );
            }
        }
    }

    fn regex_matches(
        &mut self,
        pattern: Option<&str>,
        text: &str,
        dot_matches_line_separators: bool,
        anchored: bool,
    ) -> bool {
        let Some(pattern) = pattern else {
            return false;
        };
        if pattern.is_empty() {
            return false;
        }
        let final_pattern = if anchored {
            format!("^{}$", pattern)
        } else if dot_matches_line_separators {
            format!("(?s){}", pattern)
        } else {
            pattern.to_string()
        };
        let key = final_pattern.clone();
        let expression = self
            .regex_cache
            .entry(key)
            .or_insert_with(|| Regex::new(&final_pattern).ok());
        expression.as_ref().map(|re| re.is_match(text)).unwrap_or(false)
    }

    fn add(
        &mut self,
        path: &str,
        kind: &str,
        rule_id: &str,
        malware_id: i64,
        requires_root: bool,
        detail: &str,
    ) {
        if self.findings.len() >= MAX_FINDINGS {
            return;
        }
        let key = format!("{}|{}|{}|{}", kind, path, malware_id, rule_id);
        if !self.seen.insert(key) {
            return;
        }

        let malware = self.corpus.malware.get(&malware_id);
        let title = malware
            .map(|info| format!("{} ({})", info.name, info.kind))
            .unwrap_or_else(|| format!("Unknown malware (rule {})", rule_id));
        let mut text = format!("rule {}", rule_id);
        if let Some(link) = malware.and_then(|info| info.info_link.as_ref()) {
            if !link.is_empty() {
                text.push_str(&format!(" · {}", link));
            }
        }
        if !detail.is_empty() {
            text.push_str(&format!(" · {}", detail));
        }

        self.findings.push(ProtectionFinding::new(
            path.to_string(),
            kind,
            title,
            text,
            Severity::High,
            requires_root,
        ));
    }
}

fn deeper(lhs: Option<i64>, rhs: Option<i64>) -> Option<i64> {
    match (lhs, rhs) {
        (None, _) => None,
        (_, None) => None,
        (Some(left), Some(right)) => Some(left.max(right)),
    }
}

struct Entry {
    path: PathBuf,
    is_file: bool,
    is_symlink: bool,
    size: i64,
}

fn collect_entries(root: &Path, base_depth: usize, max_depth: i64, out: &mut Vec<Entry>) {
    let depth = root.components().count() - base_depth + 1;
    if max_depth >= 0 && depth as i64 > max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        let is_symlink = metadata.file_type().is_symlink();
        let is_dir = metadata.is_dir();
        let is_file = metadata.is_file();
        out.push(Entry {
            path: path.clone(),
            is_file,
            is_symlink,
            size: metadata.len() as i64,
        });
        if is_dir && !is_symlink {
            collect_entries(&path, base_depth, max_depth, out);
        }
    }
}

fn is_launch_item(url: &Path) -> bool {
    url.components().any(|component| {
        let value = component.as_os_str().to_string_lossy();
        value == "LaunchAgents" || value == "LaunchDaemons"
    })
}

fn read_text(url: &Path, max_bytes: usize) -> Option<String> {
    let mut file = fs::File::open(url).ok()?;
    let mut buffer = vec![0u8; max_bytes];
    let read = file.read(&mut buffer).ok()?;
    buffer.truncate(read);
    Some(String::from_utf8_lossy(&buffer).into_owned())
}

fn is_yara_rule_file(url: &Path) -> bool {
    static RULE_PATTERN: OnceLock<Regex> = OnceLock::new();
    let extension = url
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if extension != "yar" && extension != "yara" {
        return false;
    }
    let Ok(mut file) = fs::File::open(url) else {
        return false;
    };
    let mut buffer = vec![0u8; 256 * 1024];
    let Ok(read) = file.read(&mut buffer) else {
        return false;
    };
    buffer.truncate(read);
    if buffer.is_empty() || buffer.contains(&0) {
        return false;
    }
    let text = String::from_utf8_lossy(&buffer);
    let expression = RULE_PATTERN.get_or_init(|| {
        Regex::new(r"(?m)^\s*(?:private\s+|global\s+)*rule\s+\w+").unwrap()
    });
    expression.is_match(&text) && text.contains("condition:")
}

fn application_bundle_path() -> Option<String> {
    let executable = std::env::current_exe().ok()?;
    let text = executable.to_string_lossy().into_owned();
    let index = text.find(".app/")?;
    Some(text[..index + 4].to_string())
}

fn sha256_file(path: &Path) -> Option<String> {
    crate::duplicates::sha256_file(path)
}
