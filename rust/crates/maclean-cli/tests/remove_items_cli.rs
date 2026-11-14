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
