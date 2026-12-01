use crate::artifact::{Artifact, ArtifactBuilder};
use crate::date::Date;
use crate::models::Risk;
use crate::plist_reader;
use crate::process_runner;
use crate::system_registry::SystemRegistry;
use plist::Dictionary;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Naming {
    BundleID,
    GroupContainer,
    Name,
    CrashReport,
    BundleInside,
    LaunchItem,
    HelperTool,
}

#[derive(Clone, Debug)]
pub struct LeftoverLocation {
    pub title: &'static str,
    pub relative: &'static str,
    pub naming: &'static [Naming],
    pub autoselect: bool,
}

/// Everything that can name an app's files on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppIdentity {
    /// Main bundle ID first, then IDs of embedded helpers, XPC services,
    /// login items, extensions and nested apps.
    pub bundle_ids: Vec<String>,
    /// Display name, bundle name and executable name (deduplicated).
    pub names: Vec<String>,
    pub executable: Option<String>,
    pub team_id: Option<String>,
}

impl AppIdentity {
    pub fn main_id(&self) -> Option<&str> {
        self.bundle_ids.first().map(|id| id.as_str())
    }

    pub fn read(app_path: &str, name: &str, bundle_id: Option<&str>) -> AppIdentity {
        let app = Path::new(app_path);
        let info = plist_reader::dictionary(&app.join("Contents/Info.plist")).unwrap_or_default();
        let main = bundle_id
            .map(|value| value.to_string())
            .or_else(|| plist_reader::string("CFBundleIdentifier", &info));
        let executable = plist_reader::string("CFBundleExecutable", &info);

        let mut ids: Vec<String> = Vec::new();
        let mut add_id = |value: Option<String>| {
            if let Some(value) = value {
                if value.split('.').count() >= 2
                    && !ids
                        .iter()
                        .any(|existing| existing.eq_ignore_ascii_case(&value))
                {
                    ids.push(value);
                }
            }
        };
        add_id(main);
        for nested in nested_bundle_ids(app) {
            add_id(Some(nested));
        }

        let mut names: Vec<String> = Vec::new();
        let mut add_name = |value: Option<String>| {
            let Some(value) = value else { return };
            let trimmed = value.trim_matches(|ch| ch == ' ' || ch == '\t');
            let count = trimmed.chars().count();
            if count >= 3
                && !GENERIC_NAMES.contains(&trimmed.to_lowercase().as_str())
                && !names
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(trimmed))
            {
                names.push(trimmed.to_string());
            }
        };
        add_name(Some(name.to_string()));
        add_name(plist_reader::string("CFBundleName", &info));
        add_name(plist_reader::string("CFBundleDisplayName", &info));
        add_name(executable.clone());
        add_name(Some(name.replace(' ', "")));

        AppIdentity {
            bundle_ids: ids,
            names,
            executable,
            team_id: team_identifier(app_path),
        }
    }

    pub fn nested_bundle_ids(app: &Path) -> Vec<String> {
        nested_bundle_ids(app)
    }
}

/// Names too generic to match a folder by name alone.
const GENERIC_NAMES: [&str; 27] = [
    "app",
    "apps",
    "application",
    "helper",
    "updater",
    "update",
    "agent",
    "launcher",
    "setup",
    "installer",
    "uninstaller",
    "google",
    "microsoft",
    "adobe",
    "apple",
    "mozilla",
    "jetbrains",
    "default",
    "data",
    "cache",
    "caches",
    "logs",
    "temp",
    "tmp",
    "common",
    "shared",
    "electron",
];

const NESTED_FOLDERS: [&str; 9] = [
    "Library/LoginItems",
    "XPCServices",
    "PlugIns",
    "Helpers",
    "Library/LaunchServices",
    "Library/SystemExtensions",
    "Extensions",
    "MacOS",
    "Frameworks",
];

pub fn nested_bundle_ids(app: &Path) -> Vec<String> {
    let contents = app.join("Contents");
    let mut out: Vec<String> = Vec::new();
    for folder in NESTED_FOLDERS {
        let dir = contents.join(folder);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let entry_path = entry.path();
            let extension = entry_path
                .extension()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let accepted = ["app", "xpc", "appex", "systemextension", "bundle"]
                .contains(&extension.as_str())
                || (folder == "Frameworks" && extension == "app");
            if !accepted {
                continue;
            }
            let plist = entry_path.join("Contents/Info.plist");
            if let Some(id) = plist_reader::string(
                "CFBundleIdentifier",
                &plist_reader::dictionary(&plist).unwrap_or_default(),
            ) {
                out.push(id);
            }
        }
    }

    if let Ok(frameworks) = fs::read_dir(contents.join("Frameworks")) {
        for entry in frameworks.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".app") {
                continue;
            }
            let plist = contents.join(format!("Frameworks/{}/Contents/Info.plist", name));
            if let Some(id) = plist_reader::string(
                "CFBundleIdentifier",
                &plist_reader::dictionary(&plist).unwrap_or_default(),
            ) {
                out.push(id);
            }
        }
    }
    out
}

