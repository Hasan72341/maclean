//! Unused app translations: `.lproj` folders in an app's `Contents/Resources`
//! for languages this Mac's user does not use.
//!
//! The scan only reads. Removal moves an app's unused folders to the Trash
//! together (one "<App> translations" folder), then ad-hoc re-signs the outer
//! bundle so its resource seal matches again; nested frameworks keep their own
//! signatures and the app keeps its entitlements. Every move is reported so
//! [`restore`] can put the folders back and re-sign.
//!
//! Left alone: Apple and system apps, Mac App Store apps, apps whose
//! entitlements only work with their developer's signature, and any app that
//! would be left with no translation at all.
use crate::deep_cleaner::DeepCleanFailure;
use crate::file_sizer;
use crate::plist_reader;
use crate::process_runner;
use crate::removal::{self, TrashMove};
use crate::safety;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationFolder {
    pub path: String,
    /// Normalised language code, e.g. `fr`, `pt-BR`, `zh-Hans`.
    pub language: String,
    pub bytes: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationApp {
    pub path: String,
    pub name: String,
    pub bundle_id: Option<String>,
    /// `.lproj` folder names that stay.
    pub kept: Vec<String>,
    pub removable: Vec<TranslationFolder>,
    pub bytes: i64,
    /// `ready`, or why the app is left alone: `apple`, `appStore`,
    /// `restricted` (entitlements need the developer signature) or
    /// `needsAdmin` (not writable by this user).
    pub status: String,
    pub reason: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationReport {
    /// Languages kept everywhere: this user's preferred languages.
    pub languages: Vec<String>,
    pub apps: Vec<TranslationApp>,
    /// What the `ready` apps would free.
    pub bytes: i64,
    /// What the `needsAdmin` apps would free when run with administrator rights.
    pub admin_bytes: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationResult {
    pub planned: Vec<String>,
    pub removed: Vec<String>,
    pub resigned: Vec<String>,
    pub moves: Vec<TrashMove>,
    pub bytes: i64,
    pub failed: Vec<DeepCleanFailure>,
}

pub fn default_application_roots(home: &Path) -> Vec<PathBuf> {
    vec![PathBuf::from("/Applications"), home.join("Applications")]
}

/// The user's preferred languages (System Settings › Language & Region),
/// falling back to English when they cannot be read.
pub fn preferred_languages(home: &Path) -> Vec<String> {
    let languages = plist_reader::dictionary(&home.join("Library/Preferences/.GlobalPreferences.plist"))
        .map(|preferences| plist_reader::strings("AppleLanguages", &preferences))
        .unwrap_or_default();
    if languages.is_empty() {
        vec!["en".to_string()]
    } else {
        languages
    }
}

/// `fr.lproj` → `fr`, `English.lproj` → `en`, `pt_BR.lproj` → `pt-BR`.
pub fn language_code(folder: &str) -> String {
    let name = folder.strip_suffix(".lproj").unwrap_or(folder);
    let legacy = match name {
        "English" => Some("en"),
        "French" => Some("fr"),
        "German" => Some("de"),
        "Japanese" => Some("ja"),
        "Spanish" => Some("es"),
        "Italian" => Some("it"),
        "Dutch" => Some("nl"),
        "Swedish" => Some("sv"),
        "Danish" => Some("da"),
        "Finnish" => Some("fi"),
        "Norwegian" => Some("nb"),
        "Portuguese" => Some("pt"),
        "Russian" => Some("ru"),
        "Korean" => Some("ko"),
        "Chinese" => Some("zh"),
        "Polish" => Some("pl"),
        _ => None,
    };
    legacy.map(str::to_string).unwrap_or_else(|| name.replace('_', "-"))
}

/// The language family: `en-GB` → `en`, `zh-Hans` → `zh`.
fn family(code: &str) -> String {
    code.split('-').next().unwrap_or(code).to_ascii_lowercase()
}

/// Apps that would free less than this are not worth a new signature.
pub const MIN_APP_BYTES: i64 = 256 * 1024;

pub fn scan(roots: &[PathBuf], keep: &[String], min_bytes: i64) -> TranslationReport {
    let families: BTreeSet<String> = keep.iter().map(|code| family(&language_code(code))).collect();
    let mut apps: Vec<PathBuf> = Vec::new();
    for root in roots {
        collect_apps(root, 0, &mut apps);
    }
    let mut found: Vec<TranslationApp> = apps
        .par_iter()
        .filter_map(|app| inspect(app, &families))
        .filter(|app| app.bytes >= min_bytes)
        .collect();
    found.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    let bytes = found
        .iter()
        .filter(|app| app.status == "ready")
        .map(|app| app.bytes)
        .sum();
    let admin_bytes = found
        .iter()
        .filter(|app| app.status == "needsAdmin")
        .map(|app| app.bytes)
        .sum();
    TranslationReport {
        languages: families.into_iter().collect(),
        apps: found,
        bytes,
        admin_bytes,
    }
}

fn collect_apps(dir: &Path, depth: usize, apps: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(&path) else { continue };
        if !metadata.is_dir() {
            continue;
        }
        if name.ends_with(".app") {
            apps.push(path);
        } else if depth == 0 {
            // Vendor folders such as /Applications/Adobe Photoshop 2026/.
            collect_apps(&path, depth + 1, apps);
        }
    }
}

fn inspect(app: &Path, families: &BTreeSet<String>) -> Option<TranslationApp> {
    let resolved = safety::resolve(&app.to_string_lossy());
    if resolved.starts_with("/System/") || resolved.starts_with("/Library/Apple/") {
        return None;
    }
    let resources = app.join("Contents/Resources");
    let info = plist_reader::dictionary(&app.join("Contents/Info.plist"));
    let bundle_id = info.as_ref().and_then(|info| plist_reader::string("CFBundleIdentifier", info));
    let development = info
        .as_ref()
        .and_then(|info| plist_reader::string("CFBundleDevelopmentRegion", info))
        .map(|region| family(&language_code(&region)))
        .unwrap_or_else(|| "en".to_string());

    let mut kept = Vec::new();
    let mut removable = Vec::new();
    for entry in fs::read_dir(&resources).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".lproj") {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else { continue };
        if !metadata.is_dir() {
            continue;
        }
        let code = language_code(&name);
        let lang = family(&code);
        if name == "Base.lproj" || lang == development || families.contains(&lang) {
            kept.push(name);
        } else {
            removable.push(TranslationFolder {
                path: entry.path().to_string_lossy().into_owned(),
                language: code,
                bytes: file_sizer::measure(&entry.path()).bytes,
            });
        }
    }
    // Nothing to gain, or nothing would be left for the app to fall back on.
    if removable.is_empty() || kept.is_empty() {
        return None;
    }
    kept.sort();
    removable.sort_by(|a, b| a.language.cmp(&b.language));
    let bytes = removable.iter().map(|folder| folder.bytes).sum();
    let (status, reason) = classify(app, &resources, bundle_id.as_deref());
    Some(TranslationApp {
        path: app.to_string_lossy().into_owned(),
        name: app
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default(),
        bundle_id,
        kept,
        removable,
        bytes,
        status: status.to_string(),
        reason: reason.map(str::to_string),
    })
}

/// Why an app must not be rewritten and signed again on this Mac, if it must
/// not: an Apple app, a Mac App Store app, or one whose entitlements only work
/// with its developer's signature. Shared by translation removal and thinning.
pub fn resign_blocker(app: &Path) -> Option<&'static str> {
    let resolved = safety::resolve(&app.to_string_lossy());
    if resolved.starts_with("/System/") || resolved.starts_with("/Library/Apple/") {
        return Some("Apple app; macOS manages its files.");
    }
    let info = plist_reader::dictionary(&app.join("Contents/Info.plist"));
    let bundle_id = info.as_ref().and_then(|info| plist_reader::string("CFBundleIdentifier", info));
    match classify(app, &app.join("Contents/Resources"), bundle_id.as_deref()) {
        ("apple" | "appStore" | "restricted", reason) => reason,
        _ => None,
    }
}

