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