/// Team identifier from the code signature, if the app is signed by a developer.
pub fn team_identifier(path: &str) -> Option<String> {
    let result = process_runner::run(
        "/usr/bin/codesign",
        &[
            "-dv".to_string(),
            "--verbose=4".to_string(),
            path.to_string(),
        ],
        Duration::from_secs(10),
    );
    for line in result.stderr.lines().chain(result.stdout.lines()) {
        if let Some(value) = line.strip_prefix("TeamIdentifier=") {
            let team = value.trim();
            if team.chars().count() == 10 {
                return Some(team.to_string());
            }
        }
    }
    None
}

pub fn user_locations() -> Vec<LeftoverLocation> {
    vec![
        LeftoverLocation {
            title: "Application Support",
            relative: "Library/Application Support",
            naming: &[Naming::BundleID, Naming::Name],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Caches",
            relative: "Library/Caches",
            naming: &[Naming::BundleID, Naming::Name],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Preferences",
            relative: "Library/Preferences",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Preferences (ByHost)",
            relative: "Library/Preferences/ByHost",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Saved state",
            relative: "Library/Saved Application State",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Sandbox container",
            relative: "Library/Containers",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Group container",
            relative: "Library/Group Containers",
            naming: &[Naming::GroupContainer],
            autoselect: false,
        },
        LeftoverLocation {
            title: "Application scripts",
            relative: "Library/Application Scripts",
            naming: &[Naming::GroupContainer],
            autoselect: true,
        },
        LeftoverLocation {
            title: "HTTP storage",
            relative: "Library/HTTPStorages",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "WebKit data",
            relative: "Library/WebKit",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Cookies",
            relative: "Library/Cookies",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Logs",
            relative: "Library/Logs",
            naming: &[Naming::BundleID, Naming::Name],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Crash reports",
            relative: "Library/Logs/DiagnosticReports",
            naming: &[Naming::CrashReport],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Crash reporter",
            relative: "Library/Application Support/CrashReporter",
            naming: &[Naming::CrashReport],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Recent documents list",
            relative: "Library/Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Internet plug-in",
            relative: "Library/Internet Plug-Ins",
            naming: &[Naming::BundleInside],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Preference pane",
            relative: "Library/PreferencePanes",
            naming: &[Naming::BundleInside],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Quick Look plug-in",
            relative: "Library/QuickLook",
            naming: &[Naming::BundleInside],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Spotlight importer",
            relative: "Library/Spotlight",
            naming: &[Naming::BundleInside],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Service",
            relative: "Library/Services",
            naming: &[Naming::BundleInside],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Screen saver",
            relative: "Library/Screen Savers",
            naming: &[Naming::BundleInside],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Autosave",
            relative: "Library/Autosave Information",
            naming: &[Naming::BundleID],
            autoselect: false,
        },
        LeftoverLocation {
            title: "Cached updates (Sparkle)",
            relative: "Library/Caches/org.sparkle-project.Sparkle",
            naming: &[Naming::BundleID],
            autoselect: true,
        },
    ]
}

pub fn system_locations() -> Vec<LeftoverLocation> {
    vec![
        LeftoverLocation {
            title: "System Application Support",
            relative: "/Library/Application Support",
            naming: &[Naming::BundleID],
            autoselect: false,
        },
        LeftoverLocation {
            title: "System Caches",
            relative: "/Library/Caches",
            naming: &[Naming::BundleID],
            autoselect: false,
        },
        LeftoverLocation {
            title: "System Preferences",
            relative: "/Library/Preferences",
            naming: &[Naming::BundleID],
            autoselect: false,
        },
        LeftoverLocation {
            title: "System Logs",
            relative: "/Library/Logs",
            naming: &[Naming::BundleID],
            autoselect: false,
        },
        LeftoverLocation {
            title: "Launch agent",
            relative: "Library/LaunchAgents",
            naming: &[Naming::LaunchItem],
            autoselect: true,
        },
        LeftoverLocation {
            title: "Launch agent (all users)",
            relative: "/Library/LaunchAgents",
            naming: &[Naming::LaunchItem],
            autoselect: false,
        },
        LeftoverLocation {
            title: "Launch daemon",
            relative: "/Library/LaunchDaemons",
            naming: &[Naming::LaunchItem],
            autoselect: false,
        },
        LeftoverLocation {
            title: "Privileged helper",
            relative: "/Library/PrivilegedHelperTools",
            naming: &[Naming::HelperTool],
            autoselect: false,
        },
    ]
}

