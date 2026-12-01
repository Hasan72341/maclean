use maclean_core::date::Date;
use maclean_core::deep_cleaner;
use maclean_core::document_versions;
use maclean_core::mail_trash;
use maclean_core::permissions;
use maclean_core::photos;
use maclean_core::process_runner;
use maclean_core::protected_stores::{self, ProtectedStoreItem, ProtectedStoreReport, ProtectedStoreScanOptions};
use maclean_core::universal_thinner;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use tempfile::TempDir;

fn base() -> TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn permission_report_parses_tcc_database() {
    let base = base();
    let database = base.path().join("TCC.db");
    let sql = "
        CREATE TABLE access (service TEXT, client TEXT, auth_value INTEGER, last_modified INTEGER);
        INSERT INTO access VALUES ('kTCCServiceCamera', 'com.example.app', 2, 1700000000);
        INSERT INTO access VALUES ('kTCCServiceMicrophone', 'com.example.app', 0, 0);
    ";
    let result = process_runner::run(
        "/usr/bin/sqlite3",
        &[database.to_string_lossy().into_owned(), sql.to_string()],
        Duration::from_secs(10),
    );
    assert_eq!(result.status, 0, "{}", result.stderr);

    let report = permissions::scan(base.path(), Some(&database));
    assert!(report.error.is_none());
    assert_eq!(report.grants.len(), 2);
    let camera = report
        .grants
        .iter()
        .find(|grant| grant.service == "kTCCServiceCamera")
        .unwrap();
    assert!(camera.allowed());
    assert!(camera.last_modified.is_some());
    let microphone = report
        .grants
        .iter()
        .find(|grant| grant.service == "kTCCServiceMicrophone")
        .unwrap();
    assert!(!microphone.allowed());
}

#[test]
fn mail_trash_finds_deleted_messages() {
    let base = base();
    let message = base
        .path()
        .join("Library/Mail/V10/ACCOUNT/Deleted Messages.mbox/ID/Data/Messages/1.emlx");
    fs::create_dir_all(message.parent().unwrap()).unwrap();
    fs::write(&message, vec![0x41u8; 128]).unwrap();

    let report = mail_trash::scan(base.path(), false);
    assert_eq!(report.mailboxes.len(), 1);
    assert_eq!(report.mailboxes[0].message_count, 1);
    assert_eq!(report.mailboxes[0].bytes, 128);
    assert_eq!(report.mailboxes[0].mailbox, "Deleted Messages");
}

#[test]
fn photos_duplicates_find_exact_originals() {
    let base = base();
    let originals = base.path().join("Pictures/Test.photoslibrary/originals");
    let first = originals.join("a/one.jpg");
    let second = originals.join("b/two.jpg");
    for file in [&first, &second] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, vec![0x42u8; 4096]).unwrap();
    }

    let report = photos::scan(base.path(), None, false, 10);
    assert_eq!(report.libraries.len(), 1);
    assert_eq!(report.exact_groups.len(), 1);
    assert_eq!(report.exact_groups[0].paths.len(), 2);
    assert_eq!(report.wasted_bytes, 4096);
}

#[test]
fn document_version_selection_window() {
    let start = Date::from_unix(1_700_000_000);
    let dates = [
        start,
        start.adding_seconds(60),
        start.adding_seconds(20_000),
        start.adding_seconds(20_100),
    ];
    assert_eq!(
        document_versions::selected_indexes(&dates, 14_400.0),
        vec![1]
    );
    assert_eq!(
        document_versions::selected_indexes(&dates, 14_400.0),
        document_versions::selected_indexes(&dates, 14_400.0)
    );
}

#[test]
fn tccutil_service_name_mapping() {
    assert_eq!(
        permissions::tccutil_service_name("kTCCServiceCamera"),
        "Camera"
    );
    assert_eq!(permissions::tccutil_service_name("All"), "All");
}

fn applications_with_universal() -> (TempDir, PathBuf) {
    let base = base();
    let apps = base.path().join("Applications");
    let macos = apps.join("Test.app/Contents/MacOS");
    fs::create_dir_all(&macos).unwrap();
    let binary = macos.join("Test");
    fs::copy("/bin/ls", &binary).unwrap();
    (base, apps)
}

fn scan_applications(base: &TempDir, apps: PathBuf) -> ProtectedStoreReport {
    protected_stores::scan(&ProtectedStoreScanOptions {
        deleted_users_root: base.path().join("NoDeletedUsers"),
        document_versions_root: base.path().join("NoVersions"),
        system_cache_roots: Vec::new(),
        application_roots: Some(vec![apps]),
        home: base.path().to_path_buf(),
    })
}

#[test]
fn universal_binary_detection() {
    let (base, apps) = applications_with_universal();
    let report = scan_applications(&base, apps);
    assert_eq!(report.universal_binaries.len(), 1);
    assert!(report.universal_binaries[0].archs.len() > 1);
    assert!(report.universal_binaries[0].estimated_savings > 0);
}

