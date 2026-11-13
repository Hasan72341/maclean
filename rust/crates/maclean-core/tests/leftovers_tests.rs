mod common;

use common::{plist, set_mtime, Sandbox};
use maclean_core::artifact::ArtifactCleaner;
use maclean_core::date::Date;
use maclean_core::leftovers::{self, AppIdentity, Relation};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

fn file(home: &Path, relative: &str, bytes: usize, modified: Option<Date>) -> PathBuf {
    let url = common::write(home, relative, bytes);
    if let Some(date) = modified {
        backdate(home, &url, date);
    }
    url
}

fn backdate(home: &Path, url: &Path, date: Date) {
    let mut current = url.to_path_buf();
    while current.to_string_lossy().len() > home.to_string_lossy().len() {
        let Some(parent) = current.parent() else {
            break;
        };
        if parent
            .file_name()
            .map(|name| name == "Library")
            .unwrap_or(false)
        {
            break;
        }
        set_mtime(&current, date);
        current = parent.to_path_buf();
    }
}

fn app(home: &Path, name: &str, id: &str, helpers: &[&str]) -> String {
    let relative = format!("Applications/{}.app", name);
    plist(
        &home.join(&relative).join("Contents/Info.plist"),
        &[
            ("CFBundleIdentifier", id),
            ("CFBundleExecutable", name),
            ("CFBundleName", name),
        ],
    );
    for helper in helpers {
        plist(
            &home.join(&relative).join(format!(
                "Contents/Library/LoginItems/{}.app/Contents/Info.plist",
                helper
            )),
            &[("CFBundleIdentifier", helper)],
        );
    }
    home.join(&relative).to_string_lossy().into_owned()
}

#[test]
fn identity_reads_nested_helpers() {
    let box_home = Sandbox::new();
    let path = app(
        &box_home.home,
        "Widget",
        "com.acme.widget",
        &["com.acme.widget.LaunchHelper", "com.acme.agent"],
    );
    let identity = AppIdentity::read(&path, "Widget", None);

    assert_eq!(identity.main_id(), Some("com.acme.widget"));
    assert!(identity.bundle_ids.contains(&"com.acme.agent".to_string()));
    assert_eq!(identity.executable.as_deref(), Some("Widget"));
}

#[test]
fn relation_classifies_suffixes() {
    assert_eq!(
        leftovers::relation("com.acme.app", "com.acme.app"),
        Some(Relation::Exact)
    );
    assert_eq!(
        leftovers::relation("com.acme.app.ShipIt", "com.acme.app"),
        Some(Relation::Longer)
    );
    assert_eq!(
        leftovers::relation(
            "com.acme.app.AC8274AA-DDC4-5981-9FAA-5E94EAAB459C",
            "com.acme.app"
        ),
        Some(Relation::Longer)
    );
    assert_eq!(
        leftovers::relation("com.acme.application", "com.acme.app"),
        None
    );
}