fn directory(location: &LeftoverLocation, home: &Path) -> PathBuf {
    if location.relative.starts_with('/') {
        PathBuf::from(location.relative)
    } else {
        home.join(location.relative)
    }
}

/// Programs a launchd plist would run.
pub fn launch_programs(plist: &Dictionary) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(program) = plist_reader::string("Program", plist) {
        out.push(program);
    }
    if let Some(first) = plist_reader::strings("ProgramArguments", plist)
        .into_iter()
        .next()
    {
        out.push(first);
    }
    out.into_iter()
        .filter(|program| program.starts_with('/'))
        .collect()
}

const SUFFIXES: [&str; 9] = [
    ".plist",
    ".savedState",
    ".binarycookies",
    ".sfl4",
    ".sfl3",
    ".sfl2",
    ".sfl",
    ".lockfile",
    ".log",
];

pub fn stem(name: &str) -> String {
    for suffix in SUFFIXES {
        if let Some(value) = name.strip_suffix(suffix) {
            return value.to_string();
        }
    }
    name.to_string()
}

fn is_team_prefix(value: &str) -> bool {
    value.chars().count() == 10
        && value
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
}

/// Strips `group.` and `<TEAMID>.` prefixes.
pub fn group_stem(name: &str) -> (String, Option<String>) {
    let mut value = stem(name);
    if let Some(rest) = value.strip_prefix("group.") {
        value = rest.to_string();
    }
    let parts: Vec<&str> = value.splitn(2, '.').collect();
    if parts.len() == 2 && is_team_prefix(parts[0]) {
        return (parts[1].to_string(), Some(parts[0].to_string()));
    }
    (value, None)
}

