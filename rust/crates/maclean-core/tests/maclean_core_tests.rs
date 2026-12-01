mod common;

use common::{set_mode, set_mtime, write, write_filled, Sandbox};
use maclean_core::app_catalog;
use maclean_core::artifact::{Artifact, ArtifactBuilder, ArtifactCleaner};
use maclean_core::cleaner::{CleanOptions, Cleaner};
use maclean_core::cloud;
use maclean_core::date::Date;
use maclean_core::disk_images;
use maclean_core::file_sizer;
use maclean_core::models::{JunkCategory, JunkItem, Risk, ScanReport};
use maclean_core::rules;
use maclean_core::scanner::JunkScanner;
use maclean_core::uninstaller::{self, AppInfo};
use std::collections::HashSet;
use std::path::Path;

fn categories(values: &[JunkCategory]) -> HashSet<JunkCategory> {
    values.iter().copied().collect()
}

fn scanner(home: &Path) -> JunkScanner {
    JunkScanner::new(home.to_path_buf(), false, 500 * 1024 * 1024)
}

#[test]
fn scan_measures_cache_directories() {
    common::init();
    let box_home = Sandbox::new();
    write(
        &box_home.home,
        "Library/Caches/com.example.app/blob.bin",
        100,
    );
    write(
        &box_home.home,
        "Library/Caches/com.example.app/nested/more.bin",
        50,
    );

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);

    assert_eq!(report.items.len(), 1);
    let item = &report.items[0];
    assert_eq!(item.rule_id, "user-caches");
    assert_eq!(item.category, JunkCategory::System);
    assert_eq!(item.files, 2);
    assert!(item.bytes >= 150);
    assert!(item.autoselect);
    assert!(item.path.ends_with("Library/Caches/com.example.app"));
}

#[test]
fn browser_caches_are_separate_from_user_caches() {
    common::init();
    let box_home = Sandbox::new();
    write(
        &box_home.home,
        "Library/Caches/Google/Chrome/Default/Cache/data.bin",
        200,
    );

    let system = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    assert!(system.items.is_empty());

    let browser = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::Browser])), 0);
    // While Chrome runs, its cache waits for a later clean.
    let chrome = rules::rule("chrome-cache").unwrap();
    let open = maclean_core::in_use::InUse::now().unwrap().running_owner(&chrome.owners);
    if open.is_some() {
        assert!(browser.items.is_empty());
    } else {
        assert_eq!(browser.items.len(), 1);
        assert_eq!(browser.items[0].rule_id, "chrome-cache");
    }
}

#[test]
fn symlinks_are_skipped() {
    common::init();
    let box_home = Sandbox::new();
    let outside = box_home.home.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("big.bin"), vec![1u8; 4096]).unwrap();

    let link = box_home.home.join("Library/Caches/com.example.app");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&outside, &link).unwrap();

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    assert!(report.items.is_empty());
}

#[test]
fn user_trash_is_scanned() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, ".Trash/old.bin", 300);

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::Trash])), 0);
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].rule_id, "user-trash");
}

#[test]
fn large_files_threshold() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Downloads/big.bin", 2 * 1024 * 1024);
    write(&box_home.home, "Downloads/small.bin", 1024);

    let scanner = JunkScanner::new(box_home.home.clone(), false, 1024 * 1024);
    let report = scanner.scan(Some(&categories(&[JunkCategory::Large])), 0);

    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].rule_id, "large-downloads");
    assert!(report.items[0].path.ends_with("big.bin"));
}

#[test]
fn min_size_filters_items() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Caches/small.app/a.bin", 100);

    let report =
        scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 10 * 1024 * 1024);
    assert!(report.items.is_empty());
}

#[test]
fn scans_sandbox_container_caches() {
    common::init();
    let box_home = Sandbox::new();
    write(
        &box_home.home,
        "Library/Containers/com.example.app/Data/Library/Caches/com.example.cache/blob.bin",
        128,
    );

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let item = report
        .items
        .iter()
        .find(|item| item.rule_id == "sandbox-container-caches")
        .expect("sandbox cache");
    assert!(item.path.ends_with("Caches/com.example.cache"));
    assert_eq!(item.category, JunkCategory::System);
}