fn classify(app: &Path, resources: &Path, bundle_id: Option<&str>) -> (&'static str, Option<&'static str>) {
    if bundle_id.is_some_and(|id| id.starts_with("com.apple.")) {
        return ("apple", Some("Apple app; macOS manages its files."));
    }
    if app.join("Contents/_MASReceipt").exists() {
        return ("appStore", Some("Mac App Store app; changing it breaks its App Store receipt."));
    }
    if needs_developer_signature(app) {
        return (
            "restricted",
            Some("Uses entitlements that only work with its developer's signature."),
        );
    }
    if !writable(resources) {
        return ("needsAdmin", Some("Owned by another user; run the command with sudo."));
    }
    ("ready", None)
}

fn writable(path: &Path) -> bool {
    let Ok(text) = std::ffi::CString::new(path.to_string_lossy().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(text.as_ptr(), libc::W_OK) == 0 }
}

/// Entitlements macOS honours only with a provisioning profile or the
/// developer's team signature; an ad-hoc signed copy would be killed at launch.
fn needs_developer_signature(app: &Path) -> bool {
    let output = process_runner::run(
        "/usr/bin/codesign",
        &[
            "-d".to_string(),
            "--entitlements".to_string(),
            "-".to_string(),
            "--xml".to_string(),
            app.to_string_lossy().into_owned(),
        ],
        Duration::from_secs(20),
    );
    restricted_entitlements(&output.stdout)
}

