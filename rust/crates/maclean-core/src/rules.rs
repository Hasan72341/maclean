use crate::models::{JunkCategory, Risk};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub enum Location {
    Home(String),
    Absolute(String),
    VolumeTrashes,
    ContainerCaches,
    ContainerSubpath(String),
}

#[derive(Clone, Debug)]
pub enum RuleMode {
    Contents,
    Whole,
    LargeFiles(Option<i64>),
}

#[derive(Clone, Debug)]
pub struct JunkRule {
    pub id: String,
    pub title: String,
    pub category: JunkCategory,
    pub location: Location,
    pub mode: RuleMode,
    pub excludes: Vec<String>,
    pub risk: Risk,
    pub autoselect: bool,
    pub requires_root: bool,
    pub scan_only: bool,
    pub origin: RuleOrigin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleOrigin {
    Bundled,
    Edited,
    Custom,
}

impl JunkRule {
    pub fn is_excluded(&self, name: &str) -> bool {
        self.excludes.iter().any(|pattern| {
            if let Some(prefix) = pattern.strip_suffix('*') {
                return name.starts_with(prefix);
            }
            name == pattern
        })
    }

    pub fn targets_root_itself(&self) -> bool {
        matches!(self.mode, RuleMode::Whole)
    }
}

pub struct RuleRoots {
    pub home: PathBuf,
    pub include_system_paths: bool,
}

impl RuleRoots {
    pub fn new(home: PathBuf, include_system_paths: bool) -> RuleRoots {
        RuleRoots {
            home,
            include_system_paths,
        }
    }

    pub fn roots(&self, rule: &JunkRule) -> Vec<PathBuf> {
        match &rule.location {
            Location::Home(relative) => vec![self.home.join(relative)],
            Location::Absolute(path) => {
                if !self.include_system_paths {
                    return Vec::new();
                }
                vec![PathBuf::from(expand_tilde(path))]
            }
            Location::VolumeTrashes => {
                if !self.include_system_paths {
                    return Vec::new();
                }
                let mut names = match fs::read_dir("/Volumes") {
                    Ok(entries) => entries
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect::<Vec<String>>(),
                    Err(_) => return Vec::new(),
                };
                names.sort();
                let uid = unsafe { libc::getuid() };
                names
                    .into_iter()
                    .filter_map(|name| {
                        let volume = PathBuf::from("/Volumes").join(&name);
                        if !volume_is_local(&volume) {
                            return None;
                        }
                        Some(volume.join(format!(".Trashes/{}", uid)))
                    })
                    .collect()
            }
            Location::ContainerCaches => self
                .container_roots()
                .into_iter()
                .map(|root| root.join("Data/Library/Caches"))
                .collect(),
            Location::ContainerSubpath(relative) => self
                .container_roots()
                .into_iter()
                .map(|root| root.join(relative))
                .collect(),
        }
    }

    fn container_roots(&self) -> Vec<PathBuf> {
        let base = self.home.join("Library/Containers");
        read_dir_names(&base)
            .into_iter()
            .map(|name| base.join(name))
            .collect()
    }
}

pub fn expand_tilde(path: &str) -> String {
    if let Some(rest) = path.strip_prefix('~') {
        if rest.is_empty() || rest.starts_with('/') {
            let home = std::env::var("HOME").unwrap_or_default();
            return format!("{}{}", home, rest);
        }
    }
    path.to_string()
}

fn read_dir_names(dir: &Path) -> Vec<String> {
    let mut names = match fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<Vec<String>>(),
        Err(_) => return Vec::new(),
    };
    names.sort();
    names
}

fn volume_is_local(volume: &Path) -> bool {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let path = match CString::new(volume.as_os_str().as_bytes()) {
        Ok(path) => path,
        Err(_) => return true,
    };
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    let result = unsafe { libc::statfs(path.as_ptr(), info.as_mut_ptr()) };
    if result != 0 {
        return true;
    }
    let info = unsafe { info.assume_init() };
    (info.f_flags & libc::MNT_LOCAL as u32) != 0
}

