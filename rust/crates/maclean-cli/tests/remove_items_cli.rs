use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn artifact_request(path: &Path, allowed_root: &Path) -> String {
    let payload = serde_json::json!({
        "kind": "artifact",
        "permanent": false,
        "items": [{
            "path": path.to_string_lossy(),
            "bytes": 3,
            "files": 1,
            "group": "Demo",
            "detail": "demo",
            "risk": "safe",
            "autoselect": true,
            "allowedRoot": allowed_root.to_string_lossy(),
            "isDirectory": true
        }]
    });
    payload.to_string()
}

fn run(home: &Path, input: &str, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_maclean"))
        .arg("remove-items")
        .args(args)
        .env("HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn maclean");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().expect("wait for maclean")
}

fn demo(home: &Path) -> (PathBuf, PathBuf) {
    let root = home.join("Library/Caches");
    let path = root.join("demo");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join("file"), b"abc").unwrap();
    (root, path)
}

#[test]
fn dry_run_does_not_remove() {
    let temp = tempfile::tempdir().unwrap();
    let (root, path) = demo(temp.path());
    let output = run(
        temp.path(),
        &artifact_request(&path, &root),
        &["--json"],
    );
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(path.join("file").exists());

    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["apply"].as_bool(), Some(false));
    assert_eq!(payload["removed"].as_i64(), Some(0));
}

#[test]
fn apply_requires_yes() {
    let temp = tempfile::tempdir().unwrap();
    let (root, path) = demo(temp.path());
    let output = run(
        temp.path(),
        &artifact_request(&path, &root),
        &["--apply", "--json"],
    );
    assert_eq!(output.status.code(), Some(2));
    assert!(path.join("file").exists());
}

#[test]
fn apply_moves_the_exact_selection_to_trash() {
    let temp = tempfile::tempdir().unwrap();
    let (root, path) = demo(temp.path());
    let output = run(
        temp.path(),
        &artifact_request(&path, &root),
        &["--apply", "--yes", "--json"],
    );
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(1));
    assert_eq!(payload["bytes"].as_i64(), Some(3));
    assert!(!path.exists());
    assert!(temp.path().join(".Trash/demo/file").exists());
}

#[test]
fn a_path_outside_the_allowed_root_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (root, _) = demo(temp.path());
    let outside = temp.path().join("Other/demo");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("file"), b"abc").unwrap();
    let output = run(
        temp.path(),
        &artifact_request(&outside, &root),
        &["--apply", "--yes", "--json"],
    );
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(0));
    assert!(!payload["failures"].as_array().unwrap().is_empty());
    assert!(outside.join("file").exists());
}

#[test]
fn a_symbolic_link_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let (root, _) = demo(temp.path());
    let real = root.join("real");
    fs::create_dir_all(&real).unwrap();
    fs::write(real.join("file"), b"abc").unwrap();
    let link = root.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let output = run(
        temp.path(),
        &artifact_request(&link, &root),
        &["--apply", "--yes", "--json"],
    );
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(0));
    assert!(!payload["failures"].as_array().unwrap().is_empty());
    assert!(real.join("file").exists());
    assert!(link.exists());
}

#[test]
fn picked_file_symlink_never_removes_its_target() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let downloads = home.join("Downloads");
    fs::create_dir_all(&downloads).unwrap();
    let target = downloads.join("important.txt");
    let link = downloads.join("picked.txt");
    fs::write(&target, b"important").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let request = serde_json::json!({"kind":"files", "paths":[link], "permanent":true}).to_string();
    let output = run(&home, &request, &["--apply", "--yes", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(0));
    assert!(!payload["failures"].as_array().unwrap().is_empty());
    assert_eq!(fs::read(target).unwrap(), b"important");
}

#[test]
fn duplicate_removal_rejects_changed_or_missing_copies() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let dir = home.join("Downloads");
    fs::create_dir_all(&dir).unwrap();
    let selected = dir.join("selected.txt");
    let keeper = dir.join("keeper.txt");
    fs::write(&selected, b"abc").unwrap();
    fs::write(&keeper, b"abc").unwrap();
    let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let request = || serde_json::json!({"kind":"duplicates", "permanent":true,
        "groups":[{"hash":hash,"paths":[selected,keeper],"size":3}],
        "paths":[selected]}).to_string();
    fs::write(&selected, b"new content").unwrap();
    let output = run(&home, &request(), &["--apply", "--yes", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(0));
    assert_eq!(fs::read(&selected).unwrap(), b"new content");
    fs::write(&selected, b"abc").unwrap();
    fs::remove_file(&keeper).unwrap();
    let output = run(&home, &request(), &["--apply", "--yes", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(0));
    assert_eq!(fs::read(selected).unwrap(), b"abc");
}

#[test]
fn duplicate_removal_keeps_one_unchanged_copy() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let dir = home.join("Downloads");
    fs::create_dir_all(&dir).unwrap();
    let selected = dir.join("selected.txt");
    let keeper = dir.join("keeper.txt");
    fs::write(&selected, b"abc").unwrap();
    fs::write(&keeper, b"abc").unwrap();
    let request = serde_json::json!({"kind":"duplicates", "permanent":true,
        "groups":[{"hash":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                    "paths":[selected,keeper],"size":3}], "paths":[selected]}).to_string();
    let output = run(&home, &request, &["--apply", "--yes", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(1));
    assert!(!selected.exists());
    assert_eq!(fs::read(keeper).unwrap(), b"abc");
}

#[test]
fn duplicate_removal_refuses_a_selected_or_changed_keeper() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let dir = home.join("Downloads");
    fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.txt");
    let second = dir.join("second.txt");
    fs::write(&first, b"abc").unwrap();
    fs::write(&second, b"abc").unwrap();
    let group = serde_json::json!({"hash":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "paths":[first,second],"size":3});
    let all = serde_json::json!({"kind":"duplicates", "permanent":true, "groups":[group], "paths":[first,second]}).to_string();
    let output = run(&home, &all, &["--apply", "--yes", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(0));
    fs::write(&second, b"xyz").unwrap();
    let changed = serde_json::json!({"kind":"duplicates", "permanent":true, "groups":[group], "paths":[first]}).to_string();
    let output = run(&home, &changed, &["--apply", "--yes", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(payload["removed"].as_i64(), Some(0));
    assert_eq!(fs::read(first).unwrap(), b"abc");
}

#[test]
fn duplicates_command_removes_only_a_real_copy_with_overlapping_roots() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let root = home.join("Downloads");
    let child = root.join("nested");
    fs::create_dir_all(&child).unwrap();
    let first = child.join("one.bin");
    fs::write(&first, vec![7u8; 1024 * 1024]).unwrap();
    let run_duplicates = || Command::new(env!("CARGO_BIN_EXE_maclean"))
        .args(["duplicates", "--path"]).arg(&root).arg("--path").arg(&child)
        .args(["--apply", "--yes", "--permanent"]).env("HOME", &home).output().unwrap();
    let output = run_duplicates();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(first.exists(), "one file encountered twice must never be selected");
    let second = child.join("two.bin");
    fs::write(&second, vec![7u8; 1024 * 1024]).unwrap();
    let output = run_duplicates();
    assert!(output.status.success(), "stdout: {}\nstderr: {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert_eq!(usize::from(first.exists()) + usize::from(second.exists()), 1);
}
