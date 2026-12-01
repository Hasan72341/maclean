//! Removals delete unless MacLean's Settings (or the run) say Move to Trash.
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn clean_folder(home: &Path, folder: &Path, envs: &[(&str, &str)], extra: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_maclean"));
    command
        .args(["clean", "--path"])
        .arg(folder)
        .args(["--apply", "--yes", "--json"])
        .args(extra)
        .env("HOME", home)
        .env("NO_COLOR", "1")
        .env_remove("MACLEAN_REMOVAL")
        .env_remove("MOLE_DELETE_MODE");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run maclean")
}

/// A home with one folder holding a Finder file, and an empty Trash.
fn fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(temp.path()).unwrap();
    let folder = home.join("photos");
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(home.join(".Trash")).unwrap();
    fs::write(folder.join(".DS_Store"), vec![0u8; 6_148]).unwrap();
    (temp, home, folder)
}

fn trash_has_it(home: &Path) -> bool {
    fs::read_dir(home.join(".Trash")).unwrap().flatten().any(|entry| entry.file_name().to_string_lossy().starts_with(".DS_Store"))
}

#[test]
fn deleting_is_the_default() {
    let (_temp, home, folder) = fixture();
    let output = clean_folder(&home, &folder, &[], &[]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(!folder.join(".DS_Store").exists());
    assert!(!trash_has_it(&home), "deleted, not moved to the Trash");
}

#[test]
fn preserves_swift_removal_preferences() {
    for (entries, trashed) in [
        ("<key>maclean.permanentDelete</key><false/>", true),
        ("<key>maclean.permanentDelete</key><true/>", false),
        ("<key>update.notified</key><string>0.4.0</string>", true),
        ("<key>maclean.permanentDelete</key><false/><key>maclean.removal</key><string>delete</string>", false),
    ] {
        let (_temp, home, folder) = fixture();
        let preferences = home.join("Library/Preferences");
        fs::create_dir_all(&preferences).unwrap();
        fs::write(preferences.join("xyz.nyora.maclean.plist"), format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{entries}</dict></plist>")).unwrap();
        let output = clean_folder(&home, &folder, &[], &[]);
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        assert!(!folder.join(".DS_Store").exists());
        assert_eq!(trash_has_it(&home), trashed, "{entries}");
    }
}

#[test]
fn the_trash_setting_and_flag_move_to_the_trash() {
    let (_temp, home, folder) = fixture();
    let preferences = home.join("Library/Preferences");
    fs::create_dir_all(&preferences).unwrap();
    let status = Command::new("/usr/bin/defaults")
        .args(["write"])
        .arg(preferences.join("xyz.nyora.maclean.plist"))
        .args(["maclean.removal", "-string", "trash"])
        .status()
        .unwrap();
    assert!(status.success());
    let output = clean_folder(&home, &folder, &[], &[]);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(trash_has_it(&home), "Settings said Move to Trash");

    // The run's own choice wins over the setting, both ways.
    let (_temp, home, folder) = fixture();
    clean_folder(&home, &folder, &[], &["--to-trash"]);
    assert!(trash_has_it(&home));
    let (_temp, home, folder) = fixture();
    clean_folder(&home, &folder, &[("MACLEAN_REMOVAL", "trash")], &["--permanent"]);
    assert!(!trash_has_it(&home) && !folder.join(".DS_Store").exists());
    let (_temp, home, folder) = fixture();
    clean_folder(&home, &folder, &[("MACLEAN_REMOVAL", "trash")], &[]);
    assert!(trash_has_it(&home), "the app passes the setting with each run");
}