#[test]
fn unreadable_directory_is_skipped() {
    common::init();
    let box_home = Sandbox::new();
    let directory = box_home.home.join("Library/Caches/locked.app");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("blob.bin"), vec![0x41u8; 128]).unwrap();
    set_mode(&directory, 0o000);

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    set_mode(&directory, 0o755);

    assert!(!report
        .items
        .iter()
        .any(|item| item.path.ends_with("locked.app")));
}

fn item(rule_id: &str) -> JunkItem {
    let rule = rules::rule(rule_id).expect("rule");
    JunkItem {
        path: "/tmp/unused".to_string(),
        bytes: 1,
        files: 1,
        rule_id: rule.id,
        rule_title: rule.title,
        category: rule.category,
        risk: rule.risk,
        autoselect: rule.autoselect,
        requires_root: rule.requires_root,
        is_directory: false,
        modified: None,
        device: None,
        inode: None,
        partial: false,
    }
}

#[test]
fn dry_run_does_not_delete_anything() {
    common::init();
    let box_home = Sandbox::new();
    write(
        &box_home.home,
        "Library/Caches/com.example.app/blob.bin",
        100,
    );
    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let target = report.items[0].path.clone();

    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &report.items,
        &CleanOptions {
            apply: false,
            permanent: true,
            ..CleanOptions::default()
        },
    );

    assert_eq!(result.planned.len(), 1);
    assert!(result.deleted.is_empty());
    assert!(Path::new(&target).exists());
}

#[test]
fn permanent_delete_removes_item() {
    common::init();
    let box_home = Sandbox::new();
    write(
        &box_home.home,
        "Library/Caches/com.example.app/blob.bin",
        100,
    );
    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let target = report.items[0].path.clone();

    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &report.items,
        &CleanOptions {
            apply: true,
            permanent: true,
            ..CleanOptions::default()
        },
    );

    assert_eq!(result.deleted.len(), 1);
    assert!(!Path::new(&target).exists());
}

#[test]
fn cleaner_refuses_paths_outside_rule_roots() {
    common::init();
    common::init();
    let box_home = Sandbox::new();
    let rule = rules::rule("user-caches").unwrap();
    let dangerous = JunkItem {
        path: "/etc/hosts".to_string(),
        bytes: 1,
        files: 1,
        rule_id: rule.id,
        rule_title: rule.title,
        category: rule.category,
        risk: rule.risk,
        autoselect: true,
        requires_root: false,
        is_directory: false,
        modified: None,
        device: None,
        inode: None,
        partial: false,
    };

    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &[dangerous],
        &CleanOptions {
            apply: true,
            permanent: true,
            ..CleanOptions::default()
        },
    );

    assert_eq!(result.skipped.len(), 1);
    assert!(result.deleted.is_empty());
    assert!(result.failed.is_empty());
}

#[test]
fn whole_directory_rules_can_delete_the_root() {
    common::init();
    let box_home = Sandbox::new();
    let cache = box_home.home.join(".npm/_cacache");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("index.bin"), vec![3u8; 256]).unwrap();

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::Dev])), 0);
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].rule_id, "npm-cache");

    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &report.items,
        &CleanOptions {
            apply: true,
            permanent: true,
            ..CleanOptions::default()
        },
    );

    assert_eq!(result.deleted.len(), 1);
    assert!(result.skipped.is_empty());
    assert!(!cache.exists());
}

#[test]
fn cleaner_refuses_changed_identity() {
    common::init();
    let box_home = Sandbox::new();
    let directory = box_home.home.join("Library/Caches/com.example.app");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("old.bin"), vec![0x41u8; 100]).unwrap();

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let item = report
        .items
        .iter()
        .find(|item| item.path.ends_with("com.example.app"))
        .unwrap()
        .clone();

    let backup = box_home.home.join("Library/Caches/com.example.backup");
    std::fs::rename(&directory, &backup).unwrap();
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("new.bin"), vec![0x42u8; 100]).unwrap();

    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &[item],
        &CleanOptions {
            apply: true,
            permanent: true,
            ..CleanOptions::default()
        },
    );

    assert_eq!(result.skipped.len(), 1);
    assert!(result.deleted.is_empty());
    assert!(result.skipped[0].reason.contains("changed"));
    assert!(directory.join("new.bin").exists());
}

