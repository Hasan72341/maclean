use crate::date::Date;
use crate::file_sizer;
use crate::plist_reader;
use crate::process_runner;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    pub name: String,
    pub path: String,
    #[serde(rename = "bundleID", skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub bytes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_used: Option<Date>,
}

pub fn installed(home: &Path) -> Vec<InstalledApp> {
    list(&[PathBuf::from("/Applications"), home.join("Applications")])
}

pub fn list(directories: &[PathBuf]) -> Vec<InstalledApp> {
    let mut apps: Vec<InstalledApp> = Vec::new();

    for directory in directories {
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().map(|value| value != "app").unwrap_or(true) {
                continue;
            }
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_symlink() => continue,
                Err(_) => continue,
                _ => {}
            }

            let info = info_plist(&path);
            let size = file_sizer::measure(&path);
            let name = info
                .as_ref()
                .and_then(|dict| plist_reader::string("CFBundleDisplayName", dict))
                .or_else(|| {
                    info.as_ref()
                        .and_then(|dict| plist_reader::string("CFBundleName", dict))
                })
                .unwrap_or_else(|| {
                    path.file_stem()
                        .map(|value| value.to_string_lossy().into_owned())
                        .unwrap_or_default()
                });
            apps.push(InstalledApp {
                name,
                path: path.to_string_lossy().into_owned(),
                bundle_id: info
                    .as_ref()
                    .and_then(|dict| plist_reader::string("CFBundleIdentifier", dict)),
                version: info
                    .as_ref()
                    .and_then(|dict| plist_reader::string("CFBundleShortVersionString", dict)),
                bytes: size.bytes,
                last_used: None,
            });
        }
    }

    apps.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    apps
}

pub fn unused(days: i64, home: &Path) -> Vec<InstalledApp> {
    let cutoff = Date::now().adding_days(-days);
    let mut apps: Vec<InstalledApp> = installed(home)
        .into_iter()
        .filter_map(|app| {
            let last_used = last_used(Path::new(&app.path))?;
            if last_used >= cutoff {
                return None;
            }
            Some(InstalledApp {
                name: app.name,
                path: app.path,
                bundle_id: app.bundle_id,
                version: app.version,
                bytes: app.bytes,
                last_used: Some(last_used),
            })
        })
        .collect();
    apps.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    apps
}

pub fn last_used(app: &Path) -> Option<Date> {
    let result = process_runner::run(
        "/usr/bin/mdls",
        &[
            "-name".to_string(),
            "kMDItemLastUsedDate".to_string(),
            "-raw".to_string(),
            app.to_string_lossy().into_owned(),
        ],
        Duration::from_secs(5),
    );
    if result.status != 0 {
        return None;
    }
    let value = result.stdout.trim();
    if value.is_empty() || value == "(null)" {
        return None;
    }
    Date::parse_stamp(value)
}

fn info_plist(app: &Path) -> Option<plist::Dictionary> {
    plist_reader::dictionary(&app.join("Contents/Info.plist"))
}
