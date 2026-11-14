use maclean_core::quarantine;
use std::fs;
use tempfile::TempDir;

fn base() -> (TempDir, std::path::PathBuf) {
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("Quarantine");
    (base, root)
}

#[test]
fn quarantine_moves_file_and_writes_metadata() {
    let (home, root) = base();
    let file = home.path().join("Library/Caches/evil.bin");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, vec![0x41u8; 64]).unwrap();

    let record = quarantine::quarantine(
        &file.to_string_lossy(),
        "unit test",
        home.path(),
        Some(&root),
    )
    .expect("quarantined");

    assert!(!file.exists());
    assert!(std::path::Path::new(&record.quarantined_path).exists());
    assert!(record
        .quarantined_path
        .starts_with(&root.to_string_lossy().into_owned()));
    assert!(record.original_path.ends_with("evil.bin"));
    assert_eq!(record.reason, "unit test");

    let records = quarantine::records(Some(&root));
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, record.id);
}

#[test]
fn quarantine_rejects_outside_home() {
    let (home, root) = base();
    let result = quarantine::quarantine("/etc/hosts", "unit test", home.path(), Some(&root));
    assert!(result.is_err());
    assert!(std::path::Path::new("/etc/hosts").exists());
}