#[test]
fn unicode_and_newline_path_cleanup() {
    common::init();
    let box_home = Sandbox::new();
    let directory = box_home.home.join("Library/Caches/应用 数据/line\nbreak");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("café 文件.bin"), vec![0x41u8; 4096]).unwrap();

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let item = report
        .items
        .iter()
        .find(|item| item.path.contains("应用 数据"))
        .unwrap()
        .clone();
    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &[item],
        &CleanOptions {
            apply: true,
            permanent: true,
            ..CleanOptions::default()
        },
    );

    assert_eq!(result.deleted.len(), 1);
    assert!(!directory.exists());
}

#[test]
fn permission_denied_cleanup_fails_safely() {
    common::init();
    let box_home = Sandbox::new();
    let directory = box_home.home.join("Library/Caches/locked.app");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("blob.bin"), vec![0x41u8; 4096]).unwrap();

    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let item = report
        .items
        .iter()
        .find(|item| item.path.ends_with("locked.app"))
        .unwrap()
        .clone();

    set_mode(&directory, 0o000);
    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &[item],
        &CleanOptions {
            apply: true,
            permanent: true,
            ..CleanOptions::default()
        },
    );
    set_mode(&directory, 0o755);

    assert_eq!(result.failed.len() + result.skipped.len(), 1);
    assert!(directory.exists());
}

#[test]
fn trash_contents_are_deleted_permanently_in_trash_mode() {
    common::init();
    let box_home = Sandbox::new();
    let file = write(&box_home.home, ".Trash/old.bin", 10);
    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::Trash])), 0);

    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &report.items,
        &CleanOptions {
            apply: true,
            permanent: false,
            ..CleanOptions::default()
        },
    );

    assert_eq!(result.deleted.len(), 1);
    assert!(result.moved_to_trash.is_empty());
    assert!(!file.exists());
}

#[test]
fn selection_honors_autoselect_caution_and_scan_only() {
    common::init();
    let report = ScanReport::new(vec![
        item("user-caches"),
        item("xcode-archives"),
        item("large-downloads"),
    ]);

    let conservative = CleanOptions::default().select(&report);
    let ids: Vec<&str> = conservative
        .iter()
        .map(|item| item.rule_id.as_str())
        .collect();
    assert_eq!(ids, vec!["user-caches"]);

    let caution = CleanOptions {
        include_caution: true,
        ..CleanOptions::default()
    }
    .select(&report);
    let ids: Vec<&str> = caution.iter().map(|item| item.rule_id.as_str()).collect();
    assert_eq!(ids, vec!["user-caches", "xcode-archives"]);

    let large = CleanOptions {
        include_caution: true,
        categories: Some(categories(&[JunkCategory::Large])),
        ..CleanOptions::default()
    }
    .select(&report);
    let ids: Vec<&str> = large.iter().map(|item| item.rule_id.as_str()).collect();
    assert_eq!(ids, vec!["large-downloads"]);
}

#[test]
fn file_sizer_counts_nested_files() {
    let box_home = Sandbox::new();
    let root = box_home.home.join("dir");
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::write(root.join("a.bin"), vec![0u8; 64]).unwrap();
    std::fs::write(root.join("nested/b.bin"), vec![0u8; 32]).unwrap();

    let size = file_sizer::measure(&root);

    assert!(size.is_directory);
    assert_eq!(size.files, 2);
    assert!(size.bytes >= 96);
}

#[test]
fn file_sizer_detects_symbolic_links() {
    let box_home = Sandbox::new();
    let target = box_home.home.join("target");
    std::fs::create_dir_all(&target).unwrap();
    let link = box_home.home.join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    let size = file_sizer::measure(&link);

    assert!(size.is_symbolic_link);
    assert_eq!(size.bytes, 0);
}

#[test]
fn file_sizer_counts_hard_links_once() {
    let box_home = Sandbox::new();
    let directory = box_home.home.join("hardlinks");
    std::fs::create_dir_all(&directory).unwrap();
    let original = directory.join("original.bin");
    let link = directory.join("link.bin");
    std::fs::write(&original, vec![0x41u8; 1024 * 1024]).unwrap();
    std::fs::hard_link(&original, &link).unwrap();

    let size = file_sizer::measure(&directory);

    assert_eq!(size.files, 2);
    assert!(
        size.bytes < 1_500_000,
        "hard-linked data must not be counted twice"
    );
}