#[test]
fn find_matches_ids_helpers_crashes_and_skips_team_containers() {
    let box_home = Sandbox::new();
    let home = box_home.home.clone();
    let path = app(&home, "Widget", "com.acme.widget", &["com.acme.agent"]);
    file(&home, "Library/Preferences/com.acme.widget.plist", 64, None);
    file(
        &home,
        "Library/Preferences/ByHost/com.acme.widget.AC8274AA-DDC4-5981-9FAA-5E94EAAB459C.plist",
        64,
        None,
    );
    file(
        &home,
        "Library/Caches/com.acme.widget.ShipIt/update.zip",
        64,
        None,
    );
    file(&home, "Library/Containers/com.acme.agent/Data/x", 64, None);
    file(
        &home,
        "Library/Group Containers/ABCDE12345.com.acme.widget.shared/db",
        64,
        None,
    );
    file(
        &home,
        "Library/Group Containers/ABCDE12345.Office/db",
        64,
        None,
    );
    file(
        &home,
        "Library/Logs/DiagnosticReports/Widget-2026-10-01-101010.ips",
        64,
        None,
    );
    file(
        &home,
        "Library/Preferences/com.acme.widgetpro.plist",
        64,
        None,
    );
    file(
        &home,
        "Library/Preferences/com.acme.widget.anything.plist",
        64,
        None,
    );
    file(
        &home,
        "Library/Preferences/com.acme.widget.lite.plist",
        64,
        None,
    );
    file(
        &home,
        "Library/Containers/com.acme.widget.lite.share/Data/x",
        64,
        None,
    );
    file(
        &home,
        "Library/Application Support/Widget/state.json",
        64,
        None,
    );

    let identity = AppIdentity::read(&path, "Widget", None);
    let is_other = |id: &str| id == "com.acme.widget.lite";
    let found = leftovers::find(&identity, "Widget", &home, Some(&is_other));
    let names: HashSet<String> = found
        .iter()
        .filter_map(|artifact| {
            Path::new(&artifact.path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect();

    assert!(names.contains("com.acme.widget.plist"));
    assert!(names.contains("com.acme.widget.AC8274AA-DDC4-5981-9FAA-5E94EAAB459C.plist"));
    assert!(names.contains("com.acme.widget.ShipIt"));
    assert!(names.contains("com.acme.agent"));
    assert!(names.contains("ABCDE12345.com.acme.widget.shared"));
    assert!(names.contains("Widget-2026-10-01-101010.ips"));
    assert!(!names.contains("ABCDE12345.Office"));
    assert!(!names.contains("com.acme.widgetpro.plist"));
    assert!(!names.contains("com.acme.widget.lite.plist"));
    assert!(!names.contains("com.acme.widget.lite.share"));
    assert!(names.contains("com.acme.widget.anything.plist"));

    let auto: HashMap<String, bool> = found
        .iter()
        .map(|artifact| {
            (
                Path::new(&artifact.path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                artifact.autoselect,
            )
        })
        .collect();
    assert_eq!(auto.get("com.acme.widget.plist"), Some(&true));
    assert_eq!(auto.get("com.acme.widget.anything.plist"), Some(&true));
    assert_eq!(auto.get("Widget"), Some(&false));
    assert_eq!(auto.get("ABCDE12345.com.acme.widget.shared"), Some(&false));
}

#[test]
fn orphans_group_by_app_and_skip_installed_apple() {
    let box_home = Sandbox::new();
    let home = box_home.home.clone();
    let old = Date::now().adding_days(-90);
    file(
        &home,
        "Library/Application Support/com.gone.editor/data.db",
        4096,
        Some(old),
    );
    file(
        &home,
        "Library/Preferences/com.gone.editor.plist",
        64,
        Some(old),
    );
    file(
        &home,
        "Library/Caches/com.gone.editor.helper/c",
        64,
        Some(old),
    );
    file(
        &home,
        "Library/Containers/com.gone.editor/Data/x",
        64,
        Some(old),
    );
    file(&home, "Library/Preferences/com.kept.app.plist", 64, None);
    file(
        &home,
        "Library/Preferences/com.kept.app.helper.plist",
        64,
        None,
    );
    file(
        &home,
        "Library/Preferences/com.apple.finder.plist",
        64,
        None,
    );
    file(&home, "Library/Caches/com.google/x", 64, None);
    file(
        &home,
        "Library/Preferences/com.kept.other.plist",
        64,
        Some(old),
    );
    file(
        &home,
        "Library/Preferences/com.registered.tool.plist",
        64,
        Some(old),
    );
    file(
        &home,
        "Library/Caches/com.registered.tool.cache/x",
        64,
        Some(old),
    );
    file(
        &home,
        "Library/Preferences/com.github.someone.thing.plist",
        64,
        Some(old),
    );

    let installed: HashSet<String> = ["com.kept.app", "com.github.other.app"]
        .iter()
        .map(|id| id.to_string())
        .collect();
    let is_installed = |id: &str| id == "com.registered.tool";
    let groups = leftovers::orphans(&installed, Some(&is_installed), true, &home, Date::now());
    let ids: HashSet<String> = groups.iter().map(|group| group.app_id.clone()).collect();

    assert!(ids.contains("com.gone.editor"));
    assert!(!ids.contains("com.gone.editor.helper"));
    assert!(!ids.iter().any(|id| id.starts_with("com.kept.app")));
    assert!(!ids.iter().any(|id| id.starts_with("com.apple")));
    assert!(!ids.contains("com.google"));

    let editor = groups
        .iter()
        .find(|group| group.app_id == "com.gone.editor")
        .expect("editor group");
    assert_eq!(editor.items.len(), 4);
    assert_eq!(editor.confidence, leftovers::Confidence::High);
    assert!(!editor.vendor_installed);

    assert!(!ids.iter().any(|id| id.starts_with("com.registered.tool")));
    let shared = groups
        .iter()
        .find(|group| group.app_id == "com.github.someone.thing")
        .expect("shared group");
    assert!(!shared.vendor_installed);

    let other = groups
        .iter()
        .find(|group| group.app_id == "com.kept.other")
        .expect("other group");
    assert!(other.vendor_installed);
    assert!(other.confidence < editor.confidence);
}

#[test]
fn trashed_app_raises_confidence_and_names_group() {
    let box_home = Sandbox::new();
    let home = box_home.home.clone();
    plist(
        &home.join(".Trash/Sketchy Pad.app/Contents/Info.plist"),
        &[("CFBundleIdentifier", "io.sketchy.pad")],
    );
    file(&home, "Library/Preferences/io.sketchy.pad.plist", 64, None);

    let groups = leftovers::orphans(&HashSet::new(), None, true, &home, Date::now());
    let group = groups
        .iter()
        .find(|group| group.app_id == "io.sketchy.pad")
        .expect("sketchy group");

    assert!(group.trashed_app.is_some());
    assert_eq!(group.display_name, "Sketchy Pad");
    assert!(group.confidence >= leftovers::Confidence::Medium);
}

#[test]
fn orphan_items_clean_through_artifact_cleaner() {
    let box_home = Sandbox::new();
    let home = box_home.home.clone();
    let old = Date::now().adding_days(-60);
    file(
        &home,
        "Library/Preferences/com.gone.tool.plist",
        64,
        Some(old),
    );
    file(&home, "Library/Caches/com.gone.tool/blob", 2048, Some(old));
    let groups = leftovers::orphans(&HashSet::new(), None, true, &home, Date::now());
    let group = groups
        .iter()
        .find(|group| group.app_id == "com.gone.tool")
        .expect("gone tool group");

    let result = ArtifactCleaner::new(home.clone()).clean(&group.items, true, true, true);
    assert!(result.failed.is_empty());
    assert!(result.skipped.is_empty());
    assert_eq!(result.deleted.len(), group.items.len());
    for item in &group.items {
        assert!(!Path::new(&item.path).exists());
    }
}

#[test]
fn display_name_skips_generic_tails() {
    assert_eq!(
        leftovers::display_name("com.figma.desktop", None, &[]),
        "Figma"
    );
    assert_eq!(leftovers::display_name("jan.ai.app", None, &[]), "Jan");
}
