use crate::app_catalog;
use crate::artifact::{Artifact, ArtifactBuilder};
use crate::leftovers::{self, AppIdentity};
use crate::models::Risk;
use crate::plist_reader;
use crate::safety::resolve;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub path: String,
    #[serde(rename = "bundleID", skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub bytes: i64,
}

pub fn apps(home: &Path) -> Vec<AppInfo> {
    app_catalog::installed(home)
        .into_iter()
        .map(|app| AppInfo {
            name: app.name,
            path: app.path,
            bundle_id: app.bundle_id,
            version: app.version,
            bytes: app.bytes,
        })
        .collect()
}

pub fn find(query: &str, apps: &[AppInfo]) -> Vec<AppInfo> {
    let needle = query.to_lowercase();
    let exact: Vec<AppInfo> = apps
        .iter()
        .filter(|app| {
            app.name.to_lowercase() == needle
                || app
                    .bundle_id
                    .as_ref()
                    .map(|id| id.to_lowercase() == needle)
                    .unwrap_or(false)
                || app.path.to_lowercase() == needle
        })
        .cloned()
        .collect();
    if !exact.is_empty() {
        return exact;
    }

    apps.iter()
        .filter(|app| {
            app.name.to_lowercase().contains(&needle)
                || app
                    .bundle_id
                    .as_ref()
                    .map(|id| id.to_lowercase().contains(&needle))
                    .unwrap_or(false)
        })
        .cloned()
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn push_artifact(
    artifacts: &mut Vec<Artifact>,
    seen: &mut HashSet<String>,
    path: &str,
    root: &str,
    group: &str,
    detail: &str,
    risk: Risk,
    autoselect: bool,
) {
    if !seen.insert(path.to_string()) {
        return;
    }
    if let Some(artifact) = ArtifactBuilder::make(path, root, group, detail, risk, autoselect) {
        artifacts.push(artifact);
    }
}

pub fn plan(app: &AppInfo, home: &Path) -> Vec<Artifact> {
    let app_url = Path::new(&app.path);
    let info = plist_reader::dictionary(&app_url.join("Contents/Info.plist")).unwrap_or_default();
    let bundle_id = app
        .bundle_id
        .clone()
        .or_else(|| plist_reader::string("CFBundleIdentifier", &info))
        .unwrap_or_default();
    let name = app.name.clone();

    let mut artifacts: Vec<Artifact> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    push_artifact(
        &mut artifacts,
        &mut seen,
        &app.path,
        &app_url.parent().unwrap_or(Path::new("/")).to_string_lossy(),
        "Application",
        &name,
        Risk::Caution,
        true,
    );

    let identity = AppIdentity::read(
        &app.path,
        &name,
        if bundle_id.is_empty() {
            None
        } else {
            Some(&bundle_id)
        },
    );
    for artifact in leftovers::find(&identity, &name, home, None) {
        if seen.insert(artifact.path.clone()) {
            artifacts.push(artifact);
        }
    }

    // System-wide locations (need administrator rights to remove).
    for dir in [
        "/Library/Application Support",
        "/Library/Caches",
        "/Library/Preferences",
        "/Library/Logs",
    ] {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let entry_name = entry.file_name().to_string_lossy().into_owned();
            let stem = leftovers::stem(&entry_name);
            let by_id = identity
                .bundle_ids
                .iter()
                .any(|id| leftovers::belongs(&stem, id));
            let by_name = dir.ends_with("Application Support")
                && identity
                    .names
                    .iter()
                    .any(|candidate| candidate.eq_ignore_ascii_case(&entry_name));
            if !by_id && !by_name {
                continue;
            }
            let group = format!(
                "System {}",
                Path::new(dir)
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default()
            );
            push_artifact(
                &mut artifacts,
                &mut seen,
                &format!("{}/{}", dir, entry_name),
                dir,
                &group,
                &name,
                Risk::Caution,
                false,
            );
        }
    }

    // Launch items: the plist is named after one of the app's IDs, or its
    // program lives inside the app bundle. Substring matches are not used.
    let bundle_prefix = format!("{}/", resolve(&app.path));
    for directory in [
        home.join("Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchDaemons"),
    ] {
        let entries = match fs::read_dir(&directory) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        let is_system = directory.to_string_lossy().starts_with("/Library/");
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .map(|value| value != "plist")
                .unwrap_or(true)
            {
                continue;
            }
            let plist = plist_reader::dictionary(&path).unwrap_or_default();
            let label = plist_reader::string("Label", &plist).unwrap_or_default();
            let stem = path
                .file_stem()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            let by_id = identity
                .bundle_ids
                .iter()
                .any(|id| leftovers::belongs(&stem, id) || leftovers::belongs(&label, id));
            let mut programs: Vec<String> = Vec::new();
            if let Some(program) = plist_reader::string("Program", &plist) {
                programs.push(program);
            }
            if let Some(first) = plist_reader::strings("ProgramArguments", &plist)
                .into_iter()
                .next()
            {
                programs.push(first);
            }
            if let Some(bundle) = plist_reader::string("BundleProgram", &plist) {
                programs.push(format!("{}/{}", app.path, bundle));
            }
            let by_program = programs.iter().any(|program| {
                resolve(program).starts_with(&bundle_prefix)
                    || program.starts_with(&format!("{}/", app.path))
            });
            if !by_id && !by_program {
                continue;
            }
            push_artifact(
                &mut artifacts,
                &mut seen,
                &path.to_string_lossy(),
                &directory.to_string_lossy(),
                "Launch item",
                &name,
                Risk::Caution,
                !is_system,
            );
        }
    }

    if !bundle_id.is_empty() {
        let mut packages: Vec<String> = Vec::new();
        for receipt_directory in ["/var/db/receipts", "/private/var/db/receipts"] {
            let entries = match fs::read_dir(receipt_directory) {
                Ok(entries) => entries,
                Err(_) => continue,
            };
            for entry in entries.flatten() {
                let entry_name = entry.file_name().to_string_lossy().into_owned();
                if !identity
                    .bundle_ids
                    .iter()
                    .any(|id| entry_name.starts_with(&format!("{}.", id)))
                {
                    continue;
                }
                push_artifact(
                    &mut artifacts,
                    &mut seen,
                    &format!("{}/{}", receipt_directory, entry_name),
                    receipt_directory,
                    "Package receipt",
                    &name,
                    Risk::Caution,
                    false,
                );
                let package = entry_name.trim_end_matches(".plist").trim_end_matches(".bom").to_string();
                if !packages.contains(&package) {
                    packages.push(package);
                }
            }
        }

        // What the app's installer put in launchd's folders, whatever it is
        // named: a daemon or helper not named after the app is found only here.
        for package in &packages {
            let Ok(payload) = crate::pkg::payload(package) else { continue };
            for (path, folder, group) in installer_launch_items(&payload) {
                match fs::symlink_metadata(&path) {
                    Ok(meta) if !meta.file_type().is_symlink() => {}
                    _ => continue,
                }
                push_artifact(&mut artifacts, &mut seen, &path.to_string_lossy(), folder, group, &name, Risk::Caution, false);
            }
        }

        if let Ok(helpers) = fs::read_dir("/Library/PrivilegedHelperTools") {
            for helper in helpers.flatten() {
                let helper_name = helper.file_name().to_string_lossy().into_owned();
                if !identity
                    .bundle_ids
                    .iter()
                    .any(|id| helper_name.to_lowercase().starts_with(&id.to_lowercase()))
                {
                    continue;
                }
                push_artifact(
                    &mut artifacts,
                    &mut seen,
                    &format!("/Library/PrivilegedHelperTools/{}", helper_name),
                    "/Library/PrivilegedHelperTools",
                    "Privileged helper",
                    &name,
                    Risk::Caution,
                    false,
                );
            }
        }
    }

    artifacts.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    artifacts
}


