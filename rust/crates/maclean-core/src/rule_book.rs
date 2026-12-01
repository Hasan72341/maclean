use crate::date::Date;
use crate::json;
use crate::models::{JunkCategory, Risk};
use crate::rules::{self, JunkRule, Location, RuleMode, RuleOrigin};
use crate::safety::{resolve, standardized};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleBookError {
    EmptyTitle,
    EmptyPath,
    OutsideHome(String),
    ProtectedLocation(String),
    TooShallow(String),
    DuplicateID(String),
    UnknownRule(String),
    BadFile(String),
}

impl fmt::Display for RuleBookError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RuleBookError::EmptyTitle => write!(formatter, "Give the rule a name."),
            RuleBookError::EmptyPath => write!(formatter, "Choose a folder for the rule."),
            RuleBookError::OutsideHome(path) => write!(
                formatter,
                "{} is outside your home folder. Custom rules can only target folders inside your home folder.",
                path
            ),
            RuleBookError::ProtectedLocation(path) => write!(
                formatter,
                "{} is a protected location (personal data, keychains, mail, cloud documents or a top-level folder) and cannot be cleaned by a custom rule.",
                path
            ),
            RuleBookError::TooShallow(path) => write!(
                formatter,
                "{} is too close to your home folder for this mode. Pick a more specific subfolder.",
                path
            ),
            RuleBookError::DuplicateID(id) => {
                write!(formatter, "A rule with id {} already exists.", id)
            }
            RuleBookError::UnknownRule(id) => write!(formatter, "No rule with id {}.", id),
            RuleBookError::BadFile(reason) => {
                write!(formatter, "The rules file could not be read: {}", reason)
            }
        }
    }
}

impl std::error::Error for RuleBookError {}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<Risk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autoselect: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excludes: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older_than_days: Option<i64>,
}