#[test]
fn file_sizer_handles_unicode_and_newlines() {
    let box_home = Sandbox::new();
    let directory = box_home.home.join("Unicode 数据/line\nbreak");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("café 文件.bin"), vec![0x41u8; 128]).unwrap();

    let size = file_sizer::measure(&directory);
    assert_eq!(size.files, 1);
    assert!(size.bytes > 0);
}

#[test]
fn app_catalog_reads_bundle_metadata() {
    let box_home = Sandbox::new();
    let apps = box_home.home.join("Applications");
    let bundle = apps.join("Sample.app");
    let contents = bundle.join("Contents");
    std::fs::create_dir_all(&contents).unwrap();
    common::plist(
        &contents.join("Info.plist"),
        &[
            ("CFBundleIdentifier", "com.example.sample"),
            ("CFBundleShortVersionString", "1.2.3"),
            ("CFBundleName", "Sample"),
        ],
    );
    std::fs::write(bundle.join("binary"), vec![7u8; 128]).unwrap();

    let listed = app_catalog::list(&[apps]);

    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].bundle_id.as_deref(), Some("com.example.sample"));
    assert_eq!(listed[0].version.as_deref(), Some("1.2.3"));
    assert_eq!(listed[0].name, "Sample");
    assert!(listed[0].bytes > 0);
    let _ = app_catalog::installed(&box_home.home);
}

#[test]
fn rule_identifiers_are_unique() {
    let ids: Vec<&str> = rules::bundled()
        .iter()
        .map(|rule| rule.id.as_str())
        .collect();
    let unique: HashSet<&str> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len());
}

#[test]
fn every_junk_category_has_rules() {
    for category in JunkCategory::ALL {
        assert!(
            rules::bundled()
                .iter()
                .any(|rule| rule.category == category),
            "missing rules for {}",
            category.raw_value()
        );
    }
}

#[test]
fn artifact_cleaner_deletes_inside_allowed_root() {
    let box_home = Sandbox::new();
    let file = write(
        &box_home.home,
        "Library/Caches/com.example.app/blob.bin",
        100,
    );
    let artifact = ArtifactBuilder::make(
        &file.to_string_lossy(),
        &file.parent().unwrap().to_string_lossy(),
        "Cache",
        "",
        Risk::Caution,
        true,
    )
    .expect("artifact");

    let result = ArtifactCleaner::new(box_home.home.clone()).clean(&[artifact], true, true, true);

    assert_eq!(result.deleted.len(), 1);
    assert!(!file.exists());
}

#[test]
fn caution_items_require_opt_in() {
    let box_home = Sandbox::new();
    let file = write(&box_home.home, "Library/Safari/History.db", 100);
    let artifact = ArtifactBuilder::make(
        &file.to_string_lossy(),
        &file.parent().unwrap().to_string_lossy(),
        "Browsing history",
        "",
        Risk::Caution,
        false,
    )
    .expect("artifact");

    let conservative = ArtifactCleaner::new(box_home.home.clone()).clean(
        std::slice::from_ref(&artifact),
        true,
        true,
        false,
    );
    assert!(conservative.planned.is_empty());
    assert!(file.exists());

    let opted_in = ArtifactCleaner::new(box_home.home.clone()).clean(&[artifact], true, true, true);
    assert_eq!(opted_in.deleted.len(), 1);
}

#[test]
fn artifact_cleaner_rejects_forbidden_root() {
    let box_home = Sandbox::new();
    let artifact = Artifact {
        path: "/etc/hosts".to_string(),
        bytes: 1,
        files: 1,
        group: "test".to_string(),
        detail: String::new(),
        risk: Risk::Caution,
        autoselect: true,
        allowed_root: "/etc".to_string(),
        is_directory: false,
        modified: None,
        device: None,
        inode: None,
    };

    let result = ArtifactCleaner::new(box_home.home.clone()).clean(&[artifact], true, true, true);

    assert_eq!(result.skipped.len(), 1);
    assert!(result.deleted.is_empty());
    assert!(Path::new("/etc/hosts").exists());
}