/// Does `candidate` (an entry stem) belong to `id`? Exact or `id.<more>`.
pub fn belongs(candidate: &str, id: &str) -> bool {
    let candidate = candidate.to_lowercase();
    let id = id.to_lowercase();
    candidate == id || candidate.starts_with(&format!("{}.", id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relation {
    Exact,
    Longer,
}

pub fn relation(candidate: &str, id: &str) -> Option<Relation> {
    let candidate = candidate.to_lowercase();
    let id = id.to_lowercase();
    if candidate == id {
        return Some(Relation::Exact);
    }
    if candidate.starts_with(&format!("{}.", id)) {
        return Some(Relation::Longer);
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchReason {
    BundleID,
    HelperID,
    Name,
    CrashReport,
    Plugin,
}

impl MatchReason {
    pub fn text(self) -> &'static str {
        match self {
            MatchReason::BundleID => "named after its bundle ID",
            MatchReason::HelperID => "named after an embedded helper or extension",
            MatchReason::Name => "named after the app",
            MatchReason::CrashReport => "crash or hang report",
            MatchReason::Plugin => "plug-in installed by the app",
        }
    }
}

/// Every user-library leftover of an app, used by uninstall and reset.
pub fn find(
    identity: &AppIdentity,
    app_name: &str,
    home: &Path,
    is_other_app: Option<&dyn Fn(&str) -> bool>,
) -> Vec<Artifact> {
    let registered = |id: &str| match is_other_app {
        Some(callback) => callback(id),
        None => SystemRegistry::shared().is_registered_app(id),
    };
    let mut out: Vec<Artifact> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for location in user_locations() {
        let dir = home.join(location.relative);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Some(reason) = match_entry(&name, &dir, &location, identity, &registered) else {
                continue;
            };
            let path = dir.join(&name);
            let path_text = path.to_string_lossy().into_owned();
            if !seen.insert(path_text.clone()) {
                continue;
            }
            let auto = location.autoselect && reason != MatchReason::Name;
            if let Some(artifact) = ArtifactBuilder::make(
                &path_text,
                &dir.to_string_lossy(),
                location.title,
                &format!("{} · {}", app_name, reason.text()),
                Risk::Caution,
                auto,
            ) {
                out.push(artifact);
            }
        }
    }
    remove_nested(out)
}

/// Drops items that sit inside another item of the same list.
pub fn remove_nested(items: Vec<Artifact>) -> Vec<Artifact> {
    let paths: HashSet<String> = items.iter().map(|item| item.path.clone()).collect();
    items
        .into_iter()
        .filter(|item| {
            let mut current = PathBuf::from(&item.path);
            while let Some(parent) = current.parent() {
                let text = parent.to_string_lossy();
                if text.len() <= 1 {
                    break;
                }
                if paths.contains(text.as_ref()) {
                    return false;
                }
                current = parent.to_path_buf();
            }
            true
        })
        .collect()
}

fn id_reason(
    stem_value: &str,
    identity: &AppIdentity,
    is_other_app: &dyn Fn(&str) -> bool,
) -> Option<MatchReason> {
    let mut best: Option<MatchReason> = None;
    for (index, id) in identity.bundle_ids.iter().enumerate() {
        let Some(rel) = relation(stem_value, id) else {
            continue;
        };
        let reason = if index == 0 {
            MatchReason::BundleID
        } else {
            MatchReason::HelperID
        };
        if rel == Relation::Exact {
            return Some(reason);
        }
        if best.is_none()
            || (best == Some(MatchReason::HelperID) && reason == MatchReason::BundleID)
        {
            best = Some(reason);
        }
    }
    let best = best?;
    // The longest prefix that is a registered app of its own wins.
    let own: HashSet<String> = identity
        .bundle_ids
        .iter()
        .map(|id| id.to_lowercase())
        .collect();
    let mut components: Vec<&str> = stem_value.split('.').collect();
    while components.len() > 2 {
        let candidate = components.join(".");
        if own.contains(&candidate.to_lowercase()) {
            break;
        }
        if is_other_app(&candidate) {
            return None;
        }
        components.pop();
    }
    Some(best)
}

fn match_entry(
    entry: &str,
    dir: &Path,
    location: &LeftoverLocation,
    identity: &AppIdentity,
    is_other_app: &dyn Fn(&str) -> bool,
) -> Option<MatchReason> {
    if entry.starts_with('.') {
        return None;
    }
    for naming in location.naming {
        match naming {
            Naming::BundleID | Naming::GroupContainer => {
                let value = if *naming == Naming::GroupContainer {
                    group_stem(entry).0
                } else {
                    stem(entry)
                };
                if let Some(reason) = id_reason(&value, identity, is_other_app) {
                    return Some(reason);
                }
            }
            Naming::Name => {
                if identity
                    .names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(entry))
                {
                    return Some(MatchReason::Name);
                }
            }
            Naming::CrashReport => {
                let Some(executable) = &identity.executable else {
                    continue;
                };
                if executable.chars().count() < 3 {
                    continue;
                }
                let lower = entry.to_lowercase();
                let executable = executable.to_lowercase();
                let extension = Path::new(entry)
                    .extension()
                    .map(|value| value.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let is_report = [
                    "ips",
                    "crash",
                    "diag",
                    "spin",
                    "hang",
                    "plist",
                    "cpu_resource",
                ]
                .contains(&extension.as_str());
                if is_report
                    && (lower.starts_with(&format!("{}_", executable))
                        || lower.starts_with(&format!("{}-", executable))
                        || lower.starts_with(&format!("{}.", executable)))
                {
                    return Some(MatchReason::CrashReport);
                }
            }
            Naming::BundleInside => {
                let plist = dir.join(entry).join("Contents/Info.plist");
                if let Some(id) = plist_reader::string(
                    "CFBundleIdentifier",
                    &plist_reader::dictionary(&plist).unwrap_or_default(),
                ) {
                    if identity
                        .bundle_ids
                        .iter()
                        .any(|bundle_id| belongs(&id, bundle_id))
                    {
                        return Some(MatchReason::Plugin);
                    }
                }
            }
            Naming::LaunchItem | Naming::HelperTool => continue,
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Confidence {
    Low = 0,
    Medium = 1,
    High = 2,
}

impl Confidence {
    pub fn title(self) -> &'static str {
        match self {
            Confidence::High => "High",
            Confidence::Medium => "Medium",
            Confidence::Low => "Low",
        }
    }
}

/// A group of leftovers that belongs to one app that is no longer installed.
#[derive(Clone, Debug)]
pub struct LeftoverGroup {
    pub app_id: String,
    pub display_name: String,
    pub items: Vec<Artifact>,
    pub confidence: Confidence,
    pub reasons: Vec<String>,
    pub vendor_installed: bool,
    pub trashed_app: Option<String>,
}

impl LeftoverGroup {
    pub fn id(&self) -> &str {
        &self.app_id
    }

    pub fn bytes(&self) -> i64 {
        self.items.iter().map(|item| item.bytes).sum()
    }

    pub fn files(&self) -> i64 {
        self.items.iter().map(|item| item.files).sum()
    }

    pub fn newest(&self) -> Option<Date> {
        self.items.iter().filter_map(|item| item.modified).max()
    }

    pub fn locations(&self) -> Vec<String> {
        let unique: BTreeSet<String> = self.items.iter().map(|item| item.group.clone()).collect();
        unique.into_iter().collect()
    }
}

struct Entry {
    path: String,
    root: String,
    title: &'static str,
    broken: bool,
}

/// Finds leftovers whose owning app is no longer installed, grouped per app.
pub fn orphans(
    installed_ids: &HashSet<String>,
    is_installed: Option<&dyn Fn(&str) -> bool>,
    include_system: bool,
    home: &Path,
    now: Date,
) -> Vec<LeftoverGroup> {
    let registered = |id: &str| match is_installed {
        Some(callback) => callback(id),
        None => SystemRegistry::shared().is_registered_app(id),
    };
    let known: HashSet<String> = installed_ids.iter().map(|id| id.to_lowercase()).collect();
    let labels: HashSet<String> = SystemRegistry::shared()
        .live_launch_labels(home)
        .into_iter()
        .map(|label| label.to_lowercase())
        .collect();
    let os_vendors = SystemRegistry::shared().os_namespaces();
    let known_vendors: HashSet<String> = known
        .iter()
        .map(|id| vendor(id))
        .filter(|vendor_name| !SHARED_NAMESPACES.contains(&vendor_name.as_str()))
        .collect();
    let trashed = trashed_apps(home);

    let owned_by_installed = |id: &str| -> bool {
        let lower = id.to_lowercase();
        if known.contains(&lower) {
            return true;
        }
        if os_vendors.contains(&vendor(id)) {
            return true;
        }
        if known.iter().any(|known| {
            lower.starts_with(&format!("{}.", known)) || known.starts_with(&format!("{}.", lower))
        }) {
            return true;
        }
        if labels.contains(&lower)
            || labels
                .iter()
                .any(|label| label.starts_with(&format!("{}.", lower)))
        {
            return true;
        }
        // `com.vendor.app.helper` data is owned if `com.vendor.app` is registered.
        let mut components: Vec<&str> = id.split('.').collect();
        while components.len() >= 2 {
            if registered(&components.join(".")) {
                return true;
            }
            components.pop();
            if components.len() == 2 {
                break;
            }
        }
        false
    };

    let mut daemon_programs: HashSet<String> = HashSet::new();
    for dir in ["/Library/LaunchDaemons", "/Library/LaunchAgents"] {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".plist") {
                continue;
            }
            let plist =
                plist_reader::dictionary(&PathBuf::from(dir).join(&name)).unwrap_or_default();
            daemon_programs.extend(launch_programs(&plist));
        }
    }

    let mut by_id: HashMap<String, Vec<Entry>> = HashMap::new();
    let mut locations = user_locations();
    if include_system {
        locations.extend(system_locations());
    }
    for location in &locations {
        let dir = directory(location, home);
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = dir.join(&name);
            let path_text = path.to_string_lossy().into_owned();
            if location.naming.contains(&Naming::LaunchItem) {
                if !name.ends_with(".plist") {
                    continue;
                }
                let plist = plist_reader::dictionary(&path).unwrap_or_default();
                let programs = launch_programs(&plist);
                // Only a launch item whose program is gone is a leftover.
                if programs.is_empty() || programs.iter().any(|program| Path::new(program).exists())
                {
                    continue;
                }
                let label = plist_reader::string("Label", &plist).unwrap_or_else(|| stem(&name));
                let Some(id) = candidate_id(&label, location) else {
                    continue;
                };
                if owned_by_installed(&id) {
                    continue;
                }
                by_id.entry(id.to_lowercase()).or_default().push(Entry {
                    path: path_text,
                    root: dir.to_string_lossy().into_owned(),
                    title: location.title,
                    broken: true,
                });
            } else if location.naming.contains(&Naming::HelperTool) {
                if daemon_programs.contains(&path_text) {
                    continue;
                }
                let Some(id) = candidate_id(&name, location) else {
                    continue;
                };
                if owned_by_installed(&id) {
                    continue;
                }
                by_id.entry(id.to_lowercase()).or_default().push(Entry {
                    path: path_text,
                    root: dir.to_string_lossy().into_owned(),
                    title: location.title,
                    broken: true,
                });
            } else if location
                .naming
                .iter()
                .any(|naming| *naming == Naming::BundleID || *naming == Naming::GroupContainer)
            {
                let raw = if location.naming.contains(&Naming::GroupContainer) {
                    group_stem(&name).0
                } else {
                    stem(&name)
                };
                let Some(id) = candidate_id(&raw, location) else {
                    continue;
                };
                if owned_by_installed(&id) {
                    continue;
                }
                by_id.entry(id.to_lowercase()).or_default().push(Entry {
                    path: path_text,
                    root: dir.to_string_lossy().into_owned(),
                    title: location.title,
                    broken: false,
                });
            }
        }
    }

    // Fold helper IDs (`com.foo.app.helper`) into their parent (`com.foo.app`).
    let mut sorted_ids: Vec<String> = by_id.keys().cloned().collect();
    sorted_ids.sort_by_key(|id| id.chars().count());
    let mut parent: HashMap<String, String> = HashMap::new();
    for id in &sorted_ids {
        if let Some(root) = sorted_ids.iter().find(|candidate| {
            *candidate != id
                && id.starts_with(&format!("{}.", candidate))
                && !parent.contains_key(*candidate)
        }) {
            parent.insert(id.clone(), root.clone());
        }
    }

    let mut merged: HashMap<String, Vec<Entry>> = HashMap::new();
    for (id, entries) in by_id {
        let key = parent.get(&id).cloned().unwrap_or_else(|| id.clone());
        merged.entry(key).or_default().extend(entries);
    }

    let strong: [&str; 4] = [
        "Sandbox container",
        "Application Support",
        "Saved state",
        "Preferences",
    ];
    let mut groups: Vec<LeftoverGroup> = Vec::new();

    for (id, entries) in merged {
        let mut seen: HashSet<String> = HashSet::new();
        let built: Vec<Artifact> = entries
            .iter()
            .filter_map(|entry| {
                if !seen.insert(entry.path.clone()) {
                    return None;
                }
                ArtifactBuilder::make(
                    &entry.path,
                    &entry.root,
                    entry.title,
                    &id,
                    Risk::Caution,
                    true,
                )
            })
            .collect();
        let items = remove_nested(built);
        if items.is_empty() {
            continue;
        }
        let broken = entries.iter().filter(|entry| entry.broken).count();
        let system = items
            .iter()
            .filter(|item| item.path.starts_with("/Library/"))
            .count();
        let trashed_app = trashed.get(&id).cloned();
        let vendor_installed = known_vendors.contains(&vendor(&id));
        let distinct: BTreeSet<String> = items.iter().map(|item| item.group.clone()).collect();
        let newest = items.iter().filter_map(|item| item.modified).max();
        let idle_days = newest.map(|newest| now.days_since(newest));

        let mut reasons: Vec<String> = Vec::new();
        let mut score: i64 = 0;
        if let Some(trashed) = &trashed_app {
            reasons.push(format!(
                "The app is in the Trash ({})",
                last_path_component(trashed.as_str())
            ));
            score += 3;
        }
        let locations_text: Vec<String> = distinct.iter().cloned().collect();
        reasons.push(format!(
            "Found in {} location{}: {}",
            distinct.len(),
            if distinct.len() == 1 { "" } else { "s" },
            locations_text.join(", ")
        ));
        if distinct.len() >= 2 {
            score += 1;
        }
        if strong.iter().any(|value| distinct.contains(*value)) {
            score += 1;
        }
        if let Some(idle_days) = idle_days {
            reasons.push(if idle_days == 0 {
                "Modified today".to_string()
            } else {
                format!(
                    "Not modified for {} day{}",
                    idle_days,
                    if idle_days == 1 { "" } else { "s" }
                )
            });
            if idle_days >= 30 {
                score += 1;
            }
            if idle_days < 2 {
                score -= 2;
            }
        }
        if broken > 0 {
            reasons.push(format!(
                "{} launch item{} or helper tool{} point at a program that no longer exists",
                broken,
                if broken == 1 { "" } else { "s" },
                if broken == 1 { "" } else { "s" }
            ));
            score += 2;
        }
        if system > 0 {
            reasons.push(format!(
                "{} item{} in /Library and may need administrator rights to remove",
                system,
                if system == 1 { " is" } else { "s are" }
            ));
        }
        if vendor_installed {
            reasons.push(format!(
                "Another app from {} is installed and may share this data",
                vendor(&id)
            ));
            score -= 2;
        }
        let confidence = if score >= 3 {
            Confidence::High
        } else if score >= 1 {
            Confidence::Medium
        } else {
            Confidence::Low
        };
        let mut sorted_items = items;
        sorted_items.sort_by(|lhs, rhs| {
            rhs.bytes
                .cmp(&lhs.bytes)
                .then_with(|| lhs.path.cmp(&rhs.path))
        });
        groups.push(LeftoverGroup {
            display_name: display_name(&id, trashed_app.as_deref(), &sorted_items),
            app_id: id,
            items: sorted_items,
            confidence,
            reasons,
            vendor_installed,
            trashed_app,
        });
    }

    groups.sort_by(|lhs, rhs| {
        rhs.confidence
            .cmp(&lhs.confidence)
            .then_with(|| rhs.bytes().cmp(&lhs.bytes()))
            .then_with(|| lhs.app_id.cmp(&rhs.app_id))
    });
    groups
}

fn last_path_component(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string())
}

const FILE_WORDS: [&str; 23] = [
    "log", "logs", "gz", "bz2", "xz", "zip", "txt", "tmp", "temp", "bak", "old", "json", "db",
    "sqlite", "lock", "pid", "plist", "csv", "out", "err", "crash", "ips", "dat",
];

const BLOCKED_PREFIXES: [&str; 8] = [
    "com.apple.",
    "apple.",
    "systemgroup.",
    "group.com.apple.",
    "org.sparkle-project.",
    "com.crashlytics",
    "io.fabric.",
    "maclean",
];

/// A bundle-ID-shaped name, excluding Apple and MacLean's own data.
pub fn candidate_id(raw: &str, location: &LeftoverLocation) -> Option<String> {
    let components: Vec<&str> = raw.split('.').collect();
    let minimum = if location.relative.ends_with("Containers") {
        2
    } else {
        3
    };
    if components.len() < minimum || components.iter().any(|component| component.is_empty()) {
        return None;
    }
    let first = components.first()?.chars().next()?;
    if !first.is_alphabetic() {
        return None;
    }
    if !raw
        .chars()
        .all(|ch| ch.is_alphanumeric() || ch == '-' || ch == '_' || ch == '.')
    {
        return None;
    }
    let lower = raw.to_lowercase();
    if BLOCKED_PREFIXES
        .iter()
        .any(|prefix| lower.starts_with(prefix))
        || lower.contains("maclean")
    {
        return None;
    }
    // Bare reverse-DNS vendor folders (com.google, org.mozilla) are shared.
    if components.len() == 2 && !location.relative.ends_with("Containers") {
        return None;
    }
    if components
        .last()
        .map(|component| component.chars().all(|ch| ch.is_ascii_digit()))
        .unwrap_or(false)
    {
        return None;
    }
    // Rotated logs, backups and data files (`tool.log.1.gz`) are not IDs.
    if components.iter().skip(1).any(|component| {
        FILE_WORDS.contains(&component.to_lowercase().as_str())
            || component.chars().all(|ch| ch.is_ascii_digit())
    }) {
        return None;
    }
    Some(raw.to_string())
}

/// Bundle IDs of every app bundle on this Mac (and their embedded helpers).
pub fn installed_bundle_ids(home: &Path, use_spotlight: bool) -> HashSet<String> {
    let mut bundles: HashSet<String> = HashSet::new();
    for root in SystemRegistry::application_roots(home) {
        let depth = if root.ends_with("Application Support") {
            4
        } else {
            3
        };
        walk_apps(Path::new(&root), depth, &mut bundles);
    }
    if use_spotlight {
        let result = process_runner::run(
            "/usr/bin/mdfind",
            &["kMDItemContentType == 'com.apple.application-bundle'".to_string()],
            // Mole bounds finding installed apps for leftovers with this limit.
            crate::timeouts::disk_verify(Duration::from_secs(30)),
        );
        if result.status == 0 {
            for line in result.stdout.split('\n') {
                if !line.is_empty() && !line.contains("/.Trash/") {
                    bundles.insert(line.to_string());
                }
            }
        }
    }

    let mut ids: HashSet<String> = HashSet::new();
    for path in bundles.iter().filter(|path| !path.contains("/.Trash/")) {
        let url = PathBuf::from(path);
        for id in bundle_ids_of_app(&url) {
            ids.insert(id);
        }
        ids.extend(nested_bundle_ids(&url));
    }
    ids
}

/// Bundle IDs of a Mac app or an iOS app run through a wrapper.
pub fn bundle_ids_of_app(app: &Path) -> Vec<String> {
    let mut plists = vec![app.join("Contents/Info.plist"), app.join("Info.plist")];
    let wrapper = app.join("Wrapper");
    if let Ok(entries) = fs::read_dir(&wrapper) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".app") {
                plists.push(wrapper.join(&name).join("Info.plist"));
            }
        }
    }
    plists
        .iter()
        .filter_map(|plist| {
            plist_reader::string(
                "CFBundleIdentifier",
                &plist_reader::dictionary(plist).unwrap_or_default(),
            )
        })
        .collect()
}

