//! Conditions a rule's entries must meet beyond their place: which sites a
//! service worker cache belongs to, whether a simulator is shut down, which
//! wallpaper is on screen, which app version is current. Each condition looks
//! at all the entries of one folder together, and is checked at the scan and
//! again just before anything is removed.
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    /// Service worker caches, two levels below `CacheStorage`: those of the
    /// web apps people work in (documents, code, design) stay.
    ServiceWorkerSites,
    /// Neat Download Manager: numbered download folders whose first segment
    /// has not changed for 30 days.
    StaleDownloadSegments,
    /// macOS's rendered wallpapers: all but the ones on screen, a week old,
    /// at most 50 at a time.
    OldWallpaperRenders,
    /// Autodesk Fusion builds older than the one its alias opens.
    OlderFusionBuilds,
    /// agent-browser's Chrome builds but the newest and any its settings name.
    UnusedAgentBrowsers,
    /// Mail's copies of attachments that nobody opened or saved beside.
    UntouchedMailCopies,
    /// A simulator's files, only while that simulator is shut down.
    ShutDownSimulator,
    /// An app's web engine caches, when its folder is a Chromium profile and
    /// the app does not keep secrets.
    ChromiumAppFolder,
    /// A shared app container's caches, unless it belongs to an app that
    /// keeps secrets or a Safari extension.
    GroupContainerCaches,
}

/// Sites whose service worker caches stay: their offline copies are work.
const PROTECTED_SITES: [&str; 18] = [
    "docs.google.com",
    "sheets.google.com",
    "slides.google.com",
    "drive.google.com",
    "mail.google.com",
    "github.com",
    "gitlab.com",
    "notion.so",
    "figma.com",
    "linear.app",
    "excalidraw.com",
    "codepen.io",
    "codesandbox.io",
    "replit.com",
    "stackblitz.com",
    "capcut.com",
    "photopea.com",
    "pixlr.com",
];

/// Apps whose folders hold secrets or money: password managers,
/// authenticators, wallets and end-to-end encrypted messengers. Matched in
/// lowercase against folder names and container ids.
const KEEPS_SECRETS: [&str; 30] = [
    "1password",
    "agilebits",
    "bitwarden",
    "lastpass",
    "dashlane",
    "keepassxc",
    "keepass",
    "enpass",
    "keeper",
    "nordpass",
    "proton pass",
    "me.proton.pass",
    "authy",
    "yubico",
    "ledger",
    "trezor",
    "exodus",
    "electrum",
    "metamask",
    "coinbase",
    "wasabi",
    "sparrow",
    "signal",
    "whispersystems",
    "telegram",
    "keepcoder",
    "whatsapp",
    "threema",
    "wire",
    "keychain",
];

fn keeps_secrets(name: &str) -> bool {
    let name = name.to_lowercase();
    KEEPS_SECRETS.iter().any(|word| name.contains(word))
}

impl Filter {
    /// Which of `candidates`, all found in `root`, may go.
    pub fn select(self, home: &Path, root: &Path, candidates: Vec<PathBuf>) -> Vec<PathBuf> {
        match self {
            // Only the cache folders: each origin's index stays with it.
            Filter::ServiceWorkerSites => candidates
                .into_iter()
                .filter(|candidate| fs::symlink_metadata(candidate).map_or(false, |meta| meta.is_dir()) && !protected_site(candidate))
                .collect(),
            Filter::StaleDownloadSegments => candidates.into_iter().filter(|candidate| stale_segments(candidate)).collect(),
            Filter::OldWallpaperRenders => old_wallpapers(root, candidates),
            Filter::OlderFusionBuilds => older_fusion(candidates),
            Filter::UnusedAgentBrowsers => unused_agent_browsers(home, candidates),
            Filter::UntouchedMailCopies => untouched_mail(root, candidates),
            Filter::ShutDownSimulator => {
                if simulator_shut_down(root) {
                    candidates
                } else {
                    Vec::new()
                }
            }
            Filter::ChromiumAppFolder => {
                // The app's own folder, directly in Application Support.
                let app = root
                    .ancestors()
                    .find(|folder| folder.parent().and_then(|parent| parent.file_name()).map_or(false, |name| name == "Application Support"))
                    .unwrap_or(root);
                let name = app.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let marked = CHROMIUM_MARKERS.iter().any(|marker| fs::symlink_metadata(app.join(marker)).map_or(false, |meta| meta.is_dir()));
                if marked && !keeps_secrets(&name) {
                    candidates
                } else {
                    Vec::new()
                }
            }
            Filter::GroupContainerCaches => {
                if group_container_allowed(home, root) {
                    candidates
                } else {
                    Vec::new()
                }
            }
        }
    }
}