#[test]
fn uninstaller_plan_includes_app_bundle_and_leftovers() {
    common::init();
    let box_home = Sandbox::new();
    let bundle = box_home.home.join("Applications/Sample.app");
    common::plist(
        &bundle.join("Contents/Info.plist"),
        &[
            ("CFBundleIdentifier", "com.example.sample"),
            ("CFBundleExecutable", "Sample"),
            ("CFBundleName", "Sample"),
        ],
    );

    write(
        &box_home.home,
        "Library/Caches/com.example.sample/blob.bin",
        100,
    );
    write(
        &box_home.home,
        "Library/Preferences/com.example.sample.plist",
        20,
    );
    write(
        &box_home.home,
        "Library/Containers/com.example.sample/Data/file.bin",
        30,
    );
    write(
        &box_home.home,
        "Library/Application Support/com.example.sample/data.bin",
        40,
    );
    common::plist(
        &box_home
            .home
            .join("Library/LaunchAgents/com.example.sample.agent.plist"),
        &[
            ("Label", "com.example.sample.agent"),
            ("Program", "/Applications/Sample.app/Contents/MacOS/Sample"),
        ],
    );

    let app = AppInfo {
        name: "Sample".to_string(),
        path: bundle.to_string_lossy().into_owned(),
        bundle_id: Some("com.example.sample".to_string()),
        version: Some("1.0".to_string()),
        bytes: 0,
    };
    let plan = uninstaller::plan(&app, &box_home.home);
    let paths: Vec<&str> = plan.iter().map(|artifact| artifact.path.as_str()).collect();

    assert!(paths
        .iter()
        .any(|path| path.ends_with("Applications/Sample.app")));
    assert!(paths
        .iter()
        .any(|path| path.ends_with("Library/Caches/com.example.sample")));
    assert!(paths
        .iter()
        .any(|path| path.ends_with("Library/Preferences/com.example.sample.plist")));
    assert!(paths
        .iter()
        .any(|path| path.ends_with("Library/Containers/com.example.sample")));
    assert!(paths
        .iter()
        .any(|path| path.ends_with("Library/LaunchAgents/com.example.sample.agent.plist")));
    assert!(plan
        .iter()
        .all(|artifact| !artifact.allowed_root.is_empty()));
}

#[test]
fn disk_image_scanner_finds_old_large_disk_image() {
    let box_home = Sandbox::new();
    let url = write(&box_home.home, "Downloads/old.dmg", 2 * 1024 * 1024);
    set_mtime(&url, Date::now().adding_days(-90));

    let artifacts = disk_images::scan(&box_home.home, None, 30, 1024 * 1024);

    assert_eq!(artifacts.len(), 1);
    assert_eq!(artifacts[0].group, "Unused disk image");
    assert!(artifacts[0].path.ends_with("old.dmg"));
}

#[test]
fn disk_image_scanner_ignores_recent_disk_image() {
    let box_home = Sandbox::new();
    write(&box_home.home, "Downloads/new.dmg", 2 * 1024 * 1024);

    let artifacts = disk_images::scan(&box_home.home, None, 30, 1024 * 1024);
    assert!(artifacts.is_empty());
}

#[test]
fn cloud_scanner_reports_local_cloud_folder() {
    let box_home = Sandbox::new();
    let dropbox = box_home.home.join("Dropbox");
    std::fs::create_dir_all(&dropbox).unwrap();
    write_filled(&dropbox, "big.bin", 4096, 0x4c);

    let scan = cloud::scan(&box_home.home, 1024);

    assert!(scan
        .locations
        .iter()
        .any(|location| location.name == "Dropbox"));
    assert!(scan
        .large_files
        .iter()
        .any(|file| file.path.ends_with("Dropbox/big.bin")));
}

#[test]
fn cleanup_history_is_never_listed_as_logs() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Logs/mole/operations.log", 100);
    write(&box_home.home, "Library/Logs/maclean/deletions.log", 100);
    write(&box_home.home, "Library/Logs/com.example.app/old.log", 100);
    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let logs: Vec<&str> = report.items.iter().filter(|item| item.rule_id == "user-logs").map(|item| item.path.as_str()).collect();
    assert!(logs.iter().any(|path| path.ends_with("com.example.app")), "{:?}", logs);
    assert!(!logs.iter().any(|path| path.ends_with("/mole") || path.ends_with("/maclean")), "{:?}", logs);
}