const BROWSER_CACHE_NAMES: [&str; 6] = [
    "Google",
    "Firefox",
    "BraveSoftware",
    "Microsoft Edge",
    "com.apple.Safari",
    "Company.TheBrowserCompany.Arc",
];

const DEVELOPER_CACHE_NAMES: [&str; 7] = [
    "org.swift.swiftpm",
    "com.apple.dt.Xcode",
    "Homebrew",
    "com.apple.dt.XCTest",
    "com.apple.SoftwareUpdate",
    "org.sparkle-project.Sparkle",
    "com.openai.chat",
];

fn new_rule(
    id: &str,
    title: &str,
    category: JunkCategory,
    location: Location,
    mode: RuleMode,
) -> JunkRule {
    JunkRule {
        id: id.to_string(),
        title: title.to_string(),
        category,
        location,
        mode,
        excludes: Vec::new(),
        risk: Risk::Safe,
        autoselect: true,
        requires_root: false,
        scan_only: false,
        origin: RuleOrigin::Bundled,
    }
}

fn home(relative: &str) -> Location {
    Location::Home(relative.to_string())
}

fn build_bundled() -> Vec<JunkRule> {
    let mut rules: Vec<JunkRule> = Vec::new();

    rules.push(new_rule(
        "xcode-derived-data",
        "Xcode DerivedData",
        JunkCategory::Dev,
        home("Library/Developer/Xcode/DerivedData"),
        RuleMode::Contents,
    ));
    for (id, title, path) in [
        (
            "xcode-archives",
            "Xcode Archives",
            "Library/Developer/Xcode/Archives",
        ),
        (
            "ios-device-support",
            "iOS DeviceSupport",
            "Library/Developer/Xcode/iOS DeviceSupport",
        ),
        (
            "watchos-device-support",
            "watchOS DeviceSupport",
            "Library/Developer/Xcode/watchOS DeviceSupport",
        ),
        (
            "tvos-device-support",
            "tvOS DeviceSupport",
            "Library/Developer/Xcode/tvOS DeviceSupport",
        ),
        (
            "visionos-device-support",
            "visionOS DeviceSupport",
            "Library/Developer/Xcode/visionOS DeviceSupport",
        ),
    ] {
        rules.push(JunkRule {
            risk: Risk::Caution,
            autoselect: false,
            ..new_rule(id, title, JunkCategory::Dev, home(path), RuleMode::Contents)
        });
    }
    rules.push(new_rule(
        "simulator-caches",
        "CoreSimulator caches",
        JunkCategory::Dev,
        home("Library/Developer/CoreSimulator/Caches"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "swiftpm-cache",
        "Swift Package Manager cache",
        JunkCategory::Dev,
        home("Library/Caches/org.swift.swiftpm"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "xcode-caches",
        "Xcode caches",
        JunkCategory::Dev,
        home("Library/Caches/com.apple.dt.Xcode"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "homebrew-cache",
        "Homebrew downloads",
        JunkCategory::Dev,
        home("Library/Caches/Homebrew"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "npm-cache",
        "npm cache",
        JunkCategory::Dev,
        home(".npm/_cacache"),
        RuleMode::Whole,
    ));
    rules.push(JunkRule {
        risk: Risk::Caution,
        autoselect: false,
        ..new_rule(
            "gradle-cache",
            "Gradle cache",
            JunkCategory::Dev,
            home(".gradle/caches"),
            RuleMode::Whole,
        )
    });
    rules.push(new_rule(
        "cargo-cache",
        "Cargo registry cache",
        JunkCategory::Dev,
        home(".cargo/registry/cache"),
        RuleMode::Whole,
    ));

    for (id, title, path) in [
        (
            "chrome-cache",
            "Google Chrome caches",
            "Library/Caches/Google/Chrome",
        ),
        ("firefox-cache", "Firefox caches", "Library/Caches/Firefox"),
        (
            "safari-cache",
            "Safari caches",
            "Library/Caches/com.apple.Safari",
        ),
        (
            "edge-cache",
            "Microsoft Edge caches",
            "Library/Caches/Microsoft Edge",
        ),
        (
            "brave-cache",
            "Brave caches",
            "Library/Caches/BraveSoftware",
        ),
        (
            "arc-cache",
            "Arc caches",
            "Library/Caches/Company.TheBrowserCompany.Arc",
        ),
    ] {
        rules.push(new_rule(
            id,
            title,
            JunkCategory::Browser,
            home(path),
            RuleMode::Contents,
        ));
    }

    rules.push(JunkRule {
        excludes: BROWSER_CACHE_NAMES
            .iter()
            .chain(DEVELOPER_CACHE_NAMES.iter())
            .map(|name| name.to_string())
            .collect(),
        ..new_rule(
            "user-caches",
            "User caches",
            JunkCategory::System,
            home("Library/Caches"),
            RuleMode::Contents,
        )
    });
    rules.push(new_rule(
        "user-logs",
        "User logs and diagnostics",
        JunkCategory::System,
        home("Library/Logs"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "saved-application-state",
        "Saved application state",
        JunkCategory::System,
        home("Library/Saved Application State"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "crash-reporter",
        "Crash reporter data",
        JunkCategory::System,
        home("Library/Application Support/CrashReporter"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "mail-downloads",
        "Mail downloads",
        JunkCategory::System,
        home("Library/Containers/com.apple.mail/Data/Library/Mail Downloads"),
        RuleMode::Contents,
    ));
    rules.push(JunkRule {
        risk: Risk::Caution,
        autoselect: false,
        ..new_rule(
            "ios-backups",
            "iOS device backups",
            JunkCategory::System,
            home("Library/Application Support/MobileSync/Backup"),
            RuleMode::Contents,
        )
    });
    rules.push(JunkRule {
        risk: Risk::Caution,
        autoselect: false,
        requires_root: true,
        ..new_rule(
            "system-logs",
            "System logs",
            JunkCategory::System,
            Location::Absolute("/Library/Logs".to_string()),
            RuleMode::Contents,
        )
    });
    rules.push(JunkRule {
        risk: Risk::Caution,
        autoselect: false,
        requires_root: true,
        ..new_rule(
            "system-caches",
            "System caches",
            JunkCategory::System,
            Location::Absolute("/Library/Caches".to_string()),
            RuleMode::Contents,
        )
    });
    rules.push(new_rule(
        "sandbox-container-caches",
        "Sandbox container caches",
        JunkCategory::System,
        Location::ContainerCaches,
        RuleMode::Contents,
    ));
    rules.push(JunkRule {
        risk: Risk::Caution,
        autoselect: false,
        ..new_rule(
            "sandbox-autosave",
            "Sandbox autosave information",
            JunkCategory::System,
            Location::ContainerSubpath("Data/Library/Autosave Information".to_string()),
            RuleMode::Contents,
        )
    });
    rules.push(JunkRule {
        risk: Risk::Caution,
        autoselect: false,
        ..new_rule(
            "simulator-runtimes",
            "Unused simulator runtimes",
            JunkCategory::Dev,
            home("Library/Developer/CoreSimulator/Profiles/Runtimes"),
            RuleMode::Contents,
        )
    });
    rules.push(new_rule(
        "xcode-previews",
        "Xcode preview caches",
        JunkCategory::Dev,
        home("Library/Developer/Xcode/UserData/Previews"),
        RuleMode::Contents,
    ));

    for (id, title, path, risk, autoselect) in [
        (
            "ollama-models",
            "Ollama local models",
            ".ollama/models",
            Risk::Caution,
            false,
        ),
        (
            "huggingface-cache",
            "Hugging Face model cache",
            ".cache/huggingface",
            Risk::Caution,
            false,
        ),
        (
            "torch-cache",
            "PyTorch model cache",
            ".cache/torch",
            Risk::Caution,
            false,
        ),
        (
            "whisper-cache",
            "Whisper model cache",
            ".cache/whisper",
            Risk::Caution,
            false,
        ),
        (
            "lmstudio-models",
            "LM Studio local models",
            ".lmstudio/models",
            Risk::Caution,
            false,
        ),
    ] {
        rules.push(JunkRule {
            risk,
            autoselect,
            ..new_rule(id, title, JunkCategory::Ai, home(path), RuleMode::Whole)
        });
    }
    rules.push(new_rule(
        "cursor-cache",
        "Cursor cache",
        JunkCategory::Ai,
        home("Library/Application Support/Cursor/Cache"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "cursor-cached-data",
        "Cursor cached data",
        JunkCategory::Ai,
        home("Library/Application Support/Cursor/CachedData"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "claude-cache",
        "Claude desktop cache",
        JunkCategory::Ai,
        home("Library/Application Support/Claude/Cache"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "chatgpt-cache",
        "ChatGPT desktop cache",
        JunkCategory::Ai,
        home("Library/Caches/com.openai.chat"),
        RuleMode::Contents,
    ));

    rules.push(new_rule(
        "softwareupdate-cache",
        "macOS software update cache",
        JunkCategory::Updates,
        home("Library/Caches/com.apple.SoftwareUpdate"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "sparkle-cache",
        "Sparkle updater cache",
        JunkCategory::Updates,
        home("Library/Caches/org.sparkle-project.Sparkle"),
        RuleMode::Contents,
    ));
    rules.push(JunkRule {
        risk: Risk::Caution,
        autoselect: false,
        requires_root: true,
        ..new_rule(
            "system-updates",
            "Downloaded system updates",
            JunkCategory::Updates,
            Location::Absolute("/Library/Updates".to_string()),
            RuleMode::Contents,
        )
    });

    rules.push(new_rule(
        "user-trash",
        "User Trash",
        JunkCategory::Trash,
        home(".Trash"),
        RuleMode::Contents,
    ));
    rules.push(new_rule(
        "volume-trashes",
        "Mounted volume Trash bins",
        JunkCategory::Trash,
        Location::VolumeTrashes,
        RuleMode::Contents,
    ));

    for (id, title, path) in [
        ("large-downloads", "Large files in Downloads", "Downloads"),
        ("large-desktop", "Large files on Desktop", "Desktop"),
        ("large-documents", "Large files in Documents", "Documents"),
        ("large-movies", "Large files in Movies", "Movies"),
    ] {
        rules.push(JunkRule {
            risk: Risk::Caution,
            autoselect: false,
            scan_only: true,
            ..new_rule(
                id,
                title,
                JunkCategory::Large,
                home(path),
                RuleMode::LargeFiles(None),
            )
        });
    }

    rules
}

/// The rules shipped with the engine, before any user edits.
pub fn bundled() -> &'static [JunkRule] {
    static BUNDLED: OnceLock<Vec<JunkRule>> = OnceLock::new();
    BUNDLED.get_or_init(build_bundled)
}

/// Enabled rules with user edits applied, plus enabled custom rules.
pub fn all() -> Vec<JunkRule> {
    crate::rule_book::RuleBook::shared().active_rules()
}

/// Every rule including disabled ones, with user edits applied.
pub fn resolved() -> Vec<JunkRule> {
    crate::rule_book::RuleBook::shared().resolved_rules()
}

/// Resolves a rule (edited, custom or disabled) so items scanned earlier can
/// still be validated against their roots.
pub fn rule(id: &str) -> Option<JunkRule> {
    resolved().into_iter().find(|rule| rule.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_are_unique() {
        let ids: Vec<&str> = bundled().iter().map(|rule| rule.id.as_str()).collect();
        let unique: std::collections::HashSet<&str> = ids.iter().copied().collect();
        assert_eq!(ids.len(), unique.len());
    }

    #[test]
    fn every_category_has_rules() {
        for category in JunkCategory::ALL {
            assert!(
                bundled().iter().any(|rule| rule.category == category),
                "missing rules for {}",
                category.raw_value()
            );
        }
    }
}