/// Folders only a Chromium profile has.
const CHROMIUM_MARKERS: [&str; 7] = ["Code Cache", "GPUCache", "DawnCache", "GrShaderCache", "GraphiteDawnCache", "DawnGraphiteCache", "DawnWebGPUCache"];

/// The service worker cache `<CacheStorage>/<origin>/<cache>` of a protected
/// site: named after it, or its origin's index names it. An index that
/// cannot be read keeps it.
fn protected_site(cache: &Path) -> bool {
    let named = |text: &str| {
        let text = text.to_lowercase();
        PROTECTED_SITES.iter().any(|site| text.contains(site))
    };
    let origin = cache.parent().unwrap_or(cache);
    if named(&cache.to_string_lossy()) || named(&origin.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()) {
        return true;
    }
    match fs::read(origin.join("index.txt")) {
        Ok(bytes) => named(&String::from_utf8_lossy(&bytes)),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

fn older_than(meta: &fs::Metadata, age: Duration) -> bool {
    meta.modified().map_or(false, |time| time <= SystemTime::now() - age)
}

fn stale_segments(folder: &Path) -> bool {
    let name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    fs::symlink_metadata(folder.join("seg.x0")).map_or(false, |meta| meta.is_file() && older_than(&meta, Duration::from_secs(30 * 86_400)))
}

/// `<64 hex>-<width>-<height>-<n>-<hex>.bmp` -> (digest, width, height).
fn wallpaper_name(name: &str) -> Option<(String, String, String)> {
    let stem = name.strip_suffix(".bmp")?;
    let parts: Vec<&str> = stem.split('-').collect();
    let hex = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_hexdigit());
    let digits = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
    if parts.len() != 5 || parts[0].len() != 64 || !hex(parts[0]) || !digits(parts[1]) || !digits(parts[2]) || !digits(parts[3]) || !hex(parts[4]) {
        return None;
    }
    Some((parts[0].to_string(), parts[1].to_string(), parts[2].to_string()))
}

fn old_wallpapers(root: &Path, candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let suffix = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .and_then(|name| name.strip_prefix("extension-com.apple.wallpaper.extension.").map(str::to_string))
        .unwrap_or_default();
    if suffix.is_empty() || suffix.len() > 64 || !suffix.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.') {
        return Vec::new();
    }
    if candidates.len() > 20_000 {
        return Vec::new();
    }
    let uid = unsafe { libc::getuid() };
    let mut renders: Vec<(PathBuf, String, (String, String), SystemTime)> = Vec::new();
    for candidate in candidates {
        let name = candidate.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let Some((digest, width, height)) = wallpaper_name(&name) else { continue };
        let Ok(meta) = fs::symlink_metadata(&candidate) else { continue };
        if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 {
            continue;
        }
        let Ok(modified) = meta.modified() else { continue };
        renders.push((candidate, digest, (width, height), modified));
    }
    // On screen: the newest of each resolution, and the newest of all.
    let mut on_screen: HashSet<String> = HashSet::new();
    let mut newest: HashMap<(String, String), (SystemTime, String)> = HashMap::new();
    for (_, digest, size, modified) in &renders {
        let entry = newest.entry(size.clone()).or_insert((*modified, digest.clone()));
        if *modified > entry.0 {
            *entry = (*modified, digest.clone());
        }
    }
    on_screen.extend(newest.values().map(|(_, digest)| digest.clone()));
    if let Some((_, digest, _, _)) = renders.iter().max_by_key(|render| render.3) {
        on_screen.insert(digest.clone());
    }
    let week = SystemTime::now() - Duration::from_secs(7 * 86_400);
    let mut old: Vec<(PathBuf, SystemTime)> = renders
        .into_iter()
        .filter(|(_, digest, _, modified)| !on_screen.contains(digest) && *modified <= week)
        .map(|(path, _, _, modified)| (path, modified))
        .collect();
    old.sort_by_key(|(_, modified)| *modified);
    old.into_iter().take(50).map(|(path, _)| path).collect()
}

fn version_key(text: &str) -> Vec<u64> {
    text.split(|c: char| !c.is_ascii_digit()).filter(|part| !part.is_empty()).map(|part| part.parse().unwrap_or(0)).collect()
}