pub fn restricted_entitlements(xml: &str) -> bool {
    [
        "com.apple.developer.",
        "com.apple.application-identifier",
        "<key>application-identifier",
        "keychain-access-groups",
        "com.apple.security.application-groups",
        "com.apple.private.",
    ]
    .iter()
    .any(|key| xml.contains(key))
}

/// Moves the unused translations of the chosen `ready` apps to the Trash and
/// re-signs each app. `only` limits it to those app paths; empty means all.
pub fn remove(report: &TranslationReport, only: &[String], apply: bool, home: &Path) -> TranslationResult {
    let only: BTreeSet<String> = only.iter().map(|path| safety::resolve(path)).collect();
    let running = if apply { running_executables() } else { Vec::new() };
    let mut result = TranslationResult::default();
    for path in &only {
        if !report.apps.iter().any(|app| &safety::resolve(&app.path) == path) {
            result.failed.push(DeepCleanFailure {
                path: path.clone(),
                reason: "no unused translations found in this app".to_string(),
            });
        }
    }
    for app in &report.apps {
        let resolved = safety::resolve(&app.path);
        if !only.is_empty() && !only.contains(&resolved) {
            continue;
        }
        if app.status != "ready" {
            if !only.is_empty() {
                result.failed.push(DeepCleanFailure {
                    path: app.path.clone(),
                    reason: app.reason.clone().unwrap_or_else(|| "left alone".to_string()),
                });
            }
            continue;
        }
        result.planned.extend(app.removable.iter().map(|folder| folder.path.clone()));
        if !apply {
            continue;
        }
        if running.iter().any(|exe| exe.starts_with(&format!("{}/", resolved))) {
            result.failed.push(DeepCleanFailure {
                path: app.path.clone(),
                reason: format!("Quit {} first.", app.name),
            });
            continue;
        }
        match remove_app(app, home) {
            Ok(moves) => {
                result.bytes += app.bytes;
                result.removed.extend(moves.iter().map(|item| item.from.clone()));
                result.moves.extend(moves);
                result.resigned.push(app.path.clone());
            }
            Err(reason) => result.failed.push(DeepCleanFailure {
                path: app.path.clone(),
                reason,
            }),
        }
    }
    result
}

fn remove_app(app: &TranslationApp, home: &Path) -> Result<Vec<TrashMove>, String> {
    let mut moves = Vec::new();
    let grouped = group_folder(Path::new(&app.path), &app.name, home);
    for folder in &app.removable {
        let source = Path::new(&folder.path);
        let moved = match &grouped {
            Some(group) => {
                let destination = group.join(source.file_name().unwrap_or_default());
                fs::rename(source, &destination).map(|_| TrashMove {
                    from: folder.path.clone(),
                    to: destination.to_string_lossy().into_owned(),
                })
            }
            None => removal::remove_detailed(source, false, home).and_then(|detail| {
                detail
                    .trash_move
                    .ok_or_else(|| std::io::Error::other("was deleted instead of trashed"))
            }),
        };
        match moved {
            Ok(item) => moves.push(item),
            Err(error) => {
                put_back(&moves, home);
                if let Some(group) = &grouped {
                    let _ = fs::remove_dir(group);
                }
                return Err(format!("could not move {}: {}", folder.path, error));
            }
        }
    }
    if let Some(group) = &grouped {
        give_to_invoking_user(group);
    }
    if let Err(reason) = resign(&app.path) {
        put_back(&moves, home);
        if let Some(group) = &grouped {
            let _ = fs::remove_dir(group);
        }
        return Err(reason);
    }
    Ok(moves)
}

/// `~/.Trash/<App> translations` when the app is on the home volume, so the
/// Trash shows one folder per app instead of dozens of `fr.lproj 7`.
fn group_folder(app: &Path, name: &str, home: &Path) -> Option<PathBuf> {
    let app_device = fs::metadata(app).ok()?.dev();
    let home_device = fs::metadata(home).ok()?.dev();
    if app_device != home_device {
        return None;
    }
    let trash = home.join(".Trash");
    fs::create_dir_all(&trash).ok()?;
    let base = format!("{} translations", name);
    let mut candidate = trash.join(&base);
    let mut attempt = 2;
    while fs::symlink_metadata(&candidate).is_ok() {
        candidate = trash.join(format!("{} {}", base, attempt));
        attempt += 1;
        if attempt > 10_000 {
            return None;
        }
    }
    fs::create_dir(&candidate).ok()?;
    Some(candidate)
}

