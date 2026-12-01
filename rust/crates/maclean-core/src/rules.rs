use crate::models::{JunkCategory, Risk};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub enum Location {
    Home(String),
    /// Several places, each under the home folder unless it starts with `/`
    /// (a system path), `$TMPDIR/` or `$DARWIN_USER_CACHE_DIR/` (the person's
    /// own temporary and cache folders under /var/folders). Any part of a
    /// path may hold `*`: see `expand`.
    HomeEach(Vec<String>),
    Absolute(String),
    VolumeTrashes,
    ContainerCaches,
    ContainerSubpath(String),
    /// What a tool cleans itself (see `tool_cleanups`), by its rule id: the
    /// clean runs the tool and removes nothing.
    Tool(String),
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
    /// Programs (by file name) or apps (by bundle id) that use these files:
    /// while any is running, or when that cannot be told, the rule is left
    /// alone, at the scan and again just before removing.
    pub owners: Vec<String>,
    /// Items changed more recently than this many hours ago are kept.
    pub min_age_hours: Option<u32>,
    /// For version folders: which to keep. See `Keep`.
    pub keep: Option<Keep>,
    /// An entry holding any of these paths (relative to it) is kept, such as
    /// an update an app has staged but not yet installed.
    pub kept_if_holding: Vec<String>,
    /// A condition the entries must meet, checked at the scan and again just
    /// before removing.
    pub filter: Option<crate::rule_filters::Filter>,
}

/// Version folders that stay when old ones are removed. Siblings in the same
/// folder form a group; in each group the targets of `links`, anything named
/// `current` or `Current` and what such a link points to, and the `newest`
/// other entries by modification time stay.
#[derive(Clone, Debug, Default)]
pub struct Keep {
    pub newest: usize,
    /// Links (under the home folder) to the version in use. When a group
    /// holds none of their targets, nothing in it can be shown to be unused,
    /// so all of it stays.
    pub links: Vec<String>,
    /// A `current` or `Current` link must be there and resolve, or the whole
    /// group stays.
    pub needs_current: bool,
    /// Files (under the home folder) whose first line names the entry in use.
    /// One that cannot be read, or names nothing plausible, keeps everything.
    pub named_by: Vec<String>,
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
        let roots = self.located(rule);
        match &rule.keep {
            Some(keep) => self.without_kept(keep, roots),
            None => roots,
        }
    }

    fn located(&self, rule: &JunkRule) -> Vec<PathBuf> {
        match &rule.location {
            Location::Home(relative) => vec![self.home.join(relative)],
            Location::HomeEach(paths) => paths
                .iter()
                .flat_map(|path| {
                    let (base, pattern) = if let Some(rest) = path.strip_prefix("$TMPDIR/") {
                        (user_folder(libc::_CS_DARWIN_USER_TEMP_DIR), rest)
                    } else if let Some(rest) = path.strip_prefix("$DARWIN_USER_CACHE_DIR/") {
                        (user_folder(libc::_CS_DARWIN_USER_CACHE_DIR), rest)
                    } else if let Some(rest) = path.strip_prefix('/') {
                        (Some(PathBuf::from("/")), rest)
                    } else {
                        return expand(&self.home, path);
                    };
                    // Outside the home folder, like `Absolute`.
                    match base {
                        Some(base) if self.include_system_paths => expand(&base, pattern),
                        _ => Vec::new(),
                    }
                })
                .collect(),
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
            Location::Tool(id) => crate::tool_cleanups::roots(id, &self.home, self.include_system_paths),
        }
    }

    /// `roots` less the version folders `keep` holds on to.
    fn without_kept(&self, keep: &Keep, roots: Vec<PathBuf>) -> Vec<PathBuf> {
        let mut active: Vec<PathBuf> = Vec::new();
        for link in &keep.links {
            let link = self.home.join(link);
            if fs::symlink_metadata(&link).is_err() {
                continue;
            }
            match fs::canonicalize(&link) {
                Ok(target) => active.push(target),
                // A link to the version in use that leads nowhere: which one
                // is in use cannot be told, so nothing goes.
                Err(_) => return Vec::new(),
            }
        }
        let mut named: Vec<String> = Vec::new();
        for file in &keep.named_by {
            let first = fs::read_to_string(self.home.join(file)).ok().and_then(|text| text.lines().next().map(|line| line.trim().to_string()));
            match first {
                Some(name) if name.starts_with(|c: char| c.is_ascii_digit()) && !name.contains('/') && !name.contains("..") => named.push(name),
                _ => return Vec::new(),
            }
        }
        let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
        for root in roots {
            let parent = root.parent().map(Path::to_path_buf).unwrap_or_default();
            match groups.iter_mut().find(|(folder, _)| *folder == parent) {
                Some((_, members)) => members.push(root),
                None => groups.push((parent, vec![root])),
            }
        }
        let holds = |entry: &Path, target: &Path| match fs::canonicalize(entry) {
            Ok(entry) => target == entry || target.starts_with(&entry),
            Err(_) => true,
        };
        let mut out = Vec::new();
        for (folder, members) in groups {
            let mut targets: Vec<PathBuf> = active.iter().filter(|target| target.starts_with(fs::canonicalize(&folder).unwrap_or_else(|_| folder.clone()))).cloned().collect();
            if !keep.links.is_empty() && targets.is_empty() {
                continue;
            }
            let mut current_ok = false;
            let mut broken = false;
            for name in ["current", "Current"] {
                let link = folder.join(name);
                match fs::symlink_metadata(&link) {
                    Ok(meta) if meta.file_type().is_symlink() => match fs::canonicalize(&link) {
                        Ok(target) => {
                            targets.push(target);
                            current_ok = true;
                        }
                        Err(_) => broken = true,
                    },
                    Ok(_) => current_ok = true,
                    Err(_) => {}
                }
            }
            if broken || (keep.needs_current && !current_ok) {
                continue;
            }
            let mut others: Vec<(PathBuf, std::time::SystemTime)> = members
                .into_iter()
                .filter(|member| {
                    let name = member.file_name().map(|name| name.to_string_lossy().to_lowercase()).unwrap_or_default();
                    name != "current"
                        && !targets.iter().any(|target| holds(member, target))
                        && !named.iter().any(|kept| member.file_name().map_or(false, |file| file.to_string_lossy() == kept.as_str()))
                })
                .map(|member| {
                    let modified = fs::symlink_metadata(&member).and_then(|meta| meta.modified()).unwrap_or(std::time::UNIX_EPOCH);
                    (member, modified)
                })
                .collect();
            others.sort_by(|a, b| b.1.cmp(&a.1));
            out.extend(others.into_iter().skip(keep.newest).map(|(member, _)| member));
        }
        out
    }

    fn container_roots(&self) -> Vec<PathBuf> {
        let base = self.home.join("Library/Containers");
        read_dir_names(&base)
            .into_iter()
            .map(|name| base.join(name))
            .collect()
    }
}

