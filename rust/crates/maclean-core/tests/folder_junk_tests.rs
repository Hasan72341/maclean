mod common;

use common::{set_mtime, write};
use maclean_core::date::Date;
use maclean_core::folder_junk;
use maclean_core::project_artifacts::GitProbe;
use std::process::Command;

fn names(report: &folder_junk::FolderJunkReport) -> Vec<String> {
    let mut names: Vec<String> = report
        .artifacts
        .iter()
        .map(|artifact| artifact.path.rsplit('/').take(2).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("/"))
        .collect();
    names.sort();
    names
}

#[test]
fn finds_junk_in_a_folder_and_keeps_real_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("photos");
    write(&root, ".DS_Store", 6_148);
    write(&root, "trip/._IMG_1.jpg", 4_096);
    write(&root, "trip/IMG_1.jpg", 80_000);
    write(&root, "trip/core", 10);
    write(&root, "node_modules/x/.DS_Store", 6_148);
    write(&root, "App.app/Contents/.DS_Store", 6_148);
    write(&root, "hs_err_pid77.log", 500);
    let old = Date::now().adding_days(-10);
    set_mtime(&root.join("hs_err_pid77.log"), old);

    let report = folder_junk::scan(&root, None);
    assert!(!report.truncated);
    assert_eq!(names(&report), vec!["photos/.DS_Store", "photos/hs_err_pid77.log", "trip/._IMG_1.jpg"]);
    assert!(report.artifacts.iter().all(|artifact| artifact.autoselect));
    let allowed = std::fs::canonicalize(&root).unwrap().to_string_lossy().into_owned();
    assert!(report.artifacts.iter().all(|artifact| artifact.allowed_root == allowed));
}

#[test]
fn fresh_crash_logs_are_not_picked() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "hs_err_pid1.log", 500);
    let report = folder_junk::scan(dir.path(), None);
    assert_eq!(report.artifacts.len(), 1);
    assert!(!report.artifacts[0].autoselect, "a log from today may still be written");
}

#[test]
fn files_git_tracks_are_never_listed() {
    let Some(git) = GitProbe::executable() else { return };
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    write(&repo, ".DS_Store", 6_148);
    write(&repo, "src/.DS_Store", 6_148);
    write(&repo, "src/main.rs.orig", 100);
    let run = |args: &[&str]| {
        let status = Command::new(&git).arg("-C").arg(&repo).args(args).output().unwrap();
        assert!(status.status.success(), "{:?}", String::from_utf8_lossy(&status.stderr));
    };
    run(&["init", "-q"]);
    run(&["add", "-f", ".DS_Store"]);

    let report = folder_junk::scan(&repo, Some(&git));
    assert_eq!(names(&report), vec!["src/.DS_Store", "src/main.rs.orig"]);
    let backup = report.artifacts.iter().find(|artifact| artifact.path.ends_with(".orig")).unwrap();
    assert!(!backup.autoselect, "backups need a look");

    let blind = folder_junk::scan(&repo, Some("/nonexistent/git"));
    assert!(blind.artifacts.iter().all(|artifact| !artifact.autoselect), "unknown Git state is never picked");
}