/// Run as root for an app owned by another user, the Trash folder still
/// belongs to the person who asked, so they can empty it without a prompt.
fn give_to_invoking_user(path: &Path) {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let (Some(uid), Some(gid)) = (env_id("SUDO_UID"), env_id("SUDO_GID")) else { return };
    chown_tree(path, uid, gid);
}

fn env_id(name: &str) -> Option<u32> {
    std::env::var(name).ok()?.parse().ok()
}

fn chown_tree(path: &Path, uid: u32, gid: u32) {
    let _ = std::os::unix::fs::lchown(path, Some(uid), Some(gid));
    let Ok(metadata) = fs::symlink_metadata(path) else { return };
    if metadata.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            chown_tree(&entry.path(), uid, gid);
        }
    }
}

fn put_back(moves: &[TrashMove], home: &Path) {
    for item in moves.iter().rev() {
        let _ = removal::restore(item, home);
    }
}

/// Ad-hoc re-signs the outer bundle only, keeping its entitlements, flags and
/// hardened-runtime setting.
fn resign(app: &str) -> Result<(), String> {
    let output = process_runner::run(
        "/usr/bin/codesign",
        &[
            "--force".to_string(),
            "--sign".to_string(),
            "-".to_string(),
            "--preserve-metadata=entitlements,flags,runtime".to_string(),
            app.to_string(),
        ],
        Duration::from_secs(120),
    );
    if output.status == 0 {
        Ok(())
    } else {
        let reason = output.stderr.trim();
        Err(format!(
            "codesign failed: {}",
            if reason.is_empty() { "unknown error" } else { reason }
        ))
    }
}

/// Puts trashed translations back and re-signs each app they came from.
pub fn restore(moves: &[TrashMove], home: &Path) -> TranslationResult {
    let mut result = TranslationResult::default();
    let mut apps = BTreeSet::new();
    for item in moves {
        match removal::restore(item, home) {
            Ok(()) => {
                if unsafe { libc::geteuid() } == 0 {
                    if let Some(parent) = Path::new(&item.from).parent().and_then(|p| fs::metadata(p).ok()) {
                        chown_tree(Path::new(&item.from), parent.uid(), parent.gid());
                    }
                }
                result.removed.push(item.from.clone());
                if let Some(index) = item.from.find(".app/Contents/") {
                    apps.insert(item.from[..index + 4].to_string());
                }
            }
            Err(error) => result.failed.push(DeepCleanFailure {
                path: item.from.clone(),
                reason: error.to_string(),
            }),
        }
        if let Some(group) = Path::new(&item.to).parent() {
            if group.file_name().is_some_and(|name| name.to_string_lossy().contains(" translations")) {
                let _ = fs::remove_dir(group);
            }
        }
    }
    for app in apps {
        match resign(&app) {
            Ok(()) => result.resigned.push(app),
            Err(reason) => result.failed.push(DeepCleanFailure { path: app, reason }),
        }
    }
    result
}