/// Cloud and Office caches are their own group, as Mole's "Cloud & Office"
/// section, and are not listed again under User caches.
#[test]
fn cloud_and_office_caches_are_one_group_listed_once() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Caches/com.microsoft.Word/a.bin", 100);
    write(&box_home.home, "Library/Caches/com.dropbox.alpha/b.bin", 100);
    write(&box_home.home, "Library/Caches/com.example.app/c.bin", 100);
    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    let rule_of = |suffix: &str| {
        let found: Vec<&str> = report.items.iter().filter(|item| item.path.ends_with(suffix)).map(|item| item.rule_id.as_str()).collect();
        found
    };
    assert_eq!(rule_of("com.microsoft.Word"), vec![rules::CLOUD_OFFICE_RULE]);
    assert_eq!(rule_of("com.dropbox.alpha"), vec![rules::CLOUD_OFFICE_RULE]);
    assert_eq!(rule_of("com.example.app"), vec!["user-caches"]);
}

/// MOLE_CLOUD_OFFICE_SECTION_BUDGET_SEC bounds that group's scan: once it
/// has run out, the remaining caches are left out rather than measured.
#[test]
fn the_cloud_and_office_budget_stops_the_scan() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Caches/com.microsoft.Excel/a.bin", 100);
    std::env::set_var("MOLE_CLOUD_OFFICE_SECTION_BUDGET_SEC", "0.000001");
    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    std::env::remove_var("MOLE_CLOUD_OFFICE_SECTION_BUDGET_SEC");
    assert!(!report.items.iter().any(|item| item.path.ends_with("com.microsoft.Excel")), "{:?}", report.items);
    assert_eq!(report.timed_out, vec!["Cloud & Office caches".to_string()]);
}

/// A cache with a file open in it is left for a later clean; the idle one
/// beside it is removed.
#[test]
fn a_cache_in_use_is_left_and_an_idle_one_is_cleaned() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Caches/com.example.held/live.sqlite", 100);
    write(&box_home.home, "Library/Caches/com.example.idle/blob.bin", 100);
    let held = box_home.home.join("Library/Caches/com.example.held/live.sqlite");
    let _open = std::fs::File::open(&held).unwrap();
    let report = scanner(&box_home.home).scan(Some(&categories(&[JunkCategory::System])), 0);
    assert_eq!(report.items.len(), 2);

    let result = Cleaner::new(box_home.home.clone(), false).clean(
        &report.items,
        &CleanOptions { apply: true, permanent: true, ..CleanOptions::default() },
    );

    assert_eq!(result.deleted.len(), 1, "{:?}", result.skipped);
    assert!(result.deleted[0].path.ends_with("com.example.idle"));
    assert_eq!(result.skipped.len(), 1);
    assert!(result.skipped[0].reason.contains("in use by"), "{}", result.skipped[0].reason);
    assert!(held.exists());
}

fn owned_rule(owners: Vec<String>, min_age_hours: Option<u32>) -> rules::JunkRule {
    let mut rule = rules::rule("user-caches").unwrap();
    rule.id = "test-owned".to_string();
    rule.location = rules::Location::Home("Library/Application Support/OwnedProbe/Cache".to_string());
    rule.excludes = Vec::new();
    rule.owners = owners;
    rule.min_age_hours = min_age_hours;
    rule
}

fn scan_with_rule(home: &Path, rule: rules::JunkRule) -> ScanReport {
    scanner(home).scan_with(maclean_core::scanner::ScanOptions {
        categories: None,
        min_bytes: 0,
        rules: Some(vec![rule]),
        observer: None,
        is_cancelled: None,
    })
}

/// A rule whose owner is running lists nothing; once it quits, it does.
#[test]
fn a_rule_waits_while_its_owner_runs() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Application Support/OwnedProbe/Cache/blob.bin", 100);
    let program = box_home.home.join("maclean-owner-probe");
    std::fs::copy("/bin/sleep", &program).unwrap();
    let mut child = std::process::Command::new(&program).arg("30").spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let while_running = scan_with_rule(&box_home.home, owned_rule(vec!["maclean-owner-probe".into()], None));
    let _ = child.kill();
    let _ = child.wait();
    let after = scan_with_rule(&box_home.home, owned_rule(vec!["maclean-owner-probe".into()], None));
    assert!(while_running.items.is_empty());
    assert_eq!(after.items.len(), 1);
}