/// The CFBundleVersion of a Fusion build folder, when it is plainly one.
fn fusion_version(build: &Path) -> Option<Vec<u64>> {
    let name = build.file_name()?.to_string_lossy().into_owned();
    if name.len() != 40 || !name.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    if fs::symlink_metadata(build).ok()?.file_type().is_symlink() {
        return None;
    }
    let apps: Vec<(&str, &str)> = [("Autodesk Fusion.app", "Autodesk Fusion"), ("Autodesk Fusion 360.app", "Autodesk Fusion 360")]
        .into_iter()
        .filter(|(app, _)| build.join(app).is_dir())
        .collect();
    let [(app, executable)] = apps.as_slice() else { return None };
    let plist = crate::plist_reader::dictionary(&build.join(app).join("Contents/Info.plist"))?;
    if crate::plist_reader::string("CFBundleIdentifier", &plist).as_deref() != Some("com.autodesk.fusion360") {
        return None;
    }
    let version = crate::plist_reader::string("CFBundleVersion", &plist)?;
    if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return None;
    }
    build.join(app).join("Contents/MacOS").join(executable).is_file().then(|| version_key(&version))
}

fn older_fusion(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let Some(production) = candidates.first().and_then(|candidate| candidate.parent()).map(Path::to_path_buf) else { return Vec::new() };
    // Nothing on the way to the builds may be a link.
    if fs::canonicalize(&production).ok().as_deref() != Some(production.as_path()) {
        return Vec::new();
    }
    let current = ["Autodesk Fusion.app", "Autodesk Fusion 360.app"].iter().find_map(|alias| {
        let target = fs::read_link(production.join(alias)).ok()?;
        let target = if target.is_absolute() { target } else { production.join(target) };
        let build = fs::canonicalize(target).ok()?.parent()?.to_path_buf();
        fusion_version(&build)
    });
    let Some(current) = current else { return Vec::new() };
    candidates.into_iter().filter(|build| fusion_version(build).map_or(false, |version| version < current)).collect()
}

fn unused_agent_browsers(home: &Path, candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let builds: Vec<(PathBuf, Vec<u64>)> = candidates
        .into_iter()
        .filter_map(|build| {
            let name = build.file_name()?.to_string_lossy().into_owned();
            let version = name.strip_prefix("chrome-")?;
            if version.is_empty() || !version.chars().all(|c| c.is_ascii_digit() || c == '.') {
                return None;
            }
            if fs::symlink_metadata(&build).ok()?.file_type().is_symlink() {
                return None;
            }
            let app = "Google Chrome for Testing.app";
            let holds = [build.join(app), build.join("chrome-mac-arm64").join(app), build.join("chrome-mac-x64").join(app)].iter().any(|path| path.is_dir());
            holds.then(|| (build.clone(), version_key(version)))
        })
        .collect();
    if builds.len() < 2 {
        return Vec::new();
    }
    let config_path = home.join(".agent-browser/config.json");
    let config = match fs::read_to_string(&config_path) {
        Ok(text) => match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) => Some(value),
            // Settings that cannot be read may name any build.
            Err(_) => return Vec::new(),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return Vec::new(),
    };
    let mut strings: Vec<String> = Vec::new();
    fn collect(value: &serde_json::Value, out: &mut Vec<String>) {
        match value {
            serde_json::Value::String(text) => out.push(text.clone()),
            serde_json::Value::Array(items) => items.iter().for_each(|item| collect(item, out)),
            serde_json::Value::Object(map) => map.values().for_each(|item| collect(item, out)),
            _ => {}
        }
    }
    if let Some(config) = &config {
        collect(config, &mut strings);
    }
    if let Ok(path) = std::env::var("AGENT_BROWSER_EXECUTABLE_PATH") {
        strings.push(path);
    }
    let used: Vec<PathBuf> = strings.iter().filter(|text| text.starts_with('/')).filter_map(|path| fs::canonicalize(path).ok()).collect();
    let newest = builds.iter().max_by(|a, b| a.1.cmp(&b.1)).map(|(build, _)| build.clone());
    builds
        .into_iter()
        .filter(|(build, _)| {
            let name = build.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let resolved = fs::canonicalize(build).unwrap_or_else(|_| build.clone());
            Some(build) != newest.as_ref()
                && !strings.iter().any(|text| text.contains(&name))
                && !used.iter().any(|path| path.starts_with(&resolved))
        })
        .map(|(build, _)| build)
        .collect()
}