/// The launch items and privileged helpers in an installer's payload: only
/// entries directly in `/Library/LaunchAgents`, `/Library/LaunchDaemons` or
/// `/Library/PrivilegedHelperTools`, never anything in shared folders such as
/// /Applications or /usr/local/bin.
fn installer_launch_items(payload: &[PathBuf]) -> Vec<(PathBuf, &'static str, &'static str)> {
    const FOLDERS: [(&str, &str); 3] = [
        ("/Library/LaunchAgents", "Launch item"),
        ("/Library/LaunchDaemons", "Launch item"),
        ("/Library/PrivilegedHelperTools", "Privileged helper"),
    ];
    payload
        .iter()
        .filter_map(|path| {
            let parent = path.parent()?.to_str()?;
            let (folder, group) = FOLDERS.iter().find(|(folder, _)| *folder == parent)?;
            Some((path.clone(), *folder, *group))
        })
        .collect()
}

/// Security and device-management software, by vendor: bundle-id prefixes
/// and words in the app's name. These install system extensions, daemons and
/// tamper protection that only the vendor's own uninstaller removes cleanly;
/// on a managed Mac, removing them by hand can also break compliance.
const MANAGED_SECURITY: &[(&str, &[&str], &[&str])] = &[
    ("CrowdStrike", &["com.crowdstrike."], &["crowdstrike"]),
    ("SentinelOne", &["com.sentinelone."], &["sentinelone"]),
    ("Jamf", &["com.jamf.", "com.jamfsoftware."], &["jamf"]),
    ("Microsoft Defender", &["com.microsoft.wdav"], &["microsoft defender"]),
    ("Microsoft Intune", &["com.microsoft.companyportal"], &["company portal"]),
    ("Sophos", &["com.sophos."], &["sophos"]),
    ("Palo Alto Networks", &["com.paloaltonetworks."], &["globalprotect", "cortex xdr"]),
    ("Carbon Black", &["com.carbonblack.", "com.vmware.carbonblack."], &["carbon black"]),
    ("Cisco", &["com.cisco.secureclient", "com.cisco.anyconnect", "com.cisco.amp"], &["cisco secure", "anyconnect"]),
    ("Zscaler", &["com.zscaler."], &["zscaler"]),
    ("Netskope", &["com.netskope."], &["netskope"]),
    ("Kandji", &["io.kandji."], &["kandji"]),
    ("Mosyle", &["com.mosyle."], &["mosyle"]),
    ("Addigy", &["com.addigy."], &["addigy"]),
    ("Workspace ONE", &["com.air-watch.", "com.vmware.hub"], &["intelligent hub"]),
    ("Tanium", &["com.tanium."], &["tanium"]),
    ("Trend Micro", &["com.trendmicro."], &["trend micro"]),
    ("ESET", &["com.eset."], &["eset endpoint"]),
    ("Kaspersky", &["com.kaspersky."], &["kaspersky"]),
    ("Symantec", &["com.symantec.", "com.broadcom."], &["symantec"]),
    ("Bitdefender", &["com.bitdefender."], &["bitdefender"]),
    ("Elastic", &["co.elastic."], &["elastic endpoint"]),
    ("Forcepoint", &["com.forcepoint."], &["forcepoint"]),
    ("Huntress", &["com.huntress."], &["huntress"]),
    ("Alibaba Cloud Security", &["com.alibaba.security."], &["alientsafe"]),
];