/// Items newer than the rule's minimum age are kept.
#[test]
fn a_rule_keeps_recent_items() {
    common::init();
    let box_home = Sandbox::new();
    write(&box_home.home, "Library/Application Support/OwnedProbe/Cache/new.bin", 100);
    write(&box_home.home, "Library/Application Support/OwnedProbe/Cache/old.bin", 100);
    set_mtime(
        &box_home.home.join("Library/Application Support/OwnedProbe/Cache/old.bin"),
        Date { secs: Date::now().secs - 40 * 86_400, ..Date::now() },
    );
    let report = scan_with_rule(&box_home.home, owned_rule(Vec::new(), Some(30 * 24)));
    let names: Vec<&str> = report.items.iter().map(|item| item.path.rsplit('/').next().unwrap()).collect();
    assert_eq!(names, vec!["old.bin"]);
}

/// The per-app rules list what they name; what Mole keeps stays unlisted:
/// Spotify's offline music, Poetry's interpreters, pnpm's running packages,
/// Codex's sign-in, a staged app update, Homebrew's index and the wallpaper
/// on screen.
#[test]
fn app_rules_list_their_places_and_leave_what_must_stay() {
    common::init();
    let box_home = Sandbox::new();
    let home = &box_home.home;
    for (path, bytes) in [
        (".npm/_logs/debug.log", 100),
        (".cache/typescript/5.4/x.d.ts", 100),
        ("Library/Group Containers/ABCDE.com.example.shared/Library/Logs/x.log", 100),
        ("Library/Group Containers/group.com.apple.notes/Logs/keep.log", 100),
        ("Library/Application Support/SomeElectronApp/Code Cache/js/a", 100),
        ("Library/Application Support/SomeElectronApp/Local Storage/leveldb/keep", 100),
        ("Library/Logs/DiagnosticReports/x.ips", 100),
        ("Library/Caches/com.spotify.client/Storage/song", 100),
        ("Library/Caches/pypoetry/virtualenvs/proj/bin/python", 100),
        ("Library/Caches/pypoetry/artifacts/ab/pkg.whl", 100),
        ("Library/Caches/pnpm/dlx/abc/node_modules/x", 100),
        ("Library/Caches/Codex/Local Storage/leveldb/keep", 100),
        ("Library/Caches/Codex/Default/Cache/data_0", 100),
        ("Library/Caches/com.example.updating/org.sparkle-project.Sparkle/Installation/u.zip", 100),
        ("Library/Caches/com.example.plain/cache.db", 100),
        ("Library/Caches/Homebrew/api/formula.jws.json", 100),
        ("Library/Caches/Homebrew/downloads/x.tar.gz", 100),
        ("Library/Containers/com.apple.wallpaper.agent/Data/Library/Caches/com.apple.wallpaper.caches/r.bmp", 100),
    ] {
        write(home, path, bytes);
    }
    let report = scanner(home).scan(None, 0);
    let listed = |rule: &str, tail: &str| report.items.iter().any(|item| item.rule_id == rule && item.path.ends_with(tail));
    let anywhere = |tail: &str| report.items.iter().any(|item| item.path.ends_with(tail) || item.path.contains(&format!("{}/", tail)));
    assert!(listed("npm-logs", ".npm/_logs/debug.log"));
    assert!(listed("frontend-tool-caches", ".cache/typescript/5.4"));
    assert!(listed("group-container-logs", "Library/Logs/x.log"));
    assert!(listed("app-chromium-caches", "SomeElectronApp/Code Cache/js"));
    assert!(listed("user-diagnostic-reports", "DiagnosticReports/x.ips"));
    assert!(listed("poetry-cache", "pypoetry/artifacts/ab"));
    assert!(listed("user-caches", "Library/Caches/com.example.plain"));
    assert!(listed("homebrew-cache", "Homebrew/downloads"));
    for kept in [
        "group.com.apple.notes",
        "SomeElectronApp/Local Storage",
        "com.spotify.client",
        "pypoetry/virtualenvs",
        "pnpm/dlx",
        "Codex/Local Storage",
        "com.example.updating",
        "Homebrew/api",
        "com.apple.wallpaper.caches",
    ] {
        assert!(!anywhere(kept), "{} was listed", kept);
    }
    let ids: Vec<&str> = report.items.iter().map(|item| item.path.as_str()).collect();
    let unique: HashSet<&str> = ids.iter().copied().collect();
    assert_eq!(ids.len(), unique.len(), "an item was listed twice");
}
