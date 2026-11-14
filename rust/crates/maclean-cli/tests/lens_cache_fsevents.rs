//! End-to-end checks for the lens repeat cache against real FSEvents.
//!
//! Every run uses its own temporary cache directory and scans only a
//! temporary tree. After each mutation the cached answer must equal a
//! `--no-cache` scan byte for byte, and `--verify-cache` must agree too. The
//! mutation is made immediately before the cached run on purpose: that is the
//! race a journal flush has to cover.

#![cfg(target_os = "macos")]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output};
use tempfile::TempDir;

fn lens(root: &Path, cache: &Path, extra: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maclean"))
        .arg("lens")
        .arg(root)
        .arg("--json")
        .arg("--cache-dir")
        .arg(cache)
        .args(extra)
        .output()
        .expect("run maclean lens")
}

fn write(root: &Path, relative: &str, bytes: usize) {
    let url = root.join(relative);
    if let Some(parent) = url.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(url, vec![3u8; bytes]).unwrap();
}

/// Runs the cached command, then a fresh one, and requires identical output.
/// Also runs the hidden verify mode, which compares the cached map itself.
fn cached_equals_fresh(root: &Path, cache: &Path, label: &str) {
    let cached = lens(root, cache, &[]);
    assert!(
        cached.status.success(),
        "{}: cached run failed: {}",
        label,
        String::from_utf8_lossy(&cached.stderr)
    );
    let fresh = lens(root, cache, &["--no-cache"]);
    assert!(
        fresh.status.success(),
        "{}: fresh run failed: {}",
        label,
        String::from_utf8_lossy(&fresh.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&cached.stdout),
        String::from_utf8_lossy(&fresh.stdout),
        "{}: cached output differs from a fresh scan",
        label
    );

    let verify = lens(root, cache, &["--verify-cache"]);
    assert!(
        verify.status.success(),
        "{}: verify failed: {}",
        label,
        String::from_utf8_lossy(&verify.stderr)
    );
}

#[test]
fn cache_stays_exact_through_every_kind_of_change() {
    let tree = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let root = tree.path();

    write(root, "a/big.bin", 600_000);
    write(root, "a/b/small.txt", 5);
    write(root, "a/b/c/deep.txt", 400_000);
    write(root, "keep/x.txt", 250_000);

    let first = lens(root, cache.path(), &[]);
    assert!(first.status.success());
    let noop = lens(root, cache.path(), &[]);
    assert_eq!(
        noop.stdout, first.stdout,
        "an unchanged tree must be served from the snapshot"
    );
    assert!(
        noop.stderr.is_empty(),
        "unchanged tree should not report a refresh: {}",
        String::from_utf8_lossy(&noop.stderr)
    );

    // Create a file.
    write(root, "a/new.bin", 300_000);
    cached_equals_fresh(root, cache.path(), "create");

    // Append in place: the size changes while the parent's mtime does not.
    let mut handle = fs::OpenOptions::new()
        .append(true)
        .open(root.join("a/big.bin"))
        .unwrap();
    handle.write_all(&[9u8; 500_000]).unwrap();
    drop(handle);
    cached_equals_fresh(root, cache.path(), "append");

    // Delete a file.
    fs::remove_file(root.join("a/b/small.txt")).unwrap();
    cached_equals_fresh(root, cache.path(), "delete");

    // Rename a directory.
    fs::rename(root.join("keep"), root.join("renamed")).unwrap();
    cached_equals_fresh(root, cache.path(), "rename directory");

    // Move a directory in from outside the root.
    let outside = TempDir::new().unwrap();
    write(outside.path(), "inner/data.bin", 450_000);
    fs::rename(outside.path().join("inner"), root.join("incoming")).unwrap();
    cached_equals_fresh(root, cache.path(), "move in");

    // Change a file deep in the tree.
    write(root, "a/b/c/deep.txt", 700_000);
    cached_equals_fresh(root, cache.path(), "deep change");

    // Replace a file atomically.
    write(root, "a/replacement.tmp", 800_000);
    fs::rename(root.join("a/replacement.tmp"), root.join("a/big.bin")).unwrap();
    cached_equals_fresh(root, cache.path(), "atomic replace");
}

#[test]
fn change_immediately_before_the_run_is_not_missed() {
    let tree = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let root = tree.path();

    write(root, "one.txt", 10);
    assert!(lens(root, cache.path(), &[]).status.success());

    for round in 0..4 {
        // No sleep on purpose: the journal flush has to catch this.
        let name = format!("round-{}.txt", round);
        write(root, &name, 20_000 + round * 1_000);
        cached_equals_fresh(root, cache.path(), &format!("immediate {}", name));
    }
}

#[test]
fn clear_cache_removes_snapshots_and_forces_a_full_scan() {
    let tree = TempDir::new().unwrap();
    let cache = TempDir::new().unwrap();
    let root = tree.path();

    write(root, "a/data.bin", 100_000);
    assert!(lens(root, cache.path(), &[]).status.success());
    let snapshots: Vec<_> = fs::read_dir(cache.path())
        .unwrap()
        .flatten()
        .filter(|entry| entry.path().extension().map(|ext| ext == "mlens").unwrap_or(false))
        .collect();
    assert_eq!(snapshots.len(), 1, "a snapshot should exist");

    let cleared = lens(root, cache.path(), &["--clear-cache"]);
    assert!(cleared.status.success());
    assert!(
        !cache
            .path()
            .join(snapshots[0].file_name())
            .exists(),
        "clear-cache should delete the snapshot"
    );

    let after = lens(root, cache.path(), &[]);
    assert!(
        String::from_utf8_lossy(&after.stderr).contains("full scan"),
        "after clear-cache the next run must scan: {}",
        String::from_utf8_lossy(&after.stderr)
    );
}