impl RuleOverride {
    pub fn is_empty(&self) -> bool {
        self.enabled.is_none()
            && self.title.is_none()
            && self.risk.is_none()
            && self.autoselect.is_none()
            && self.excludes.is_none()
            && self.older_than_days.is_none()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CustomRuleMode {
    Contents,
    Whole,
    LargeFiles,
}

impl CustomRuleMode {
    pub fn title(self) -> &'static str {
        match self {
            CustomRuleMode::Contents => "Each entry inside the folder",
            CustomRuleMode::Whole => "The folder as a whole",
            CustomRuleMode::LargeFiles => "Large files inside (report only)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomRule {
    pub id: String,
    pub title: String,
    pub category: JunkCategory,
    /// Path relative to the home folder, e.g. `Library/Caches/com.example.app`.
    pub relative_path: String,
    pub mode: CustomRuleMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older_than_days: Option<i64>,
    pub excludes: Vec<String>,
    pub risk: Risk,
    pub autoselect: bool,
    pub enabled: bool,
    pub created: Date,
}

impl Default for CustomRule {
    fn default() -> CustomRule {
        CustomRule {
            id: format!("custom-{}", random_hex8()),
            title: String::new(),
            category: JunkCategory::System,
            relative_path: String::new(),
            mode: CustomRuleMode::Contents,
            older_than_days: None,
            excludes: Vec::new(),
            risk: Risk::Caution,
            autoselect: false,
            enabled: true,
            created: Date::now(),
        }
    }
}

impl CustomRule {
    pub fn junk_rule(&self) -> JunkRule {
        let mode = match self.mode {
            CustomRuleMode::Contents => RuleMode::Contents,
            CustomRuleMode::Whole => RuleMode::Whole,
            CustomRuleMode::LargeFiles => RuleMode::LargeFiles(self.older_than_days),
        };
        JunkRule {
            id: self.id.clone(),
            title: self.title.clone(),
            category: self.category,
            location: Location::Home(self.relative_path.clone()),
            mode,
            excludes: self.excludes.clone(),
            risk: self.risk,
            autoselect: if self.mode == CustomRuleMode::LargeFiles {
                false
            } else {
                self.autoselect
            },
            requires_root: false,
            scan_only: self.mode == CustomRuleMode::LargeFiles,
            origin: RuleOrigin::Custom,
            owners: Vec::new(),
            min_age_hours: None,
            keep: None,
            kept_if_holding: Vec::new(),
            filter: None,
        }
    }
}

fn random_hex8() -> String {
    let mut bytes = [0u8; 4];
    let filled = fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .is_ok();
    if !filled {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos())
            .unwrap_or(0);
        bytes = nanos.to_le_bytes();
    }
    bytes.iter().map(|byte| format!("{:02x}", byte)).collect()
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuleFile {
    pub version: i64,
    pub overrides: HashMap<String, RuleOverride>,
    pub custom: Vec<CustomRule>,
}

struct BookState {
    file: RuleFile,
    cache: Option<Vec<JunkRule>>,
}

/// Persistent store of rule edits and custom rules, shared by the app and the CLI.
pub struct RuleBook {
    pub url: PathBuf,
    state: Mutex<BookState>,
}

impl RuleBook {
    pub fn new(url: Option<PathBuf>) -> RuleBook {
        let url = match url {
            Some(url) => url,
            None => match std::env::var("MACLEAN_RULES_FILE") {
                Ok(env) if !env.is_empty() => PathBuf::from(rules::expand_tilde(&env)),
                _ => default_url(),
            },
        };
        let file = read(&url).unwrap_or_else(|| RuleFile {
            version: 1,
            overrides: HashMap::new(),
            custom: Vec::new(),
        });
        RuleBook {
            url,
            state: Mutex::new(BookState { file, cache: None }),
        }
    }

    pub fn shared() -> &'static RuleBook {
        static SHARED: OnceLock<RuleBook> = OnceLock::new();
        SHARED.get_or_init(|| RuleBook::new(None))
    }

    pub fn snapshot(&self) -> RuleFile {
        self.state.lock().unwrap().file.clone()
    }

    pub fn custom_rules(&self) -> Vec<CustomRule> {
        self.snapshot().custom
    }

    pub fn override_for(&self, id: &str) -> Option<RuleOverride> {
        self.snapshot().overrides.get(id).cloned()
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        let state = self.snapshot();
        if let Some(custom) = state.custom.iter().find(|rule| rule.id == id) {
            return custom.enabled;
        }
        state
            .overrides
            .get(id)
            .and_then(|entry| entry.enabled)
            .unwrap_or(true)
    }

    pub fn is_custom(&self, id: &str) -> bool {
        self.snapshot().custom.iter().any(|rule| rule.id == id)
    }

    pub fn bundled(&self, id: &str) -> Option<JunkRule> {
        rules::bundled().iter().find(|rule| rule.id == id).cloned()
    }

    /// Every rule with edits applied, including disabled ones.
    pub fn resolved_rules(&self) -> Vec<JunkRule> {
        let mut state = self.state.lock().unwrap();
        if let Some(cache) = &state.cache {
            return cache.clone();
        }
        let resolved: Vec<JunkRule> = rules::bundled()
            .iter()
            .map(|rule| RuleBook::apply(state.file.overrides.get(&rule.id), rule))
            .chain(state.file.custom.iter().map(|rule| rule.junk_rule()))
            .collect();
        state.cache = Some(resolved.clone());
        resolved
    }

    /// Rules the scanner runs: resolved and enabled.
    pub fn active_rules(&self) -> Vec<JunkRule> {
        let state = self.snapshot();
        self.resolved_rules()
            .into_iter()
            .filter(|rule| {
                if let Some(custom) = state.custom.iter().find(|custom| custom.id == rule.id) {
                    return custom.enabled;
                }
                state
                    .overrides
                    .get(&rule.id)
                    .and_then(|entry| entry.enabled)
                    .unwrap_or(true)
            })
            .collect()
    }

    pub fn apply(override_value: Option<&RuleOverride>, rule: &JunkRule) -> JunkRule {
        let Some(override_value) = override_value else {
            return rule.clone();
        };
        if override_value.is_empty() {
            return rule.clone();
        }
        let mut mode = rule.mode.clone();
        if matches!(rule.mode, RuleMode::LargeFiles(_)) {
            if let Some(days) = override_value.older_than_days {
                mode = RuleMode::LargeFiles(if days > 0 { Some(days) } else { None });
            }
        }
        let is_only_toggle = override_value.title.is_none()
            && override_value.risk.is_none()
            && override_value.autoselect.is_none()
            && override_value.excludes.is_none()
            && override_value.older_than_days.is_none();
        let title = match &override_value.title {
            Some(title) if !title.is_empty() => title.clone(),
            _ => rule.title.clone(),
        };
        JunkRule {
            id: rule.id.clone(),
            title,
            category: rule.category,
            location: rule.location.clone(),
            mode,
            excludes: override_value
                .excludes
                .clone()
                .unwrap_or_else(|| rule.excludes.clone()),
            risk: override_value.risk.unwrap_or(rule.risk),
            autoselect: if rule.scan_only {
                rule.autoselect
            } else {
                override_value.autoselect.unwrap_or(rule.autoselect)
            },
            requires_root: rule.requires_root,
            scan_only: rule.scan_only,
            origin: if is_only_toggle {
                RuleOrigin::Bundled
            } else {
                RuleOrigin::Edited
            },
            owners: rule.owners.clone(),
            min_age_hours: rule.min_age_hours,
            keep: rule.keep.clone(),
            kept_if_holding: rule.kept_if_holding.clone(),
            filter: rule.filter,
        }
    }

    pub fn set_override(
        &self,
        override_value: Option<RuleOverride>,
        id: &str,
    ) -> Result<(), RuleBookError> {
        if self.bundled(id).is_none() {
            return Err(RuleBookError::UnknownRule(id.to_string()));
        }
        self.mutate(|file| match override_value {
            Some(value) if !value.is_empty() => {
                file.overrides.insert(id.to_string(), value);
            }
            _ => {
                file.overrides.remove(id);
            }
        })
    }

    pub fn set_enabled(&self, enabled: bool, id: &str) -> Result<(), RuleBookError> {
        if self.is_custom(id) {
            self.mutate(|file| {
                if let Some(index) = file.custom.iter().position(|rule| rule.id == id) {
                    file.custom[index].enabled = enabled;
                }
            })
        } else {
            let mut current = self.override_for(id).unwrap_or_default();
            current.enabled = if enabled { None } else { Some(false) };
            self.set_override(Some(current), id)
        }
    }

    /// Adds or replaces a custom rule after validating it.
    pub fn upsert(&self, rule: &CustomRule, home: &Path) -> Result<(), RuleBookError> {
        let mut rule = rule.clone();
        rule.title = rule.title.trim().to_string();
        rule.relative_path = RuleBook::validate(&rule, home)?;
        rule.excludes = rule
            .excludes
            .iter()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        if rules::bundled().iter().any(|bundled| bundled.id == rule.id) {
            return Err(RuleBookError::DuplicateID(rule.id));
        }
        self.mutate(|file| {
            if let Some(index) = file.custom.iter().position(|custom| custom.id == rule.id) {
                file.custom[index] = rule.clone();
            } else {
                file.custom.push(rule.clone());
            }
        })
    }

    pub fn delete_custom(&self, id: &str) -> Result<(), RuleBookError> {
        if !self.is_custom(id) {
            return Err(RuleBookError::UnknownRule(id.to_string()));
        }
        self.mutate(|file| file.custom.retain(|rule| rule.id != id))
    }

    pub fn reset_overrides(&self) -> Result<(), RuleBookError> {
        self.mutate(|file| file.overrides.clear())
    }

    pub fn reset_all(&self) -> Result<(), RuleBookError> {
        self.mutate(|file| {
            *file = RuleFile {
                version: 1,
                overrides: HashMap::new(),
                custom: Vec::new(),
            }
        })
    }

    pub fn reload(&self) {
        let mut state = self.state.lock().unwrap();
        state.file = read(&self.url).unwrap_or_else(|| RuleFile {
            version: 1,
            overrides: HashMap::new(),
            custom: Vec::new(),
        });
        state.cache = None;
    }

    pub fn export_data(&self) -> Result<String, RuleBookError> {
        encode(&self.snapshot())
    }

    /// Replaces the rule book with an exported file. Every custom rule is validated.
    pub fn import_data(&self, data: &str, home: &Path) -> Result<(), RuleBookError> {
        let incoming: RuleFile = serde_json::from_str(data)
            .map_err(|error| RuleBookError::BadFile(error.to_string()))?;
        let mut cleaned = RuleFile {
            version: 1,
            overrides: incoming
                .overrides
                .into_iter()
                .filter(|(id, _)| rules::bundled().iter().any(|rule| &rule.id == id))
                .collect(),
            custom: Vec::new(),
        };
        for mut rule in incoming.custom {
            rule.relative_path = RuleBook::validate(&rule, home)?;
            cleaned.custom.push(rule);
        }
        self.mutate(|file| *file = cleaned)
    }

    fn mutate<F: FnOnce(&mut RuleFile)>(&self, change: F) -> Result<(), RuleBookError> {
        let mut state = self.state.lock().unwrap();
        let mut next = state.file.clone();
        change(&mut next);
        let data = encode(&next)?;
        if let Some(parent) = self.url.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| RuleBookError::BadFile(error.to_string()))?;
        }
        let temp = self.url.with_extension("tmp");
        fs::write(&temp, data).map_err(|error| RuleBookError::BadFile(error.to_string()))?;
        fs::rename(&temp, &self.url).map_err(|error| RuleBookError::BadFile(error.to_string()))?;
        state.file = next;
        state.cache = None;
        Ok(())
    }