fn born(meta: &fs::Metadata) -> Option<SystemTime> {
    meta.created().ok()
}

fn within(a: SystemTime, b: SystemTime, seconds: u64) -> bool {
    let gap = a.duration_since(b).or_else(|_| b.duration_since(a)).unwrap_or(Duration::MAX);
    gap <= Duration::from_secs(seconds)
}

/// A Mail Downloads folder holds the copies of one message's attachments.
/// It may go when it is a month old and nothing in it was touched: every
/// file is as Mail wrote it, written with the folder, and nothing was saved
/// beside them.
fn untouched_mail(root: &Path, candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let (root_bytes, _) = {
        let size = crate::file_sizer::measure_within(root, Some(Duration::from_secs(20)));
        (size.bytes, size.files)
    };
    if root_bytes < 5 * 1024 * 1024 {
        return Vec::new();
    }
    let uid = unsafe { libc::getuid() };
    let month = SystemTime::now() - Duration::from_secs(30 * 86_400);
    candidates
        .into_iter()
        .filter(|folder| {
            let name = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let Ok(meta) = fs::symlink_metadata(folder) else { return false };
            if name.starts_with('.') || !meta.is_dir() {
                return false;
            }
            let (Some(folder_born), Ok(folder_changed)) = (born(&meta), meta.modified()) else { return false };
            if folder_born > month || !within(folder_changed, folder_born, 2) {
                return false;
            }
            let Ok(entries) = fs::read_dir(folder) else { return false };
            entries.flatten().all(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let Ok(meta) = fs::symlink_metadata(entry.path()) else { return false };
                let (Some(file_born), Ok(file_changed)) = (born(&meta), meta.modified()) else { return false };
                !name.starts_with('.')
                    && meta.is_file()
                    && meta.nlink() == 1
                    && meta.uid() == uid
                    && within(file_changed, file_born, 2)
                    && within(file_born, folder_born, 2)
            })
        })
        .collect()
}

/// Whether the simulator owning `path` (…/Devices/<udid>/…) is shut down
/// and not deleted, with no link between its folder and `path`.
fn simulator_shut_down(path: &Path) -> bool {
    let parts: Vec<_> = path.components().collect();
    let Some(at) = parts.iter().position(|part| part.as_os_str() == "Devices") else { return false };
    if at + 1 >= parts.len() {
        return false;
    }
    let device: PathBuf = parts[..at + 2].iter().collect();
    let mut walk = device.clone();
    for part in &parts[at + 2..] {
        walk.push(part);
        if fs::symlink_metadata(&walk).map_or(true, |meta| meta.file_type().is_symlink()) {
            return false;
        }
    }
    let Ok(plist::Value::Dictionary(info)) = plist::Value::from_file(device.join("device.plist")) else { return false };
    let state = info.get("state").and_then(|value| value.as_signed_integer().or_else(|| value.as_unsigned_integer().map(|n| n as i64)));
    let deleted = info.get("isDeleted").and_then(|value| value.as_boolean()).unwrap_or(false);
    state == Some(1) && !deleted
}

/// A group container's caches may go unless the app keeps secrets, or a
/// Safari extension uses it (clearing those relaunches Safari).
fn group_container_allowed(home: &Path, path: &Path) -> bool {
    let base = home.join("Library/Group Containers");
    let Ok(rest) = path.strip_prefix(&base) else { return false };
    let Some(container) = rest.components().next().map(|part| part.as_os_str().to_string_lossy().into_owned()) else { return false };
    let id = container.split_once('.').filter(|(team, _)| team.len() == 10 && team.chars().all(|c| c.is_ascii_alphanumeric())).map_or(container.as_str(), |(_, id)| id);
    let id = id.strip_prefix("group.").unwrap_or(id).to_lowercase();
    if keeps_secrets(&id) || id.starts_with("com.apple.") || id.contains(".com.apple.") || id.starts_with("groups.com.apple.") {
        return false;
    }
    let containers = home.join("Library/Containers");
    let safari = fs::read_dir(&containers).map_or(false, |entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            name.starts_with(&id) && name.contains("safari")
        })
    });
    !safari
}

#[cfg(test)]
mod tests {
    use super::*;

    fn aged(path: &Path, days: u64) {
        let when = SystemTime::now() - Duration::from_secs(days * 86_400);
        fs::File::options().write(true).open(path).or_else(|_| fs::File::open(path)).unwrap().set_modified(when).unwrap();
    }

