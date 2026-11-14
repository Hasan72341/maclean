use crate::artifact::{Artifact, ArtifactBuilder};
use crate::models::Risk;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

struct ChromiumBrowser {
    name: &'static str,
    root: &'static str,
}

const CHROMIUM_BROWSERS: [ChromiumBrowser; 5] = [
    ChromiumBrowser {
        name: "Google Chrome",
        root: "Library/Application Support/Google/Chrome",
    },
    ChromiumBrowser {
        name: "Microsoft Edge",
        root: "Library/Application Support/Microsoft Edge",
    },
    ChromiumBrowser {
        name: "Brave",
        root: "Library/Application Support/BraveSoftware/Brave-Browser",
    },
    ChromiumBrowser {
        name: "Chromium",
        root: "Library/Application Support/Chromium",
    },
    ChromiumBrowser {
        name: "Arc",
        root: "Library/Application Support/Arc/User Data",
    },
];

const CHROMIUM_FILES: [(&str, &str); 11] = [
    ("History", "Browsing history"),
    ("Top Sites", "Browsing history"),
    ("Visited Links", "Browsing history"),
    ("Cookies", "Cookies"),
    ("Network/Cookies", "Cookies"),
    ("Web Data", "Autofill"),
    ("Login Data", "Saved passwords"),
    ("Current Session", "Session data"),
    ("Current Tabs", "Session data"),
    ("Last Session", "Session data"),
    ("Last Tabs", "Session data"),
];

const FIREFOX_FILES: [(&str, &str); 6] = [
    ("places.sqlite", "Browsing history"),
    ("cookies.sqlite", "Cookies"),
    ("formhistory.sqlite", "Autofill"),
    ("logins.json", "Saved passwords"),
    ("sessionstore.jsonlz4", "Session data"),
    ("downloads.sqlite", "Downloads history"),
];

const SAFARI_FILES: [(&str, &str); 6] = [
    ("History.db", "Browsing history"),
    ("Cookies.binarycookies", "Cookies"),
    ("Downloads.plist", "Downloads history"),
    ("RecentlyClosedTabs.plist", "Session data"),
    ("LocalStorage", "Website data"),
    ("Databases", "Website data"),
];

pub fn scan(home: &Path) -> Vec<Artifact> {
    let mut artifacts: Vec<Artifact> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let mut add = |path: &Path, root: &Path, group: &str, detail: &str| {
        let path_text = path.to_string_lossy().into_owned();
        if !seen.insert(path_text.clone()) {
            return;
        }
        if let Some(artifact) = ArtifactBuilder::make(
            &path_text,
            &root.to_string_lossy(),
            group,
            detail,
            Risk::Caution,
            false,
        ) {
            artifacts.push(artifact);
        }
    };

    for browser in CHROMIUM_BROWSERS {
        let root = home.join(browser.root);
        if !root.exists() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&root) else {
            continue;
        };
        let mut profiles: Vec<PathBuf> = Vec::new();
        if root.join("History").exists() {
            profiles.push(root.clone());
        }
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with("._") {
                continue;
            }
            if !path.is_dir() {
                continue;
            }
            if path.join("History").exists() || path.join("Cookies").exists() {
                profiles.push(path);
            }
        }

        for profile in profiles {
            let profile_name = profile
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            for (relative, group) in CHROMIUM_FILES {
                let path = profile.join(relative);
                let parent = path.parent().unwrap_or(&profile);
                add(
                    &path,
                    parent,
                    group,
                    &format!("{} · {}", browser.name, profile_name),
                );
            }
        }
    }

    let firefox_root = home.join("Library/Application Support/Firefox/Profiles");
    if let Ok(profiles) = fs::read_dir(&firefox_root) {
        for profile in profiles.flatten() {
            let profile = profile.path();
            if profile
                .file_name()
                .map(|name| name.to_string_lossy().starts_with("._"))
                .unwrap_or(false)
            {
                continue;
            }
            let profile_name = profile
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            for (relative, group) in FIREFOX_FILES {
                add(
                    &profile.join(relative),
                    &profile,
                    group,
                    &format!("Firefox · {}", profile_name),
                );
            }
        }
    }

    let safari_root = home.join("Library/Safari");
    for (relative, group) in SAFARI_FILES {
        add(&safari_root.join(relative), &safari_root, group, "Safari");
    }

    let shared = home.join("Library/Application Support/com.apple.sharedfilelist");
    if let Ok(entries) = fs::read_dir(&shared) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("._") {
                continue;
            }
            if name.contains("LSSharedFileList.Recent") {
                add(
                    &entry.path(),
                    &shared,
                    "Recent items",
                    "macOS shared file list",
                );
            }
        }
    }

    let recent = home.join("Library/Preferences/com.apple.recentitems.plist");
    if let Some(parent) = recent.parent() {
        add(&recent, parent, "Recent items", "macOS recent items");
    }

    artifacts.sort_by(|lhs, rhs| {
        rhs.bytes
            .cmp(&lhs.bytes)
            .then_with(|| lhs.path.cmp(&rhs.path))
    });
    artifacts
}