    /// Folders a custom rule may never target (relative to home).
    pub const PROTECTED_EXACT: [&'static str; 19] = [
        "",
        "Library",
        "Library/Application Support",
        "Library/Containers",
        "Library/Group Containers",
        "Library/Caches",
        "Library/Logs",
        "Library/Preferences",
        "Library/Developer",
        "Documents",
        "Desktop",
        "Downloads",
        "Pictures",
        "Music",
        "Movies",
        "Public",
        "Applications",
        "Library/CloudStorage",
        "Library/Mobile Documents",
    ];

    /// Subtrees a custom rule may never touch (relative to home).
    pub const PROTECTED_PREFIXES: [&'static str; 22] = [
        "Library/Keychains",
        "Library/Mail",
        "Library/Messages",
        "Library/Mobile Documents",
        "Library/CloudStorage",
        "Library/Preferences",
        "Library/Accounts",
        "Library/Cookies",
        "Library/Safari",
        "Library/Calendars",
        "Library/Reminders",
        "Library/Photos",
        "Library/IdentityServices",
        "Library/Application Support/AddressBook",
        "Library/Application Support/MacLean",
        "Pictures/Photos Library.photoslibrary",
        ".ssh",
        ".gnupg",
        ".aws",
        ".kube",
        ".config/gcloud",
        ".Trash",
    ];

