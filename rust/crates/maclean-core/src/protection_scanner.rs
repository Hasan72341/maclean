use crate::clamav::{self, ClamAVSummary};
use crate::corpus_scanner::CorpusScanner;
use crate::mail_scanner;
use crate::panther_corpus::{CorpusInfo, PantherCorpus};
use crate::plist_reader;
use crate::process_runner;
use crate::protection_config::{ScanConfiguration, ScanMode, ScanOption};
use crate::safety;
use crate::yara::{self, YaraSummary};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
}

impl Severity {
    pub fn rank(self) -> i32 {
        match self {
            Severity::Info => 0,
            Severity::Low => 1,
            Severity::Medium => 2,
            Severity::High => 3,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "INFO",
            Severity::Low => "LOW",
            Severity::Medium => "MEDIUM",
            Severity::High => "HIGH",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionFinding {
    pub path: String,
    pub kind: String,
    pub title: String,
    pub detail: String,
    pub severity: Severity,
    pub requires_root: bool,
}

impl ProtectionFinding {
    pub fn new(
        path: String,
        kind: &str,
        title: String,
        detail: String,
        severity: Severity,
        requires_root: bool,
    ) -> ProtectionFinding {
        ProtectionFinding {
            path,
            kind: kind.to_string(),
            title,
            detail,
            severity,
            requires_root,
        }
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionReport {
    pub configuration: ScanConfiguration,
    pub findings: Vec<ProtectionFinding>,
    #[serde(rename = "scannedFiles")]
    pub scanned_files: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yara: Option<YaraSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clamav: Option<ClamAVSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corpus: Option<CorpusInfo>,
    #[serde(rename = "corpusYara", skip_serializing_if = "Option::is_none")]
    pub corpus_yara: Option<YaraSummary>,
}

pub struct ProtectionScanner {
    configuration: ScanConfiguration,
    home: PathBuf,
    findings: Vec<ProtectionFinding>,
    scanned_files: usize,
}

impl ProtectionScanner {
    pub fn new(configuration: ScanConfiguration, home: PathBuf) -> ProtectionScanner {
        ProtectionScanner {
            configuration,
            home,
            findings: Vec::new(),
            scanned_files: 0,
        }
    }

    pub fn configuration(&self) -> &ScanConfiguration {
        &self.configuration
    }

    #[allow(clippy::too_many_arguments)]
    pub fn scan(
        &mut self,
        extra_paths: &[PathBuf],
        yara_rules: Option<&Path>,
        use_clamav: bool,
        clamav_database: Option<&Path>,
        corpus: Option<&PantherCorpus>,
        corpus_yara: Option<bool>,
    ) -> ProtectionReport {
        self.findings.clear();
        self.scanned_files = 0;

        let mut paths: Vec<PathBuf> = extra_paths.to_vec();
        paths.extend(
            self.configuration
                .disk_scan_urls
                .iter()
                .map(|path| PathBuf::from(crate::rules::expand_tilde(path))),
        );
        let mut seen = HashSet::new();
        paths.retain(|path| seen.insert(safety::resolve(&path.to_string_lossy())));

        if self
            .configuration
            .scan_option
            .contains(ScanOption::LAUNCH_ITEMS)
        {
            self.scan_launch_items();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::PREDEFINED_PATHS)
        {
            self.scan_predefined_paths();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::DISK_URLS)
            && !paths.is_empty()
        {
            self.scan_disk_urls(&paths);
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::SAFARI_EXTENSIONS)
        {
            self.scan_safari_extensions();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::SECURITY_ISSUES)
        {
            self.scan_security_issues();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::CRON_JOBS)
        {
            self.scan_cron_jobs();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::CONFIGURATION_PROFILES)
        {
            self.scan_configuration_profiles();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::RUNNING_PROCESSES)
        {
            self.scan_running_processes();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::SAFARI_HOMEPAGE)
        {
            self.scan_safari_homepage();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::PRIVILEGED_URLS)
        {
            self.scan_privileged_access();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::EXTERNAL_DRIVES)
        {
            self.scan_external_drives();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::MAIL_ATTACHMENTS)
        {
            self.scan_mail_attachments();
        }
        if self
            .configuration
            .scan_option
            .contains(ScanOption::CHROME_EXTENSIONS)
        {
            self.scan_chrome_extensions();
        }

        let cap: i64 = if self.configuration.scan_mode == ScanMode::Paranoid {
            300 * 1024 * 1024
        } else {
            50 * 1024 * 1024
        };

        let mut yara_summary = None;
        if let Some(rules) = yara_rules {
            let result = yara::run(rules, &paths, cap);
            self.findings.extend(result.findings);
            self.scanned_files += result.scanned_files;
            yara_summary = Some(result.summary);
        }

        let mut clamav_summary = None;
        if use_clamav {
            let result = clamav::run(&paths, clamav_database, cap);
            self.findings.extend(result.findings);
            clamav_summary = Some(result.summary);
        }

        let mut corpus_info = None;
        let mut corpus_yara_summary = None;
        if let Some(corpus) = corpus {
            let result = CorpusScanner::new(
                corpus,
                &self.configuration,
                &self.home,
                corpus_yara,
                None,
            )
            .scan(&paths);
            self.findings.extend(result.findings);
            self.scanned_files += result.scanned_files;
            corpus_info = Some(result.info);
            corpus_yara_summary = result.yara;
        }

        self.findings.sort_by(|lhs, rhs| {
            if lhs.severity != rhs.severity {
                return rhs.severity.rank().cmp(&lhs.severity.rank());
            }
            lhs.path
                .to_lowercase()
                .cmp(&rhs.path.to_lowercase())
                .then_with(|| lhs.path.cmp(&rhs.path))
        });

        ProtectionReport {
            configuration: self.configuration.clone(),
            findings: self.findings.clone(),
            scanned_files: self.scanned_files,
            yara: yara_summary,
            clamav: clamav_summary,
            corpus: corpus_info,
            corpus_yara: corpus_yara_summary,
        }
    }

    fn add(
        &mut self,
        path: String,
        kind: &str,
        title: &str,
        detail: String,
        severity: Severity,
        requires_root: bool,
    ) {
        self.findings.push(ProtectionFinding::new(
            path,
            kind,
            title.to_string(),
            detail,
            severity,
            requires_root,
        ));
    }

    fn is_world_writable(path: &Path) -> bool {
        fs::symlink_metadata(path)
            .map(|metadata| metadata.permissions().mode() & 0o002 != 0)
            .unwrap_or(false)
    }

    fn is_executable(path: &Path) -> bool {
        fs::metadata(path)
            .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }

    fn is_suspicious_location(path: &str) -> bool {
        let lower = path.to_lowercase();
        ["/tmp/", "/var/tmp/", "/private/tmp/", "/private/var/tmp/", "/users/shared/"]
            .iter()
            .any(|prefix| lower.starts_with(prefix) || lower.contains(prefix))
    }

    fn scan_launch_items(&mut self) {
        let directories = [
            (self.home.join("Library/LaunchAgents"), false),
            (PathBuf::from("/Library/LaunchAgents"), true),
            (PathBuf::from("/Library/LaunchDaemons"), true),
        ];

        for (directory, requires_root) in directories {
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("plist") {
                    continue;
                }
                self.scanned_files += 1;
                let plist = plist_reader::dictionary(&path).unwrap_or_default();
                let label = plist_reader::string("Label", &plist).unwrap_or_else(|| {
                    path.file_stem()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
                let program = plist_reader::string("Program", &plist)
                    .or_else(|| plist_reader::strings("ProgramArguments", &plist).into_iter().next())
                    .unwrap_or_default();
                let path_text = path.to_string_lossy().into_owned();

                if Self::is_world_writable(&path) {
                    self.add(
                        path_text.clone(),
                        "launch-item",
                        "World-writable launch item",
                        label.clone(),
                        Severity::Medium,
                        requires_root,
                    );
                }

                if !program.starts_with('/') {
                    continue;
                }

                if !Path::new(&program).exists() {
                    self.add(
                        path_text,
                        "launch-item",
                        "Launch item points to a missing program",
                        format!("{}: {}", label, program),
                        Severity::Medium,
                        requires_root,
                    );
                    continue;
                }

                if Self::is_suspicious_location(&program) {
                    self.add(
                        path_text.clone(),
                        "launch-item",
                        "Launch item runs from a temporary or shared location",
                        format!("{}: {}", label, program),
                        Severity::High,
                        requires_root,
                    );
                }

                if Self::is_world_writable(Path::new(&program)) {
                    self.add(
                        path_text.clone(),
                        "launch-item",
                        "Launch item program is world-writable",
                        format!("{}: {}", label, program),
                        Severity::Medium,
                        requires_root,
                    );
                }

                if self.configuration.extended_rules_usage_enabled {
                    let signature = process_runner::run(
                        "/usr/bin/codesign",
                        &[
                            "--verify".to_string(),
                            "--strict".to_string(),
                            program.clone(),
                        ],
                        Duration::from_secs_f64(
                            self.configuration.external_utility_execution_timeout,
                        ),
                    );
                    if signature.status != 0 {
                        self.add(
                            path_text,
                            "launch-item",
                            "Launch item program has an invalid signature",
                            format!("{}: {}", label, program),
                            Severity::Medium,
                            requires_root,
                        );
                    }
                }
            }
        }
    }

    fn scan_predefined_paths(&mut self) {
        let mut count = 0usize;
        for directory in ["/tmp", "/var/tmp", "/Users/Shared"] {
            let Ok(entries) = fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.flatten() {
                if count >= 100 {
                    return;
                }
                self.scanned_files += 1;
                let path = entry.path();
                let Ok(metadata) = fs::symlink_metadata(&path) else {
                    continue;
                };
                if !metadata.is_file() || metadata.file_type().is_symlink() {
                    continue;
                }
                if !Self::is_executable(&path) {
                    continue;
                }
                self.add(
                    safety::resolve(&path.to_string_lossy()),
                    "predefined-path",
                    "Executable in a shared or temporary location",
                    directory.to_string(),
                    Severity::Low,
                    false,
                );
                count += 1;
            }
        }
    }

    fn scan_disk_urls(&mut self, paths: &[PathBuf]) {
        let max_depth = self.configuration.max_enumeration_depth;
        // Each root is walked independently; the 100-finding cap is applied in
        // root order afterwards, so the findings match a serial walk.
        let walked: Vec<(usize, Vec<String>)> = paths
            .par_iter()
            .map(|root| {
                if !root.exists() {
                    return (0, Vec::new());
                }
                walk_files(root, max_depth)
            })
            .collect();

        let mut count = 0usize;
        for (root, (scanned, collected)) in paths.iter().zip(walked) {
            self.scanned_files += scanned;
            for path in collected {
                if count >= 100 {
                    break;
                }
                if Self::is_executable(Path::new(&path)) {
                    self.add(
                        safety::resolve(&path),
                        "executable",
                        "Executable in a scanned directory",
                        root.to_string_lossy().into_owned(),
                        Severity::Low,
                        false,
                    );
                    count += 1;
                }
            }
        }
    }

    fn scan_safari_extensions(&mut self) {
        let directories = [
            self.home.join("Library/Safari/Extensions"),
            self.home
                .join("Library/Containers/com.apple.Safari/Data/Library/Safari/Extensions"),
        ];
        for directory in directories {
            let Ok(entries) = fs::read_dir(&directory) else {
                continue;
            };
            for entry in entries.flatten() {
                self.scanned_files += 1;
                self.add(
                    entry.path().to_string_lossy().into_owned(),
                    "safari-extension",
                    "Safari extension installed",
                    entry.file_name().to_string_lossy().into_owned(),
                    Severity::Low,
                    false,
                );
            }
        }
    }

    fn scan_security_issues(&mut self) {
        let sip = process_runner::run(
            "/usr/bin/csrutil",
            &["status".to_string()],
            Duration::from_secs(10),
        );
        if sip.status == 0 && sip.stdout.to_lowercase().contains("disabled") {
            self.add(
                "/".to_string(),
                "security",
                "System Integrity Protection is disabled",
                sip.stdout.trim().to_string(),
                Severity::High,
                false,
            );
        }

        let file_vault = process_runner::run(
            "/usr/bin/fdesetup",
            &["status".to_string()],
            Duration::from_secs(10),
        );
        if file_vault.status == 0 && file_vault.stdout.contains("Off") {
            self.add(
                "/".to_string(),
                "security",
                "FileVault is off",
                file_vault.stdout.trim().to_string(),
                Severity::Medium,
                false,
            );
        }

        let firewall = process_runner::run(
            "/usr/libexec/ApplicationFirewall/socketfilterfw",
            &["--getglobalstate".to_string()],
            Duration::from_secs(10),
        );
        if firewall.status == 0 && firewall.stdout.to_lowercase().contains("disabled") {
            self.add(
                "/".to_string(),
                "security",
                "Application firewall is disabled",
                firewall.stdout.trim().to_string(),
                Severity::Medium,
                false,
            );
        }

        let gatekeeper = process_runner::run(
            "/usr/sbin/spctl",
            &["--status".to_string()],
            Duration::from_secs(10),
        );
        if gatekeeper.status == 0 && gatekeeper.stdout.to_lowercase().contains("disabled") {
            self.add(
                "/".to_string(),
                "security",
                "Gatekeeper assessments are disabled",
                gatekeeper.stdout.trim().to_string(),
                Severity::Medium,
                false,
            );
        }

        let guest = process_runner::run(
            "/usr/bin/defaults",
            &[
                "read".to_string(),
                "/Library/Preferences/com.apple.loginwindow".to_string(),
                "GuestEnabled".to_string(),
            ],
            Duration::from_secs(10),
        );
        if guest.status == 0 && guest.stdout.trim() == "1" {
            self.add(
                "/Library/Preferences/com.apple.loginwindow".to_string(),
                "security",
                "Guest account is enabled",
                "GuestEnabled = 1".to_string(),
                Severity::Medium,
                false,
            );
        }

        let auto_login = process_runner::run(
            "/usr/bin/defaults",
            &[
                "read".to_string(),
                "/Library/Preferences/com.apple.loginwindow".to_string(),
                "autoLoginUser".to_string(),
            ],
            Duration::from_secs(10),
        );
        let auto_login_user = auto_login.stdout.trim();
        if auto_login.status == 0 && !auto_login_user.is_empty() {
            self.add(
                "/Library/Preferences/com.apple.loginwindow".to_string(),
                "security",
                "Automatic login is enabled",
                format!("autoLoginUser = {}", auto_login_user),
                Severity::Medium,
                false,
            );
        }
    }

    fn scan_cron_jobs(&mut self) {
        let mut sources: Vec<(String, String, bool)> = Vec::new();
        for path in ["/etc/crontab", "/var/at/tabs", "/usr/lib/cron/tabs"] {
            if let Ok(content) = fs::read_to_string(path) {
                sources.push((path.to_string(), content, true));
            }
        }
        if let Ok(entries) = fs::read_dir("/etc/cron.d") {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Ok(content) = fs::read_to_string(&path) {
                    sources.push((path.to_string_lossy().into_owned(), content, true));
                }
            }
        }
        let user_cron = process_runner::run(
            "/usr/bin/crontab",
            &["-l".to_string()],
            Duration::from_secs(10),
        );
        if user_cron.status == 0 && !user_cron.stdout.is_empty() {
            sources.push(("user crontab".to_string(), user_cron.stdout.clone(), false));
        }

        let suspicious = [
            "/tmp/", "/var/tmp/", "/private/tmp/", "/users/shared/", "curl ", "wget ",
            "base64 ", "python -c", "perl -e", "osascript", "nc -e", "bash -i", "sh -i",
        ];

        for (path, content, requires_root) in sources {
            for raw_line in content.split('\n') {
                let line = raw_line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let lower = line.to_lowercase();
                if !suspicious.iter().any(|needle| lower.contains(needle)) {
                    continue;
                }
                let severity = if lower.contains("| sh")
                    || lower.contains("| bash")
                    || lower.contains("base64")
                {
                    Severity::High
                } else {
                    Severity::Medium
                };
                self.add(
                    path.clone(),
                    "cron",
                    "Suspicious cron job",
                    line[..line.len().min(300)].to_string(),
                    severity,
                    requires_root,
                );
            }
        }
    }

    fn scan_configuration_profiles(&mut self) {
        let result = process_runner::run(
            "/usr/bin/profiles",
            &[
                "show".to_string(),
                "-type".to_string(),
                "configuration".to_string(),
            ],
            Duration::from_secs(20),
        );

        if result.status == 0 {
            for raw_line in result.stdout.split('\n') {
                let line = raw_line.trim();
                let Some(name) = line.strip_prefix("attribute: name:") else {
                    continue;
                };
                let name = name.trim();
                if !name.is_empty() {
                    self.add(
                        "/".to_string(),
                        "configuration-profile",
                        "Configuration profile installed",
                        name.to_string(),
                        Severity::Info,
                        false,
                    );
                }
            }
        } else if fs::read_dir("/Library/Managed Preferences")
            .map(|mut entries| entries.next().is_some())
            .unwrap_or(false)
        {
            self.add(
                "/Library/Managed Preferences".to_string(),
                "configuration-profile",
                "Managed preferences are present",
                "Run `profiles show -type configuration` as root for details.".to_string(),
                Severity::Info,
                true,
            );
        }
    }

    fn scan_running_processes(&mut self) {
        let result = process_runner::run(
            "/bin/ps",
            &["-axo".to_string(), "pid=,comm=,args=".to_string()],
            Duration::from_secs(15),
        );
        if result.status != 0 {
            return;
        }

        let mut count = 0usize;
        for raw_line in result.stdout.split('\n') {
            if count >= 50 {
                break;
            }
            let line = raw_line.trim();
            let mut fields = line.splitn(3, ' ');
            let _pid = fields.next();
            let Some(command) = fields.next() else {
                continue;
            };
            let arguments = fields.next().unwrap_or("").trim();
            let lower = format!("{} {}", command, arguments).to_lowercase();
            let suspicious = Self::is_suspicious_location(command)
                || Self::is_suspicious_location(arguments)
                || (lower.contains("curl ") && lower.contains("| sh"))
                || lower.contains("base64 -d")
                || lower.contains("python -c");
            if !suspicious {
                continue;
            }
            self.add(
                command.to_string(),
                "process",
                "Process running from a suspicious location or command line",
                line[..line.len().min(300)].to_string(),
                Severity::Medium,
                false,
            );
            count += 1;
        }
    }

    fn scan_safari_homepage(&mut self) {
        let candidates = [
            self.home.join("Library/Preferences/com.apple.Safari.plist"),
            self.home
                .join("Library/Containers/com.apple.Safari/Data/Library/Preferences/com.apple.Safari.plist"),
        ];
        for candidate in candidates {
            let Some(plist) = plist_reader::dictionary(&candidate) else {
                continue;
            };
            let homepage = plist_reader::string("HomePage", &plist)
                .or_else(|| plist_reader::string("HomePageURL", &plist))
                .unwrap_or_default();
            if !homepage.is_empty() && homepage != "about:blank" {
                self.add(
                    candidate.to_string_lossy().into_owned(),
                    "safari-homepage",
                    "Custom Safari homepage",
                    homepage,
                    Severity::Low,
                    false,
                );
            }
            return;
        }
    }

    fn scan_privileged_access(&mut self) {
        let mut files = vec![PathBuf::from("/etc/sudoers")];
        if let Ok(entries) = fs::read_dir("/etc/sudoers.d") {
            files.extend(entries.flatten().map(|entry| entry.path()));
        }
        for file in files {
            let Ok(content) = fs::read_to_string(&file) else {
                continue;
            };
            for raw_line in content.split('\n') {
                let line = raw_line.trim();
                if line.is_empty() || line.starts_with('#') || !line.contains("NOPASSWD") {
                    continue;
                }
                self.add(
                    file.to_string_lossy().into_owned(),
                    "privileged-access",
                    "Passwordless sudo rule",
                    line[..line.len().min(300)].to_string(),
                    Severity::High,
                    true,
                );
            }
        }
    }

    fn scan_external_drives(&mut self) {
        for (path, name, total) in mounted_volumes() {
            if self.configuration.max_external_drive_size >= 0
                && total > self.configuration.max_external_drive_size
            {
                continue;
            }
            self.add(
                path,
                "external-volume",
                &format!("External volume mounted: {}", name),
                format!("{} bytes", total),
                Severity::Info,
                false,
            );
        }
    }

    fn scan_mail_attachments(&mut self) {
        let dangerous: HashSet<&str> = [
            "app", "pkg", "dmg", "zip", "rar", "7z", "exe", "command", "sh", "js", "scpt",
            "workflow", "webloc", "iso", "sparseimage",
        ]
        .into_iter()
        .collect();
        for artifact in mail_scanner::scan(&self.home) {
            let extension = Path::new(&artifact.path)
                .extension()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if dangerous.contains(extension.as_str()) {
                self.add(
                    artifact.path,
                    "mail-attachment",
                    "Mail attachment with executable content",
                    format!("{} bytes", artifact.bytes),
                    Severity::Medium,
                    false,
                );
            }
        }
    }

    fn scan_chrome_extensions(&mut self) {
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

        let mut count = 0usize;
        for root in roots {
            let Ok(profiles) = fs::read_dir(&root) else {
                continue;
            };
            for profile in profiles.flatten() {
                let extensions_root = profile.path().join("Extensions");
                let Ok(extensions) = fs::read_dir(&extensions_root) else {
                    continue;
                };
                for extension in extensions.flatten() {
                    let Ok(versions) = fs::read_dir(extension.path()) else {
                        continue;
                    };
                    for version in versions.flatten() {
                        if count >= 200 {
                            return;
                        }
                        let manifest = version.path().join("manifest.json");
                        let Ok(data) = fs::read(&manifest) else {
                            continue;
                        };
                        let Ok(object) = serde_json::from_slice::<serde_json::Value>(&data) else {
                            continue;
                        };
                        let Some(object) = object.as_object() else {
                            continue;
                        };
                        self.scanned_files += 1;
                        let name = extension_display_name(
                            object,
                            &version.path(),
                            &extension.file_name().to_string_lossy(),
                        );

                        let mut permissions: Vec<String> = Vec::new();
                        for key in ["permissions", "host_permissions"] {
                            if let Some(values) = object.get(key).and_then(|value| value.as_array()) {
                                permissions.extend(
                                    values
                                        .iter()
                                        .filter_map(|value| value.as_str().map(str::to_string)),
                                );
                            }
                        }
                        let risky = permissions.iter().any(|permission| {
                            [
                                "nativeMessaging",
                                "debugger",
                                "management",
                                "proxy",
                                "<all_urls>",
                                "*://*/*",
                            ]
                            .contains(&permission.as_str())
                        });
                        self.add(
                            manifest.to_string_lossy().into_owned(),
                            "chrome-extension",
                            &format!("Browser extension: {}", name),
                            permissions.join(", "),
                            if risky { Severity::Medium } else { Severity::Info },
                            false,
                        );
                        count += 1;
                    }
                }
            }
        }
    }

}

fn walk_files(root: &Path, max_depth: i64) -> (usize, Vec<String>) {
    let base_depth = root.components().count();
    let mut count = 0usize;
    let mut collected = Vec::new();
    walk_directory(root, base_depth, max_depth, &mut collected, &mut count);
    (count, collected)
}

fn walk_directory(
    directory: &Path,
    base_depth: usize,
    max_depth: i64,
    collected: &mut Vec<String>,
    count: &mut usize,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        // Foundation standardises each enumerated URL but not the root URL, so
        // depth is counted from the resolved entry path against the root as
        // given. A root such as /tmp therefore gains a level per entry.
        let resolved = safety::resolve(&path.to_string_lossy());
        let depth = Path::new(&resolved).components().count() as i64 - base_depth as i64;
        if max_depth >= 0 && depth > max_depth {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            walk_directory(&path, base_depth, max_depth, collected, count);
        } else if metadata.is_file() {
            *count += 1;
            collected.push(resolved);
        }
    }
}

fn mounted_volumes() -> Vec<(String, String, i64)> {
    let mut buffer: *mut libc::statfs = std::ptr::null_mut();
    let count = unsafe { libc::getmntinfo(&mut buffer, libc::MNT_NOWAIT) };
    if count <= 0 || buffer.is_null() {
        return Vec::new();
    }
    let mut volumes = Vec::new();
    for index in 0..count as usize {
        let entry = unsafe { &*buffer.add(index) };
        let path = unsafe { std::ffi::CStr::from_ptr(entry.f_mntonname.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        if !path.starts_with("/Volumes/") {
            continue;
        }
        let name = Path::new(&path)
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') || entry.f_flags as i32 & libc::MNT_DONTBROWSE != 0 {
            continue;
        }
        volumes.push((path, name, entry.f_blocks as i64 * entry.f_bsize as i64));
    }
    volumes
}

fn extension_display_name(
    object: &serde_json::Map<String, serde_json::Value>,
    version_directory: &Path,
    fallback: &str,
) -> String {
    let Some(raw) = object.get("name").and_then(|value| value.as_str()) else {
        return fallback.to_string();
    };
    if !(raw.starts_with("__MSG_") && raw.ends_with("__")) {
        return raw.to_string();
    }
    let key = &raw[6..raw.len() - 2];
    for locale in ["en", "en_US", "en_GB"] {
        let messages = version_directory.join(format!("_locales/{}/messages.json", locale));
        let Ok(data) = fs::read(&messages) else {
            continue;
        };
        let Ok(json) = serde_json::from_slice::<serde_json::Value>(&data) else {
            continue;
        };
        if let Some(message) = json
            .get(key)
            .and_then(|entry| entry.get("message"))
            .and_then(|value| value.as_str())
        {
            return message.to_string();
        }
    }
    raw.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_home() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn launch_item_with_missing_program() {
        let home = temp_home();
        let path = home.path().join("Library/LaunchAgents/com.example.missing.plist");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut dictionary = plist::Dictionary::new();
        dictionary.insert(
            "Label".to_string(),
            plist::Value::String("com.example.missing".to_string()),
        );
        dictionary.insert(
            "Program".to_string(),
            plist::Value::String(
                "/Applications/DefinitelyMissing.app/Contents/MacOS/DefinitelyMissing".to_string(),
            ),
        );
        plist::Value::Dictionary(dictionary)
            .to_file_xml(&path)
            .unwrap();

        let configuration = ScanConfiguration {
            scan_option: ScanOption::LAUNCH_ITEMS,
            ..ScanConfiguration::default()
        };
        let report = ProtectionScanner::new(configuration, home.path().to_path_buf()).scan(
            &[], None, false, None, None, None,
        );

        let finding = report
            .findings
            .iter()
            .find(|finding| {
                finding.kind == "launch-item" && finding.path.ends_with("com.example.missing.plist")
            })
            .expect("launch item finding");
        assert_eq!(finding.severity, Severity::Medium);
        assert!(finding.title.contains("missing program"));
    }

    #[test]
    fn safari_extension_finding() {
        let home = temp_home();
        let url = home.path().join("Library/Safari/Extensions/example.safariextz");
        fs::create_dir_all(url.parent().unwrap()).unwrap();
        fs::write(&url, vec![1u8; 32]).unwrap();

        let configuration = ScanConfiguration {
            scan_option: ScanOption::SAFARI_EXTENSIONS,
            ..ScanConfiguration::default()
        };
        let report = ProtectionScanner::new(configuration, home.path().to_path_buf()).scan(
            &[], None, false, None, None, None,
        );
        assert!(report.findings.iter().any(|finding| {
            finding.kind == "safari-extension" && finding.path.ends_with("example.safariextz")
        }));
    }

    #[test]
    fn chrome_extension_finding() {
        let home = temp_home();
        let manifest = home
            .path()
            .join("Library/Application Support/Google/Chrome/Default/Extensions/abc/1.0/manifest.json");
        fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        let mut file = fs::File::create(&manifest).unwrap();
        file.write_all(
            br#"{"name":"Bad Extension","version":"1.0","permissions":["nativeMessaging"]}"#,
        )
        .unwrap();

        let configuration = ScanConfiguration {
            scan_option: ScanOption::CHROME_EXTENSIONS,
            ..ScanConfiguration::default()
        };
        let report = ProtectionScanner::new(configuration, home.path().to_path_buf()).scan(
            &[], None, false, None, None, None,
        );
        let finding = report
            .findings
            .iter()
            .find(|finding| finding.kind == "chrome-extension")
            .expect("chrome extension");
        assert!(finding.title.contains("Bad Extension"));
        assert_eq!(finding.severity, Severity::Medium);
        assert!(finding.detail.contains("nativeMessaging"));
    }

    #[test]
    fn dangerous_mail_attachment_finding() {
        let home = temp_home();
        let attachment = home
            .path()
            .join("Library/Mail/V10/ACCOUNT/MailData/Attachments/evil.command");
        fs::create_dir_all(attachment.parent().unwrap()).unwrap();
        fs::write(&attachment, vec![2u8; 64]).unwrap();

        let configuration = ScanConfiguration {
            scan_option: ScanOption::MAIL_ATTACHMENTS,
            ..ScanConfiguration::default()
        };
        let report = ProtectionScanner::new(configuration, home.path().to_path_buf()).scan(
            &[], None, false, None, None, None,
        );
        assert!(report.findings.iter().any(|finding| {
            finding.kind == "mail-attachment" && finding.path.ends_with("evil.command")
        }));
    }

    #[test]
    fn empty_option_set_produces_no_findings() {
        let home = temp_home();
        let configuration = ScanConfiguration {
            scan_option: ScanOption::empty(),
            ..ScanConfiguration::default()
        };
        let report = ProtectionScanner::new(configuration, home.path().to_path_buf()).scan(
            &[], None, false, None, None, None,
        );
        assert!(report.findings.is_empty());
        assert_eq!(report.scanned_files, 0);
    }
}