fn walk_apps(dir: &Path, depth: i64, bundles: &mut HashSet<String>) {
    if depth <= 0 {
        return;
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let url = dir.join(&name);
        if name.ends_with(".app") {
            bundles.insert(url.to_string_lossy().into_owned());
        } else {
            let metadata = match fs::symlink_metadata(&url) {
                Ok(metadata) => metadata,
                Err(_) => continue,
            };
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                continue;
            }
            let extension = url
                .extension()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            if [
                "bundle",
                "framework",
                "plugin",
                "appex",
                "xpc",
                "photoslibrary",
                "musiclibrary",
            ]
            .contains(&extension.as_str())
            {
                continue;
            }
            walk_apps(&url, depth - 1, bundles);
        }
    }
}

/// Reverse-DNS prefixes used by many unrelated developers.
const SHARED_NAMESPACES: [&str; 26] = [
    "com.github",
    "io.github",
    "com.gitlab",
    "io.gitlab",
    "org.github",
    "com.electron",
    "org.electron",
    "com.electronjs",
    "com.example",
    "com.company",
    "com.yourcompany",
    "org.example",
    "com.tauri",
    "dev.tauri",
    "com.flutter",
    "io.flutter",
    "org.qt-project",
    "com.unity3d",
    "com.unity",
    "org.python",
    "org.webkit",
    "com.apple",
    "local.oa",
    "com.mycompany",
    "com.facebook.react",
    "org.chromium",
];

