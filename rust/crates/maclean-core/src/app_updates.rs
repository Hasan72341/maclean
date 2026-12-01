//! Third-party app update checks: Sparkle feeds, App Store lookups and
//! Homebrew casks. This is a checker — it never silently installs anything.

use crate::brew::Brew;
use plist::Value;
use serde::{Deserialize, Serialize};
use serde_json::Value as JsonValue;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdate {
    pub name: String,
    pub bundle_id: Option<String>,
    pub path: String,
    pub current_version: Option<String>,
    pub latest_version: Option<String>,
    /// `sparkle`, `appStore`, or `homebrew`.
    pub source: String,
    pub action_url: Option<String>,
    pub notes: Option<String>,
    pub bytes: Option<u64>,
}

pub fn updates() -> Result<Vec<AppUpdate>, String> {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut roots = vec![PathBuf::from("/Applications")];
    let user_apps = Path::new(&home).join("Applications");
    if user_apps.is_dir() {
        roots.push(user_apps);
    }

    let mut updates = Vec::new();
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("app") {
                continue;
            }
            let Ok(value) = Value::from_file(path.join("Contents/Info.plist")) else {
                continue;
            };
            let Some(dictionary) = value.as_dictionary() else {
                continue;
            };
            let get = |key: &str| {
                dictionary
                    .get(key)
                    .and_then(Value::as_string)
                    .map(str::to_string)
            };
            let bundle_id = get("CFBundleIdentifier");
            if bundle_id.as_deref().map(|id| id.starts_with("com.apple.")).unwrap_or(false) {
                continue;
            }
            let name = get("CFBundleDisplayName")
                .or_else(|| get("CFBundleName"))
                .unwrap_or_else(|| {
                    path.file_stem()
                        .map(|stem| stem.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "App".to_string())
                });
            let current = get("CFBundleShortVersionString").or_else(|| get("CFBundleVersion"));
            if let Some(feed) = get("SUFeedURL") {
                if let Some(latest) = sparkle_latest(&feed) {
                    if let Some(current) = &current {
                        if version_is_newer(&latest, current) {
                            updates.push(AppUpdate {
                                name: name.clone(),
                                bundle_id: bundle_id.clone(),
                                path: path.to_string_lossy().into_owned(),
                                current_version: Some(current.clone()),
                                latest_version: Some(latest),
                                source: "sparkle".to_string(),
                                action_url: Some(feed),
                                notes: None,
                                bytes: directory_size(&path).ok(),
                            });
                        }
                    }
                }
            }
            let has_receipt = path.join("Contents/_MASReceipt/receipt").exists();
            if has_receipt {
                if let (Some(bundle_id), Some(current)) = (&bundle_id, &current) {
                    if let Some((latest, action)) = app_store_latest(bundle_id) {
                        if version_is_newer(&latest, current) {
                            updates.push(AppUpdate {
                                name: name.clone(),
                                bundle_id: Some(bundle_id.clone()),
                                path: path.to_string_lossy().into_owned(),
                                current_version: Some(current.clone()),
                                latest_version: Some(latest),
                                source: "appStore".to_string(),
                                action_url: action,
                                notes: None,
                                bytes: directory_size(&path).ok(),
                            });
                        }
                    }
                }
            }
        }
    }

    if let Some(brew) = Brew::locate() {
        if let Ok(outdated) = brew.outdated() {
            for cask in outdated.casks {
                updates.push(AppUpdate {
                    name: cask.display_name.clone().unwrap_or_else(|| cask.name.clone()),
                    bundle_id: None,
                    path: String::new(),
                    current_version: cask.version.clone(),
                    latest_version: cask.latest_version.clone(),
                    source: "homebrew".to_string(),
                    action_url: None,
                    notes: Some(format!("brew upgrade --cask {}", cask.name)),
                    bytes: cask.bytes,
                });
            }
        }
    }

    updates.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(updates)
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .build()
}

fn directory_size(path: &Path) -> std::io::Result<u64> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Ok(0);
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    let mut total = 0u64;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        total = total.saturating_add(directory_size(&entry.path()).unwrap_or(0));
    }
    Ok(total)
}

fn sparkle_latest(feed: &str) -> Option<String> {
    let text = agent().get(feed).call().ok()?.into_string().ok()?;
    find_between(&text, "<sparkle:shortVersionString>", "</sparkle:shortVersionString>")
        .or_else(|| find_between(&text, "<sparkle:version>", "</sparkle:version>"))
        .or_else(|| find_attribute(&text, "sparkle:shortVersionString=\""))
        .or_else(|| find_attribute(&text, "sparkle:version=\""))
}

fn app_store_latest(bundle_id: &str) -> Option<(String, Option<String>)> {
    let url = format!("https://itunes.apple.com/lookup?bundleId={bundle_id}");
    let text = agent().get(&url).call().ok()?.into_string().ok()?;
    let value: JsonValue = serde_json::from_str(&text).ok()?;
    let first = value.get("results")?.as_array()?.first()?;
    let version = first.get("version")?.as_str()?.to_string();
    let action = first
        .get("trackViewUrl")
        .and_then(JsonValue::as_str)
        .map(str::to_string);
    Some((version, action))
}

fn find_between(text: &str, start: &str, end: &str) -> Option<String> {
    let start_index = text.find(start)? + start.len();
    let rest = &text[start_index..];
    let end_index = rest.find(end)?;
    let value = rest[..end_index].trim();
    (!value.is_empty()).then(|| value.to_string())
}

fn find_attribute(text: &str, prefix: &str) -> Option<String> {
    let start = text.find(prefix)? + prefix.len();
    let rest = &text[start..];
    let end = rest.find('"')?;
    let value = rest[..end].trim();
    (!value.is_empty()).then(|| value.to_string())
}

pub fn version_is_newer(latest: &str, current: &str) -> bool {
    fn parts(version: &str) -> Vec<u64> {
        version
            .split(|character: char| !character.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect()
    }
    let latest = parts(latest);
    let current = parts(current);
    for index in 0..latest.len().max(current.len()) {
        let left = *latest.get(index).unwrap_or(&0);
        let right = *current.get(index).unwrap_or(&0);
        if left != right {
            return left > right;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_dotted_versions() {
        assert!(version_is_newer("1.2.0", "1.1.9"));
        assert!(version_is_newer("2.0", "1.99.99"));
        assert!(!version_is_newer("1.1", "1.2"));
        assert!(!version_is_newer("1.2", "1.2.0"));
    }

    #[test]
    fn reads_sparkle_versions_from_elements_and_attributes() {
        let text = r#"<item><sparkle:shortVersionString>1.4.2</sparkle:shortVersionString></item>"#;
        assert_eq!(find_between(text, "<sparkle:shortVersionString>", "</sparkle:shortVersionString>").as_deref(), Some("1.4.2"));
        let attribute = r#"<enclosure sparkle:version="9.1" />"#;
        assert_eq!(find_attribute(attribute, "sparkle:version=\"").as_deref(), Some("9.1"));
    }
}