    #[test]
    fn work_sites_keep_their_service_worker_caches() {
        let dir = tempfile::tempdir().unwrap();
        let storage = dir.path().join("CacheStorage");
        for (origin, index) in [("aa11", "https://docs.google.com"), ("bb22", "https://example.com"), ("cc33", "")] {
            fs::create_dir_all(storage.join(origin).join("cache1")).unwrap();
            if !index.is_empty() {
                fs::write(storage.join(origin).join("index.txt"), format!("\x0a\x12{}", index)).unwrap();
            }
        }
        let mut candidates: Vec<PathBuf> = ["aa11", "bb22", "cc33"].iter().map(|origin| storage.join(origin).join("cache1")).collect();
        candidates.push(storage.join("bb22/index.txt"));
        let left = Filter::ServiceWorkerSites.select(dir.path(), &storage, candidates);
        let names: Vec<String> = left.iter().map(|path| path.parent().unwrap().file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["bb22", "cc33"]);
    }

    #[test]
    fn only_old_numbered_download_folders_go() {
        let dir = tempfile::tempdir().unwrap();
        for (name, age) in [("101", 40), ("102", 3), ("notes", 40)] {
            fs::create_dir_all(dir.path().join(name)).unwrap();
            fs::write(dir.path().join(name).join("seg.x0"), b"x").unwrap();
            aged(&dir.path().join(name).join("seg.x0"), age);
        }
        fs::write(dir.path().join("NeatDB.db"), b"db").unwrap();
        let candidates = ["101", "102", "notes", "NeatDB.db"].iter().map(|name| dir.path().join(name)).collect();
        let left = Filter::StaleDownloadSegments.select(dir.path(), dir.path(), candidates);
        assert_eq!(left, vec![dir.path().join("101")]);
    }