    /// Normalises a user-entered path (absolute, `~/…`, or home-relative) into a
    /// home-relative path and rejects anything outside home or protected.
    pub fn normalize(input: &str, home: &Path) -> Result<String, RuleBookError> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(RuleBookError::EmptyPath);
        }
        let home_path = resolve(&standardized(&home.to_string_lossy()));
        let absolute = if let Some(rest) = trimmed.strip_prefix('~') {
            format!("{}{}", home.to_string_lossy(), rest)
        } else if trimmed.starts_with('/') {
            trimmed.to_string()
        } else {
            home.join(trimmed).to_string_lossy().into_owned()
        };
        if absolute.contains("/../") || absolute.ends_with("/..") {
            return Err(RuleBookError::OutsideHome(trimmed.to_string()));
        }
        let absolute = standardized(&absolute);
        let canonical = if Path::new(&absolute).exists() {
            resolve(&absolute)
        } else {
            absolute
        };
        let raw_home = standardized(&home.to_string_lossy());
        let relative = if canonical == home_path || canonical == raw_home {
            String::new()
        } else if let Some(rest) = canonical.strip_prefix(&format!("{}/", home_path)) {
            rest.to_string()
        } else if let Some(rest) = canonical.strip_prefix(&format!("{}/", raw_home)) {
            rest.to_string()
        } else {
            return Err(RuleBookError::OutsideHome(trimmed.to_string()));
        };
        Ok(relative.strip_suffix('/').unwrap_or(&relative).to_string())
    }

    /// Validates a custom rule and returns its normalised home-relative path.
    pub fn validate(rule: &CustomRule, home: &Path) -> Result<String, RuleBookError> {
        if rule.title.trim().is_empty() {
            return Err(RuleBookError::EmptyTitle);
        }
        let relative = RuleBook::normalize(&rule.relative_path, home)?;
        let display = format!("~/{}", relative);
        let lower = relative.to_lowercase();
        if RuleBook::PROTECTED_PREFIXES.iter().any(|prefix| {
            let prefix = prefix.to_lowercase();
            lower == prefix || lower.starts_with(&format!("{}/", prefix))
        }) {
            return Err(RuleBookError::ProtectedLocation(display));
        }
        if rule.mode != CustomRuleMode::LargeFiles
            && RuleBook::PROTECTED_EXACT
                .iter()
                .any(|exact| exact.to_lowercase() == lower)
        {
            return Err(RuleBookError::ProtectedLocation(display));
        }
        let depth = relative
            .split('/')
            .filter(|component| !component.is_empty())
            .count();
        match rule.mode {
            CustomRuleMode::LargeFiles => {
                if depth < 1 {
                    return Err(RuleBookError::TooShallow(display));
                }
            }
            CustomRuleMode::Contents => {
                if depth < 2 && !(depth == 1 && relative.starts_with('.')) {
                    return Err(RuleBookError::TooShallow(display));
                }
            }
            CustomRuleMode::Whole => {
                if depth < 2 {
                    return Err(RuleBookError::TooShallow(display));
                }
            }
        }
        Ok(relative)
    }
}