pub fn vendor(id: &str) -> String {
    id.to_lowercase()
        .split('.')
        .take(2)
        .collect::<Vec<&str>>()
        .join(".")
}

/// Apps sitting in the Trash, by lowercased bundle ID.
pub fn trashed_apps(home: &Path) -> HashMap<String, String> {
    let trash = home.join(".Trash");
    let mut out: HashMap<String, String> = HashMap::new();
    let entries = match fs::read_dir(&trash) {
        Ok(entries) => entries,
        Err(_) => return out,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".app") {
            continue;
        }
        let path = trash.join(&name);
        for id in bundle_ids_of_app(&path) {
            out.insert(id.to_lowercase(), path.to_string_lossy().into_owned());
        }
    }
    out
}

pub fn display_name(id: &str, trashed_app: Option<&str>, items: &[Artifact]) -> String {
    if let Some(trashed) = trashed_app {
        let name = last_path_component(trashed);
        return strip_extension(&name).to_string();
    }
    // Sandbox containers record the app's display name.
    for item in items
        .iter()
        .filter(|item| item.group == "Sandbox container")
    {
        let meta = Path::new(&item.path).join(".com.apple.containermanagerd.metadata.plist");
        if let Some(dict) = plist_reader::dictionary(&meta) {
            if let Some(inner) = plist_reader::nested_dictionary("MCMMetadataInfo", &dict) {
                let name = plist_reader::string("CFBundleDisplayName", &inner)
                    .or_else(|| plist_reader::string("CFBundleName", &inner));
                if let Some(name) = name {
                    if !name.is_empty() {
                        return name;
                    }
                }
            }
        }
    }
    // Preferences often record the app's name.
    for item in items.iter().filter(|item| item.group == "Preferences") {
        if let Some(dict) = plist_reader::dictionary(Path::new(&item.path)) {
            let name = ["CFBundleName", "AppName", "ApplicationName"]
                .iter()
                .find_map(|key| plist_reader::string(key, &dict));
            if let Some(name) = name {
                let count = name.chars().count();
                if (2..=40).contains(&count) {
                    return name;
                }
            }
        }
    }
    let components: Vec<&str> = id.split('.').collect();
    let generic: [&str; 18] = [
        "app",
        "desktop",
        "mac",
        "macos",
        "osx",
        "client",
        "application",
        "main",
        "electron",
        "ios",
        "global",
        "dev",
        "beta",
        "release",
        "stable",
        "helper",
        "launcher",
        "preview",
    ];
    let mut words: Vec<String> = Vec::new();
    if let Some(last) = components.last() {
        let mut index = components.len() - 1;
        // Skip generic tails: `com.figma.desktop` → Figma, `com.openai.chat` → Openai Chat.
        while index > 0 && generic.contains(&components[index].to_lowercase().as_str()) {
            index -= 1;
        }
        let mut core = components[index];
        if index > 0 && core.chars().count() <= 2 {
            core = components[index - 1];
        }
        words.push(core.to_string());
        if index != components.len() - 1 && !generic.contains(&last.to_lowercase().as_str()) {
            words.push(last.to_string());
        }
    }
    let spaced = words.join(" ").replace(['-', '_'], " ");
    let mut out = String::new();
    let mut previous: Option<char> = None;
    for (index, ch) in spaced.chars().enumerate() {
        if index > 0 && ch.is_uppercase() {
            if let Some(previous) = previous {
                if previous.is_lowercase() {
                    out.push(' ');
                }
            }
        }
        out.push(ch);
        previous = Some(ch);
    }
    let mut chars = out.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => out,
    }
}

fn strip_extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}