    /// The wallpaper on screen, per resolution and overall, stays; older
    /// renders of other pictures go.
    #[test]
    fn the_wallpaper_on_screen_stays() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("extension-com.apple.wallpaper.extension.image");
        fs::create_dir_all(&root).unwrap();
        let digest = |c: char| std::iter::repeat(c).take(64).collect::<String>();
        let files = [
            (format!("{}-1920-1080-1-ab.bmp", digest('a')), 1),
            (format!("{}-1920-1080-1-cd.bmp", digest('b')), 20),
            (format!("{}-1920-1080-2-ef.bmp", digest('c')), 30),
            (format!("{}-2560-1440-1-ab.bmp", digest('c')), 40),
            ("notes.txt".to_string(), 50),
        ];
        for (name, age) in &files {
            fs::write(root.join(name), b"bmp").unwrap();
            aged(&root.join(name), *age);
        }
        let candidates = files.iter().map(|(name, _)| root.join(name)).collect();
        let left: Vec<String> = Filter::OldWallpaperRenders
            .select(dir.path(), &root, candidates)
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        // a: newest overall and at 1920x1080; c: newest at 2560x1440.
        assert_eq!(left, vec![format!("{}-1920-1080-1-cd.bmp", digest('b'))]);
    }

    #[test]
    fn a_simulator_must_be_shut_down() {
        let dir = tempfile::tempdir().unwrap();
        let device = dir.path().join("Devices/UDID-1");
        fs::create_dir_all(device.join("data/tmp")).unwrap();
        let write_state = |state: i64, deleted: bool| {
            let mut info = plist::Dictionary::new();
            info.insert("state".into(), plist::Value::Integer(state.into()));
            info.insert("isDeleted".into(), plist::Value::Boolean(deleted));
            plist::Value::Dictionary(info).to_file_xml(device.join("device.plist")).unwrap();
        };
        let tmp = device.join("data/tmp");
        write_state(3, false);
        assert!(!simulator_shut_down(&tmp), "booted");
        write_state(1, true);
        assert!(!simulator_shut_down(&tmp), "deleted");
        write_state(1, false);
        assert!(simulator_shut_down(&tmp));
    }

    #[test]
    fn apps_keeping_secrets_and_plain_folders_are_left() {
        let dir = tempfile::tempdir().unwrap();
        for app in ["Bitwarden/Code Cache", "Electron App/GPUCache", "Plain/Cache", "Electron App/Crashpad/completed"] {
            fs::create_dir_all(dir.path().join(app)).unwrap();
        }
        for app in ["Bitwarden", "Electron App", "Plain"] {
            fs::create_dir_all(dir.path().join(app).join("Cache")).unwrap();
        }
        let support = dir.path().join("Library/Application Support");
        for app in ["Bitwarden/Code Cache", "Electron App/GPUCache", "Plain/Cache", "Electron App/Crashpad/completed", "Bitwarden/Cache", "Electron App/Cache"] {
            fs::create_dir_all(support.join(app)).unwrap();
        }
        let pick = |app: &str| Filter::ChromiumAppFolder.select(dir.path(), &support.join(app).join("Cache"), vec![support.join(app).join("Cache/x")]).len();
        assert_eq!(Filter::ChromiumAppFolder.select(dir.path(), &support.join("Electron App/Crashpad/completed"), vec![support.join("x")]).len(), 1);
        assert_eq!(pick("Electron App"), 1);
        assert_eq!(pick("Bitwarden"), 0);
        assert_eq!(pick("Plain"), 0);
    }

    #[test]
    fn group_containers_of_password_managers_and_safari_extensions_stay() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir_all(home.join("Library/Containers/com.example.reader.SafariExtension")).unwrap();
        let allowed = |container: &str| group_container_allowed(home, &home.join("Library/Group Containers").join(container).join("Library/Caches"));
        assert!(allowed("ABCDE12345.group.com.example.notes"));
        assert!(!allowed("2BUA8C4S2C.com.1password"));
        assert!(!allowed("group.com.example.reader"));
        assert!(!allowed("243LU875E5.groups.com.apple.podcasts"));
    }

    /// Builds older than the one the Fusion alias opens go; that one, newer
    /// ones and anything that is not plainly a Fusion build stay.
    #[test]
    fn fusion_keeps_the_build_its_alias_opens() {
        let dir = tempfile::tempdir().unwrap();
        let production = fs::canonicalize(dir.path()).unwrap().join("production");
        let build = |hash: char, version: &str| {
            let folder = production.join(std::iter::repeat(hash).take(40).collect::<String>());
            let app = folder.join("Autodesk Fusion.app/Contents");
            fs::create_dir_all(app.join("MacOS")).unwrap();
            fs::write(app.join("MacOS/Autodesk Fusion"), b"bin").unwrap();
            let mut info = plist::Dictionary::new();
            info.insert("CFBundleIdentifier".into(), "com.autodesk.fusion360".into());
            info.insert("CFBundleVersion".into(), version.into());
            plist::Value::Dictionary(info).to_file_xml(app.join("Info.plist")).unwrap();
            folder
        };
        let old = build('a', "2.0.100");
        let current = build('b', "2.0.200");
        let newer = build('c', "2.0.300");
        let other = production.join("notes");
        fs::create_dir_all(&other).unwrap();
        std::os::unix::fs::symlink(current.join("Autodesk Fusion.app"), production.join("Autodesk Fusion.app")).unwrap();
        let candidates = vec![old.clone(), current.clone(), newer, other, production.join("Autodesk Fusion.app")];
        assert_eq!(Filter::OlderFusionBuilds.select(dir.path(), &production, candidates.clone()), vec![old]);
        // With no alias to say which build is current, everything stays.
        fs::remove_file(production.join("Autodesk Fusion.app")).unwrap();
        assert!(Filter::OlderFusionBuilds.select(dir.path(), &production, candidates).is_empty());
    }

    #[test]
    fn agent_browser_keeps_the_newest_and_any_it_names() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let browsers = home.join(".agent-browser/browsers");
        for version in ["120.0.1", "121.0.2", "122.0.3"] {
            fs::create_dir_all(browsers.join(format!("chrome-{}", version)).join("Google Chrome for Testing.app")).unwrap();
        }
        let candidates: Vec<PathBuf> = ["120.0.1", "121.0.2", "122.0.3"].iter().map(|v| browsers.join(format!("chrome-{}", v))).collect();
        let left = Filter::UnusedAgentBrowsers.select(home, &browsers, candidates.clone());
        assert_eq!(left, vec![candidates[0].clone(), candidates[1].clone()]);
        fs::write(home.join(".agent-browser/config.json"), r#"{"browser":"chrome-120.0.1"}"#).unwrap();
        assert_eq!(Filter::UnusedAgentBrowsers.select(home, &browsers, candidates.clone()), vec![candidates[1].clone()]);
        fs::write(home.join(".agent-browser/config.json"), "{broken").unwrap();
        assert!(Filter::UnusedAgentBrowsers.select(home, &browsers, candidates).is_empty());
    }
}