fn default_url() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_default();
    PathBuf::from(home).join("Library/Application Support/MacLean/rules.json")
}

fn read(url: &Path) -> Option<RuleFile> {
    let data = fs::read_to_string(url).ok()?;
    serde_json::from_str(&data).ok()
}

fn encode(file: &RuleFile) -> Result<String, RuleBookError> {
    json::to_pretty(file).map_err(|error| RuleBookError::BadFile(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn override_does_not_make_report_only_rules_autoselect() {
        let report_only = rules::bundled()
            .iter()
            .find(|rule| rule.scan_only)
            .unwrap()
            .clone();
        let applied = RuleBook::apply(
            Some(&RuleOverride {
                autoselect: Some(true),
                ..RuleOverride::default()
            }),
            &report_only,
        );
        assert_eq!(applied.autoselect, report_only.autoselect);
    }

    #[test]
    fn normalize_rejects_escape() {
        let home = std::env::temp_dir().join("maclean-normalize-test");
        assert!(matches!(
            RuleBook::normalize("~/../other", &home),
            Err(RuleBookError::OutsideHome(_))
        ));
    }

    #[test]
    fn protected_lists_match_swift() {
        assert_eq!(RuleBook::PROTECTED_EXACT.len(), 19);
        assert!(RuleBook::PROTECTED_PREFIXES.contains(&".ssh"));
    }

    #[test]
    fn empty_file_round_trips() {
        let file = RuleFile {
            version: 1,
            overrides: HashMap::new(),
            custom: Vec::new(),
        };
        let text = encode(&file).unwrap();
        assert_eq!(
            text,
            "{\n  \"custom\" : [\n\n  ],\n  \"overrides\" : {\n\n  },\n  \"version\" : 1\n}"
        );
        let decoded: RuleFile = serde_json::from_str(&text).unwrap();
        assert_eq!(decoded.version, 1);
    }

    #[test]
    fn protected_sets_are_lowercase_checked() {
        let home = std::env::temp_dir().join(format!("maclean-rules-{}", random_hex8()));
        let rule = CustomRule {
            title: "t".to_string(),
            relative_path: "~/DOCUMENTS".to_string(),
            ..CustomRule::default()
        };
        let result = RuleBook::validate(&rule, &home);
        assert!(matches!(result, Err(RuleBookError::ProtectedLocation(_))));
    }
}