/// The vendor of a security or device-management app, if it is one.
pub fn security_vendor(app: &AppInfo) -> Option<&'static str> {
    let id = app.bundle_id.as_deref().unwrap_or_default().to_lowercase();
    let name = app.name.to_lowercase();
    let bundle = Path::new(&app.path).file_stem().map(|stem| stem.to_string_lossy().to_lowercase()).unwrap_or_default();
    MANAGED_SECURITY
        .iter()
        .find(|(_, prefixes, words)| {
            (!id.is_empty() && prefixes.iter().any(|prefix| id.starts_with(prefix)))
                || words.iter().any(|word| name.contains(word) || bundle.contains(word))
        })
        .map(|(vendor, _, _)| *vendor)
}

/// Why MacLean will not uninstall this app, if it will not.
pub fn refusal(app: &AppInfo) -> Option<String> {
    let id = app.bundle_id.as_deref().unwrap_or_default().to_lowercase();
    if let Some(vendor) = security_vendor(app) {
        return Some(format!(
            "{} is security or device-management software from {}. Remove it with {}'s own uninstaller, or ask whoever manages this Mac.",
            app.name, vendor, vendor
        ));
    }
    if id == "com.apple.safari" {
        return Some(format!("{} is part of macOS and cannot be uninstalled.", app.name));
    }
    if id.starts_with("xyz.nyora.maclean") {
        return Some("MacLean does not uninstall itself: quit it and move it to the Trash.".to_string());
    }
    None
}