#[test]
fn universal_thinner_backs_up_and_thins() {
    let (base, apps) = applications_with_universal();
    let report = scan_applications(&base, apps.clone());
    let binary = apps.join("Test.app/Contents/MacOS/Test");
    let backups = base.path().join("Backups");
    let result = universal_thinner::thin(&report, "x86_64", true, false, &backups);
    assert_eq!(
        result.thinned.len(),
        1,
        "{}",
        result
            .failed
            .iter()
            .map(|failure| failure.reason.clone())
            .collect::<Vec<String>>()
            .join(", ")
    );
    assert_eq!(result.backups.len(), 1);
    assert!(PathBuf::from(&result.backups[0]).exists());
    let archs = process_runner::run(
        "/usr/bin/lipo",
        &["-archs".to_string(), binary.to_string_lossy().into_owned()],
        Duration::from_secs(10),
    );
    assert!(archs.stdout.contains("x86_64"));
}

#[test]
fn thinning_keeps_original_when_backup_cannot_be_created() {
    use maclean_core::protected_stores::UniversalBinaryItem;
    let base = base();
    let binary = base.path().join("Test.app/Contents/MacOS/Test");
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, b"original binary").unwrap();
    let backup_root = base.path().join("not-a-directory");
    fs::write(&backup_root, b"block directory creation").unwrap();
    let report = ProtectedStoreReport {
        universal_binaries: vec![UniversalBinaryItem {
            path: binary.to_string_lossy().into_owned(), name: "Test".into(),
            archs: vec!["arm64".into(), "x86_64".into()], bytes: 15,
            estimated_savings: 1, device: None, inode: None,
        }],
        ..Default::default()
    };
    let result = universal_thinner::thin(&report, "arm64", true, true, &backup_root);
    assert_eq!(result.failed.len(), 1);
    assert_eq!(fs::read(binary).unwrap(), b"original binary");
}

#[test]
fn mail_trash_cleanup_deletes_messages() {
    let base = base();
    let message = base
        .path()
        .join("Library/Mail/V10/ACCOUNT/Deleted Messages.mbox/ID/Data/Messages/1.emlx");
    fs::create_dir_all(message.parent().unwrap()).unwrap();
    fs::write(&message, vec![0x41u8; 128]).unwrap();

    let report = mail_trash::scan(base.path(), false);
    let result = deep_cleaner::clean_mail_trash(&report, true, true, base.path());
    assert_eq!(result.deleted.len(), 1);
    assert!(!message.exists());
}

#[test]
fn photos_cleanup_keeps_one_original() {
    let base = base();
    let originals = base.path().join("Pictures/Test.photoslibrary/originals");
    let first = originals.join("a/one.jpg");
    let second = originals.join("b/two.jpg");
    for file in [&first, &second] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, vec![0x42u8; 4096]).unwrap();
    }

    let report = photos::scan(base.path(), None, false, 10);
    let result = deep_cleaner::clean_photos_duplicates(&report, true, true, base.path());
    assert_eq!(result.deleted.len(), 1);
    assert_eq!(
        [&first, &second]
            .into_iter()
            .filter(|file| file.exists())
            .count(),
        1
    );
}

#[test]
fn protected_store_cleanup_refuses_outside_root() {
    let base = base();
    let outside = base.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("data"), vec![0x44u8; 64]).unwrap();
    let item = ProtectedStoreItem {
        path: outside.to_string_lossy().into_owned(),
        name: "outside".to_string(),
        kind: "deleted-user".to_string(),
        bytes: 64,
        detail: "test".to_string(),
        requires_root: true,
        device: None,
        inode: None,
    };
    let report = ProtectedStoreReport {
        is_root: false,
        deleted_users: vec![item],
        document_versions: Vec::new(),
        system_caches: Vec::new(),
        universal_binaries: Vec::new(),
        errors: Vec::new(),
    };
    let mut kinds = std::collections::HashSet::new();
    kinds.insert("deleted-user".to_string());
    let result = deep_cleaner::clean_protected_stores(
        &report,
        &kinds,
        true,
        true,
        false,
        &deep_cleaner::ProtectedStoreCleanOptions::default(),
    );
    assert_eq!(result.deleted.len(), 0);
    assert_eq!(result.failed.len(), 1);
}

#[test]
fn thinning_refuses_app_store_apps() {
    use maclean_core::protected_stores::{ProtectedStoreReport, UniversalBinaryItem};
    let root = tempfile::tempdir().unwrap();
    let app = root.path().join("Store.app");
    std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    std::fs::create_dir_all(app.join("Contents/_MASReceipt")).unwrap();
    let binary = app.join("Contents/MacOS/Store");
    std::fs::write(&binary, b"not really mach-o").unwrap();
    let report = ProtectedStoreReport {
        universal_binaries: vec![UniversalBinaryItem {
            path: binary.to_string_lossy().into_owned(),
            name: "Store".into(),
            archs: vec!["arm64".into(), "x86_64".into()],
            bytes: 17,
            estimated_savings: 8,
            device: None,
            inode: None,
        }],
        ..Default::default()
    };
    let result = maclean_core::universal_thinner::thin(&report, "arm64", false, true, root.path());
    assert!(result.planned.is_empty());
    assert!(result.failed.is_empty(), "left alone on purpose is not a failure");
    assert_eq!(result.skipped.len(), 1);
    assert!(result.skipped[0].reason.contains("App Store"), "{}", result.skipped[0].reason);
}