fn running_executables() -> Vec<String> {
    let output = process_runner::run(
        "/bin/ps",
        &["-axo".to_string(), "comm=".to_string()],
        Duration::from_secs(10),
    );
    output
        .stdout
        .lines()
        .map(|line| safety::resolve(line.trim()))
        .filter(|line| line.contains(".app/"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_app(root: &Path, name: &str, languages: &[&str], region: Option<&str>) -> PathBuf {
        let app = root.join(format!("{name}.app"));
        let resources = app.join("Contents/Resources");
        fs::create_dir_all(&resources).unwrap();
        let mut info = plist::Dictionary::new();
        info.insert("CFBundleIdentifier".into(), format!("test.{name}").into());
        if let Some(region) = region {
            info.insert("CFBundleDevelopmentRegion".into(), region.into());
        }
        plist::Value::Dictionary(info)
            .to_file_xml(app.join("Contents/Info.plist"))
            .unwrap();
        for language in languages {
            let folder = resources.join(format!("{language}.lproj"));
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("Localizable.strings"), vec![b'x'; 5000]).unwrap();
        }
        app
    }

    #[test]
    fn language_codes_and_families() {
        assert_eq!(language_code("English.lproj"), "en");
        assert_eq!(language_code("pt_BR.lproj"), "pt-BR");
        assert_eq!(family(&language_code("zh-Hans.lproj")), "zh");
        assert_eq!(family("en-IN"), "en");
    }

    #[test]
    fn keeps_preferred_base_and_development_region() {
        let root = tempfile::tempdir().unwrap();
        make_app(root.path(), "Editor", &["Base", "en", "en_GB", "fr", "de", "hi", "ja"], Some("de"));
        let report = scan(&[root.path().to_path_buf()], &["en-IN".to_string(), "hi-IN".to_string()], 0);
        assert_eq!(report.apps.len(), 1);
        let app = &report.apps[0];
        assert_eq!(app.kept, vec!["Base.lproj", "de.lproj", "en.lproj", "en_GB.lproj", "hi.lproj"]);
        let removable: Vec<_> = app.removable.iter().map(|folder| folder.language.as_str()).collect();
        assert_eq!(removable, vec!["fr", "ja"]);
        assert!(app.bytes > 0);
        assert_eq!(app.status, "ready");
        assert_eq!(report.bytes, app.bytes);
    }

    #[test]
    fn apps_that_would_lose_every_translation_or_have_nothing_to_drop_are_skipped() {
        let root = tempfile::tempdir().unwrap();
        make_app(root.path(), "OnlyFrench", &["fr"], Some("fr-CA"));
        make_app(root.path(), "Lean", &["en", "Base"], None);
        // Development region French is kept even though the user reads English.
        let report = scan(&[root.path().to_path_buf()], &["en".to_string()], 0);
        assert!(report.apps.is_empty(), "{:?}", report.apps);
    }

    #[test]
    fn app_store_and_apple_apps_are_left_alone() {
        let root = tempfile::tempdir().unwrap();
        let store = make_app(root.path(), "Store", &["en", "fr"], None);
        fs::create_dir_all(store.join("Contents/_MASReceipt")).unwrap();
        let report = scan(&[root.path().to_path_buf()], &["en".to_string()], 0);
        assert_eq!(report.apps[0].status, "appStore");
        assert_eq!(report.bytes, 0);
        let result = remove(&report, &[], true, root.path());
        assert!(result.removed.is_empty() && result.failed.is_empty());
    }

    #[test]
    fn apps_that_would_free_too_little_are_not_listed() {
        let root = tempfile::tempdir().unwrap();
        make_app(root.path(), "Tiny", &["en", "fr"], None);
        let report = scan(&[root.path().to_path_buf()], &["en".to_string()], MIN_APP_BYTES);
        assert!(report.apps.is_empty());
    }

    #[test]
    fn restricted_entitlements_are_detected() {
        assert!(restricted_entitlements("<key>com.apple.developer.icloud-container-identifiers</key>"));
        assert!(restricted_entitlements("<key>keychain-access-groups</key>"));
        assert!(!restricted_entitlements("<key>com.apple.security.app-sandbox</key><true/>"));
    }

    #[test]
    fn a_dry_run_plans_without_moving_and_apply_trashes_then_restore_puts_back() {
        let root = tempfile::tempdir().unwrap();
        // Resolved, as a real home is: /var is a link to /private/var.
        let base = root.path().canonicalize().unwrap();
        let home = base.join("home");
        fs::create_dir_all(&home).unwrap();
        let apps = base.join("Applications");
        let app = make_app(&apps, "Viewer", &["en", "fr", "it"], Some("en"));
        let report = scan(&[apps.clone()], &["en".to_string()], 0);

        let unknown = remove(&report, &[base.join("Missing.app").to_string_lossy().into_owned()], true, &home);
        assert_eq!(unknown.failed.len(), 1);
        assert!(app.join("Contents/Resources/fr.lproj").exists());

        let dry = remove(&report, &[], false, &home);
        assert_eq!(dry.planned.len(), 2);
        assert!(app.join("Contents/Resources/fr.lproj").exists());

        let done = remove(&report, &[app.to_string_lossy().into_owned()], true, &home);
        assert!(done.failed.is_empty(), "{:?}", done.failed);
        assert_eq!(done.removed.len(), 2);
        assert!(!app.join("Contents/Resources/fr.lproj").exists());
        assert!(app.join("Contents/Resources/en.lproj").exists());
        assert!(home.join(".Trash/Viewer translations/fr.lproj").exists());

        let back = restore(&done.moves, &home);
        assert!(back.removed.len() == 2, "{:?}", back.failed);
        assert!(app.join("Contents/Resources/fr.lproj").exists());
        assert!(!home.join(".Trash/Viewer translations").exists());
    }
}