/// Deletes the login items named `argv[1]` that opened the app at `argv[2]`.
/// A login item keeps a reference to its app, so once the app is deleted its
/// path reads as missing, and once moved to the Trash it reads as the Trash.
/// Items of that name whose app is still somewhere else are left alone. The
/// name and path come in as arguments, so neither is ever parsed as script.
const LOGIN_ITEM_SCRIPT: &str = r#"on run argv
	set wanted to item 1 of argv
	set bundle to item 2 of argv
	set removed to 0
	tell application "System Events"
		set found to every login item whose name is wanted
		repeat with position from (count of found) to 1 by -1
			set entry to item position of found
			set target to path of entry
			if target is missing value or target is bundle or target contains "/.Trash/" or target contains "/.Trashes/" then
				delete entry
				set removed to removed + 1
			end if
		end repeat
	end tell
	return removed
end run"#;

/// The name a login item for `bundle` goes by: the app's name.
fn login_item_name(bundle: &str) -> String {
    Path::new(bundle).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Removes the login items that opened an app that was just uninstalled, so
/// nothing is left trying to open it at log in, and returns how many. macOS
/// asks once to let MacLean control System Events; when that is refused the
/// error says where to remove the item by hand.
pub fn remove_login_items(bundle: &str) -> Result<usize, String> {
    let name = login_item_name(bundle);
    if name.is_empty() {
        return Ok(0);
    }
    let result = crate::process_runner::run(
        "/usr/bin/osascript",
        &["-e".to_string(), LOGIN_ITEM_SCRIPT.to_string(), name, bundle.to_string()],
        std::time::Duration::from_secs(15),
    );
    if result.status == 0 {
        return Ok(result.stdout.trim().parse().unwrap_or(0));
    }
    Err(format!(
        "could not check its login items ({}); remove it in System Settings › General › Login Items if it is listed",
        result.stderr.trim()
    ))
}

/// The processes running a program from inside `bundle` (the app, its
/// helpers, its extensions), matched by real program path, so `Foo.app` does
/// not also match `Foo.app2`. None when the process list cannot be read: then
/// whether the app is open is unknown, and it is treated as open.
pub fn running_from(bundle: &str) -> Option<Vec<i32>> {
    let pids = crate::swap::all_pids();
    if pids.is_empty() {
        return None;
    }
    let inside = format!("{}/", resolve(bundle).trim_end_matches('/')).to_lowercase();
    Some(
        pids.into_iter()
            .filter(|pid| {
                crate::swap::process_path(*pid)
                    .map(|path| resolve(&path).to_lowercase().starts_with(&inside))
                    .unwrap_or(false)
            })
            .collect(),
    )
}

#[cfg(test)]
mod running_tests {
    /// Every installer receipt on this Mac, read only: the launch items found
    /// must each be a direct entry of a launch folder that the package put
    /// there. Run with `--ignored`.
    #[test]
    #[ignore]
    fn installed_receipts_give_only_their_launch_items() {
        let ids = crate::process_runner::run("/usr/sbin/pkgutil", &["--pkgs".to_string()], std::time::Duration::from_secs(30)).stdout;
        let (mut packages, mut found) = (0, 0);
        for id in ids.lines().map(str::trim).filter(|id| !id.is_empty() && !id.starts_with("com.apple.")) {
            let started = std::time::Instant::now();
            let Ok(payload) = crate::pkg::payload(id) else { continue };
            packages += 1;
            for (path, folder, _) in installer_launch_items(&payload) {
                found += 1;
                assert_eq!(path.parent().unwrap(), Path::new(folder));
                assert!(payload.contains(&path));
                println!("{} -> {} ({})", id, path.display(), if path.exists() { "present" } else { "gone" });
            }
            if started.elapsed() > std::time::Duration::from_secs(20) {
                println!("{} is slow to list", id);
            }
        }
        println!("{} packages, {} launch items", packages, found);
    }

    /// Only what an installer put directly in launchd's folders is taken from
    /// its payload.
    #[test]
    fn installer_payload_gives_only_launch_items() {
        let payload: Vec<PathBuf> = [
            "/Library/LaunchDaemons/com.vendor.updater.plist",
            "/Library/PrivilegedHelperTools/com.vendor.helper",
            "/Library/LaunchAgents/nested/x.plist",
            "/Applications/Vendor.app/Contents/Info.plist",
            "/usr/local/bin/vendor",
            "/Library/Application Support/Vendor/data",
        ]
        .iter()
        .map(PathBuf::from)
        .collect();
        let found: Vec<(String, &str)> = installer_launch_items(&payload)
            .into_iter()
            .map(|(path, _, group)| (path.to_string_lossy().into_owned(), group))
            .collect();
        assert_eq!(
            found,
            vec![
                ("/Library/LaunchDaemons/com.vendor.updater.plist".to_string(), "Launch item"),
                ("/Library/PrivilegedHelperTools/com.vendor.helper".to_string(), "Privileged helper"),
            ]
        );
    }

    use super::*;

    fn app(name: &str, id: Option<&str>, path: &str) -> AppInfo {
        AppInfo { name: name.into(), path: path.into(), bundle_id: id.map(Into::into), version: None, bytes: 0 }
    }

    #[test]
    fn a_login_item_goes_by_the_apps_name() {
        assert_eq!(login_item_name("/Applications/Some \"Quoted\" App.app"), "Some \"Quoted\" App");
    }

    /// Security software is known by its bundle id or its name; other apps
    /// by the same company are not.
    #[test]
    fn managed_security_apps_are_refused() {
        assert_eq!(security_vendor(&app("Falcon", Some("com.crowdstrike.falcon.UserAgent"), "/Applications/Falcon.app")), Some("CrowdStrike"));
        assert_eq!(security_vendor(&app("Unknown", None, "/Applications/CrowdStrike Falcon.app")), Some("CrowdStrike"));
        assert_eq!(security_vendor(&app("Jamf Connect", Some("com.jamf.connect"), "/Applications/Jamf Connect.app")), Some("Jamf"));
        assert_eq!(security_vendor(&app("DingTalk", Some("com.alibaba.DingTalkMac"), "/Applications/DingTalk.app")), None);
        assert_eq!(security_vendor(&app("Microsoft Word", Some("com.microsoft.Word"), "/Applications/Microsoft Word.app")), None);
        assert!(refusal(&app("Safari", Some("com.apple.Safari"), "/Applications/Safari.app")).is_some());
        assert!(refusal(&app("Xcode", Some("com.apple.dt.Xcode"), "/Applications/Xcode.app")).is_none());
    }

    /// A program inside the bundle counts as the app running; one in a
    /// folder whose name only starts the same does not.
    #[test]
    fn an_app_is_running_when_a_program_inside_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let program = root.join("Fake.app/Contents/MacOS/fake");
        std::fs::create_dir_all(program.parent().unwrap()).unwrap();
        std::fs::copy("/bin/sleep", &program).unwrap();
        let mut child = std::process::Command::new(&program).arg("30").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let inside = running_from(&root.join("Fake.app").to_string_lossy());
        let prefix_only = running_from(&root.join("Fake.ap").to_string_lossy());
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(inside, Some(vec![child.id() as i32]));
        assert_eq!(prefix_only, Some(Vec::new()));
    }
}