/// The person's own temporary or cache folder under /var/folders.
fn user_folder(name: libc::c_int) -> Option<PathBuf> {
    let mut buffer = vec![0u8; 1024];
    let length = unsafe { libc::confstr(name, buffer.as_mut_ptr() as *mut libc::c_char, buffer.len()) };
    if length == 0 || length > buffer.len() {
        return None;
    }
    let text = String::from_utf8_lossy(&buffer[..length - 1]).trim_end_matches('/').to_string();
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// Folders a bare `*` never matches: Apple's own, which hold system state.
const APPLE_OWNED: [&str; 3] = ["com.apple.", "group.com.apple.", "systemgroup.com.apple."];

/// `*` within one part of a path: any run of characters.
fn glob_matches(pattern: &str, name: &str) -> bool {
    let pieces: Vec<&str> = pattern.split('*').collect();
    if pieces.len() == 1 {
        return pattern == name;
    }
    let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
    if !name.starts_with(first) || name.len() < first.len() + last.len() || !name.ends_with(last) {
        return false;
    }
    let mut rest = &name[first.len()..name.len() - last.len()];
    for piece in &pieces[1..pieces.len() - 1] {
        match rest.find(piece) {
            Some(at) => rest = &rest[at + piece.len()..],
            None => return false,
        }
    }
    true
}

/// The paths below `base` that `pattern` names. A part holding `*` matches
/// the entries of its folder by name, never through a link; a hidden name only
/// when the part itself starts with a dot, and Apple's folders never by a
/// bare `*`. Parts without `*` are taken as they are.
pub fn expand(base: &Path, pattern: &str) -> Vec<PathBuf> {
    let parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
    let mut current = vec![base.to_path_buf()];
    for (index, part) in parts.iter().enumerate() {
        if *part == "**" {
            // This folder and every one below it, never through a link or
            // into a hidden folder, at most eight deep.
            let mut all = Vec::new();
            let mut level = current;
            for _ in 0..=8 {
                all.extend(level.iter().cloned());
                let mut deeper = Vec::new();
                for folder in &level {
                    for name in read_dir_names(folder) {
                        let path = folder.join(&name);
                        if !name.starts_with('.') && fs::symlink_metadata(&path).map_or(false, |meta| meta.is_dir()) {
                            deeper.push(path);
                        }
                    }
                }
                if deeper.is_empty() {
                    break;
                }
                level = deeper;
            }
            current = all;
            continue;
        }
        if !part.contains('*') {
            current = current.into_iter().map(|path| path.join(part)).collect();
            continue;
        }
        let last = index + 1 == parts.len();
        let mut next = Vec::new();
        for folder in &current {
            for name in read_dir_names(folder) {
                if !glob_matches(part, &name)
                    || (name.starts_with('.') && !part.starts_with('.'))
                    || (*part == "*" && APPLE_OWNED.iter().any(|prefix| name.starts_with(prefix)))
                {
                    continue;
                }
                let path = folder.join(&name);
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.file_type().is_symlink() => continue,
                    Ok(meta) if !last && !meta.is_dir() => continue,
                    Ok(_) => next.push(path),
                    Err(_) => continue,
                }
            }
        }
        current = next;
    }
    current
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

const BROWSER_CACHE_NAMES: [&str; 10] = [
    "Google",
    "Firefox",
    "BraveSoftware",
    "Microsoft Edge",
    "com.apple.Safari",
    "Company.TheBrowserCompany.Arc",
    "company.thebrowser.Browser",
    "Dia",
    "BrowserOS",
    "com.ardia.browser",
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

/// The rule whose scan has Mole's Cloud & Office time budget.
pub const CLOUD_OFFICE_RULE: &str = "cloud-office-caches";

pub(crate) fn new_rule(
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
        owners: Vec::new(),
        min_age_hours: None,
        keep: None,
        kept_if_holding: Vec::new(),
        filter: None,
    }
}

fn home(relative: &str) -> Location {
    Location::Home(relative.to_string())
}

fn build_bundled() -> Vec<JunkRule> {
    let mut rules: Vec<JunkRule> = Vec::new();

    let owners = |names: &[&str]| -> Vec<String> { names.iter().map(|name| name.to_string()).collect() };
    rules.push(JunkRule {
        owners: owners(crate::app_rules::XCODE),
        ..new_rule(
            "xcode-derived-data",
            "Xcode DerivedData",
            JunkCategory::Dev,
            home("Library/Developer/Xcode/DerivedData"),
            RuleMode::Contents,
        )
    });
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
    rules.push(JunkRule {
        owners: owners(crate::app_rules::SIMULATOR),
        ..new_rule(
            "simulator-caches",
            "CoreSimulator caches",
            JunkCategory::Dev,
            home("Library/Developer/CoreSimulator/Caches"),
            RuleMode::Contents,
        )
    });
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
    rules.push(JunkRule {
        // Homebrew's copy of its package index, which `brew` reads offline.
        excludes: vec!["api".to_string()],
        ..new_rule(
            "homebrew-cache",
            "Homebrew downloads",
            JunkCategory::Dev,
            home("Library/Caches/Homebrew"),
            RuleMode::Contents,
        )
    });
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
        owners: owners(&["cmdline~org.gradle.launcher.daemon", "cmdline~gradledaemon", "cmdline~gradle-launcher"]),
        ..new_rule(
            "gradle-cache",
            "Gradle cache",
            JunkCategory::Dev,
            home(".gradle/caches"),
            RuleMode::Whole,
        )
    });
    rules.push(JunkRule {
        owners: owners(&["cargo", "rustc", "rustdoc", "clippy-driver", "cargo-nextest"]),
        ..new_rule(
            "cargo-cache",
            "Cargo registry cache",
            JunkCategory::Dev,
            home(".cargo/registry/cache"),
            RuleMode::Whole,
        )
    });

    // The browsers' own caches. Chrome's and Brave's folders are named after
    // their makers, which matches no app, so each rule names its browser.
    for (id, title, paths, browser) in [
        ("chrome-cache", "Google Chrome caches", &["Library/Caches/Google/Chrome"][..], crate::app_rules::CHROME),
        ("firefox-cache", "Firefox caches", &["Library/Caches/Firefox"][..], &[][..]),
        ("safari-cache", "Safari caches", &["Library/Caches/com.apple.Safari"][..], &[][..]),
        ("edge-cache", "Microsoft Edge caches", &["Library/Caches/Microsoft Edge"][..], &["Microsoft Edge", "com.microsoft.edgemac"][..]),
        ("brave-cache", "Brave caches", &["Library/Caches/BraveSoftware"][..], &["Brave Browser", "com.brave.Browser"][..]),
        (
            "arc-cache",
            "Arc caches",
            &["Library/Caches/Company.TheBrowserCompany.Arc", "Library/Caches/company.thebrowser.Browser"][..],
            &["Arc", "company.thebrowser.Browser"][..],
        ),
    ] {
        rules.push(JunkRule {
            owners: owners(browser),
            ..new_rule(
                id,
                title,
                JunkCategory::Browser,
                Location::HomeEach(paths.iter().map(|path| path.to_string()).collect()),
                RuleMode::Contents,
            )
        });
    }

    // Each app's and tool's own places; before the general sweeps below, so
    // what these list is not listed twice.
    rules.extend(crate::app_rules::rules());
    rules.extend(crate::app_rules::chromium_app_caches());

    // Mole's "Cloud & Office" section: these caches would otherwise be part
    // of User caches below, which skips what this rule has claimed. The scan
    // of the group has one time budget (MOLE_CLOUD_OFFICE_SECTION_BUDGET_SEC).
    rules.push(new_rule(
        CLOUD_OFFICE_RULE,
        "Cloud & Office caches",
        JunkCategory::System,
        Location::HomeEach(
            [
                "com.getdropbox.dropbox",
                "com.dropbox.*",
                "com.google.GoogleDrive",
                "com.baidu.netdisk",
                "com.alibaba.teambitiondisk",
                "com.box.desktop",
                "com.microsoft.OneDrive",
                "com.microsoft.Word",
                "com.microsoft.Excel",
                "com.microsoft.Powerpoint",
                "com.microsoft.Outlook",
                "com.apple.iWork.*",
                "com.kingsoft.wpsoffice.mac",
                "org.mozilla.thunderbird",
                "com.apple.mail",
            ]
            .iter()
            .map(|name| format!("Library/Caches/{}", name))
            .collect(),
        ),
        RuleMode::Whole,
    ));
    rules.push(JunkRule {
        excludes: BROWSER_CACHE_NAMES
            .iter()
            .chain(DEVELOPER_CACHE_NAMES.iter())
            .chain(KEPT_CACHE_NAMES.iter())
            .map(|name| name.to_string())
            .collect(),
        // An update an app has downloaded and is waiting to install.
        kept_if_holding: vec!["org.sparkle-project.Sparkle/Installation".to_string()],
        ..new_rule(
            "user-caches",
            "User caches",
            JunkCategory::System,
            home("Library/Caches"),
            RuleMode::Contents,
        )
    });
    rules.push(JunkRule {
        // The cleanup history of MacLean and Mole: `history` reads it.
        // Diagnostic reports have their own rule, which keeps the folder.
        excludes: vec!["maclean".to_string(), "mole".to_string(), "DiagnosticReports".to_string()],
        ..new_rule(
            "user-logs",
            "User logs and diagnostics",
            JunkCategory::System,
            home("Library/Logs"),
            RuleMode::Contents,
        )
    });
    // What reopens windows after a restart: kept for a month, as Mole does.
    rules.push(JunkRule {
        min_age_hours: Some(30 * 24),
        ..new_rule(
            "saved-application-state",
            "Saved application state",
            JunkCategory::System,
            home("Library/Saved Application State"),
            RuleMode::Contents,
        )
    });
    rules.push(JunkRule {
        min_age_hours: Some(30 * 24),
        ..new_rule(
            "crash-reporter",
            "Crash reporter data",
            JunkCategory::System,
            home("Library/Application Support/CrashReporter"),
            RuleMode::Contents,
        )
    });
    // Copies of attachments opened from Mail, which may have been edited
    // there: only the ones left alone for a month.
    rules.push(JunkRule {
        min_age_hours: Some(30 * 24),
        owners: owners(&["Mail", "com.apple.mail"]),
        filter: Some(crate::rule_filters::Filter::UntouchedMailCopies),
        ..new_rule(
            "mail-downloads",
            "Mail downloads",
            JunkCategory::System,
            Location::HomeEach(vec![
                "Library/Containers/com.apple.mail/Data/Library/Mail Downloads".to_string(),
                "Library/Mail Downloads".to_string(),
            ]),
            RuleMode::Contents,
        )
    });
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
    rules.push(JunkRule {
        // The rendered wallpapers on screen now.
        excludes: vec!["com.apple.wallpaper.caches".to_string()],
        ..new_rule(
            "sandbox-container-caches",
            "Sandbox container caches",
            JunkCategory::System,
            Location::ContainerCaches,
            RuleMode::Contents,
        )
    });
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
/// Folders in `~/Library/Caches` that hold state rather than cache: who
/// you are signed in as, what is still syncing or downloading, and how a VPN
/// connects. Clearing them signs people out, loses work in flight or drops a
/// tunnel, so no clean lists them.
pub const KEPT_CACHE_NAMES: &[&str] = &[
    // Google sign-in: a device id, and usage reports still waiting to be sent.
    "GIPPseudonymousID",
    "CCTClearcutLogger",
    // Apple Account, Messages and FaceTime sign-in.
    "com.apple.akd",
    "com.apple.AuthKit*",
    "com.apple.identityservicesd",
    "com.apple.imfoundation*",
    // iCloud and CloudKit sync state, and background downloads in progress.
    "com.apple.bird",
    "com.apple.cloudd",
    "com.apple.nsurlsessiond",
    // Calendars, Reminders, Wallet and Home keep their working data here.
    "com.apple.CalendarAgent",
    "com.apple.remindd",
    "com.apple.passd",
    "com.apple.HomeKit*",
    // iCloud Private Relay, and VPN and proxy clients.
    "com.apple.networkserviceproxy",
    "com.wireguard.macos*",
    "net.tunnelblick.tunnelblick*",
    "com.tailscale*",
    "io.tailscale*",
    "com.cisco.secureclient*",
    "com.cisco.anyconnect*",
    "com.paloaltonetworks*",
    "com.zscaler*",
    "com.nordvpn*",
    "com.expressvpn*",
    "com.cloudflare.1dot1dot1dot1*",
    "com.nssurge*",
    // Search, fonts and iCloud sync: rebuilt slowly, and broken meanwhile.
    "com.apple.FontRegistry*",
    "com.apple.spotlight*",
    "com.apple.Spotlight*",
    "CloudKit*",
    "com.apple.finder",
    // Not caches whatever the folder: what a tool runs from or the person
    // chose to download.
    "com.spotify.client",
    "ms-playwright*",
    "camoufox*",
    "Cypress*",
    "kitty",
    "llama.cpp",
    "Buzz",
    "tealdeer",
    "deno",
    "mbx",
    "org.R-project.R",
    // Poetry's virtualenvs and pnpm's `dlx` packages are what projects and
    // running commands use; their download caches have rules of their own.
    "pypoetry",
    "pnpm",
    // Codex's sign-in and storage, beside the web caches its rule takes.
    "Codex",
    "JetBrains*",
    "com.jetbrains.toolbox*",
];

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

    /// Sign-in, sync and VPN state in the caches folder is never listed;
    /// ordinary caches beside it still are.
    #[test]
    fn caches_holding_sign_in_and_vpn_state_are_kept() {
        let rule = rule("user-caches").unwrap();
        for kept in ["GIPPseudonymousID", "com.apple.identityservicesd", "com.apple.AuthKit.cache", "com.tailscale.ipn.macos", "com.apple.nsurlsessiond"] {
            assert!(rule.is_excluded(kept), "{}", kept);
        }
        assert!(!rule.is_excluded("com.example.app"));
        assert!(!rule.is_excluded("com.apple.parsecd"));
    }

    #[test]
    fn stars_match_within_one_part_of_a_name() {
        assert!(glob_matches("*.log", "a.log"));
        assert!(glob_matches("*CFNetworkDownload*.tmp", "x_CFNetworkDownload_1.tmp"));
        assert!(glob_matches("wew_*", "wew_12"));
        assert!(!glob_matches("*.log", "a.log.gz"));
        assert!(!glob_matches("ab*ba", "aba"));
        assert!(glob_matches("Profile *", "Profile 2"));
    }

    /// A bare `*` never reaches Apple's folders, hidden names or links; a
    /// part naming a dot matches hidden names.
    #[test]
    fn patterns_stay_out_of_apple_folders_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        for folder in ["com.example.app/Logs", "com.apple.notes/Logs", ".hidden/Logs", "real/Logs"] {
            fs::create_dir_all(base.join(folder)).unwrap();
        }
        std::os::unix::fs::symlink(base.join("real"), base.join("link")).unwrap();
        fs::write(base.join(".zcompdump-host"), b"x").unwrap();
        let found: Vec<String> = expand(base, "*/Logs")
            .iter()
            .map(|path| path.strip_prefix(base).unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(found, vec!["com.example.app/Logs", "real/Logs"]);
        assert_eq!(expand(base, ".zcompdump*").len(), 1);
        assert_eq!(expand(base, "com.apple.*/Logs").len(), 1);
    }

    fn version_home() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(dir.path()).unwrap();
        (dir, home)
    }

    fn aged(path: &Path, days_ago: u64) {
        let when = std::time::SystemTime::now() - std::time::Duration::from_secs(days_ago * 86_400);
        fs::File::options().write(true).open(path).or_else(|_| fs::File::open(path)).unwrap().set_modified(when).unwrap();
    }

    fn names(roots: Vec<PathBuf>) -> Vec<String> {
        let mut names: Vec<String> = roots.iter().map(|root| root.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }

    /// The version a tool's link runs and the newest other stay; the rest
    /// go. No link, or one leading nowhere, keeps them all.
    #[test]
    fn old_cli_versions_go_but_the_active_and_newest_stay() {
        let (_dir, home) = version_home();
        let versions = home.join(".local/share/claude/versions");
        fs::create_dir_all(&versions).unwrap();
        for (version, age) in [("1.0.0", 9), ("1.0.1", 7), ("1.0.2", 5), ("1.0.3", 1)] {
            fs::write(versions.join(version), b"bin").unwrap();
            aged(&versions.join(version), age);
        }
        let rule = rule("ai-cli-old-versions").unwrap();
        let roots = RuleRoots::new(home.clone(), false);
        assert!(roots.roots(&rule).is_empty(), "no link: nothing can be shown unused");
        fs::create_dir_all(home.join(".local/bin")).unwrap();
        std::os::unix::fs::symlink(versions.join("1.0.1"), home.join(".local/bin/claude")).unwrap();
        assert_eq!(names(roots.roots(&rule)), vec!["1.0.0", "1.0.2"]);
        fs::remove_file(home.join(".local/bin/claude")).unwrap();
        std::os::unix::fs::symlink(versions.join("9.9.9"), home.join(".local/bin/claude")).unwrap();
        assert!(roots.roots(&rule).is_empty(), "a link leading nowhere keeps everything");
    }

    /// Old browser versions go; Current, its target and a staged update stay,
    /// and without Current nothing goes.
    #[test]
    fn old_browser_versions_keep_current_and_a_staged_update() {
        let (_dir, home) = version_home();
        let versions = home.join("Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions");
        for (version, age) in [("118", 30), ("119", 20), ("120", 10), ("121", 1)] {
            fs::create_dir_all(versions.join(version)).unwrap();
            aged(&versions.join(version), age);
        }
        let rule = rule("chrome-old-versions").unwrap();
        let roots = RuleRoots::new(home.clone(), false);
        assert!(roots.roots(&rule).is_empty(), "no Current: the app is left alone");
        std::os::unix::fs::symlink("120", versions.join("Current")).unwrap();
        assert_eq!(names(roots.roots(&rule)), vec!["118", "119"]);
    }

    /// The version Claude desktop names in its version file stays, with the
    /// newest other; an unreadable file keeps them all.
    #[test]
    fn a_version_named_in_a_file_stays() {
        let (_dir, home) = version_home();
        let vm = home.join("Library/Application Support/Claude/claude-code-vm");
        for (version, age) in [("2.0.1", 9), ("2.0.2", 5), ("2.0.3", 1)] {
            fs::create_dir_all(vm.join(version)).unwrap();
            aged(&vm.join(version), age);
        }
        let rule = rule("claude-desktop-old-versions").unwrap();
        let roots = RuleRoots::new(home.clone(), false);
        assert!(roots.roots(&rule).is_empty());
        fs::write(vm.join(".sdk-version"), "2.0.1\n").unwrap();
        assert_eq!(names(roots.roots(&rule)), vec!["2.0.2"]);
        fs::write(vm.join(".sdk-version"), "../2.0.1\n").unwrap();
        assert!(roots.roots(&rule).is_empty());
    }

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
