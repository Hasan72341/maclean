//! `--scope folder|user|system` on clean, purge, installer and analyze, and
//! help for commands that print their own.
use std::fs;
use std::path::Path;
use std::process::{Command, Output};

fn maclean(home: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_maclean"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("NO_COLOR", "1")
        .output()
        .expect("run maclean")
}

fn text(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

#[test]
fn folder_scope_cleans_the_current_folder() {
    let temp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(temp.path()).unwrap();
    let folder = home.join("photos");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join(".DS_Store"), vec![0u8; 64]).unwrap();

    let output = maclean(&home, &folder, &["clean", "--scope", "folder", "--json"]);
    assert!(output.status.success(), "{}", text(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let paths: Vec<&str> = report["artifacts"].as_array().unwrap().iter().filter_map(|item| item["path"].as_str()).collect();
    assert!(paths.iter().any(|path| path.ends_with("photos/.DS_Store")), "{:?}", paths);
    assert!(folder.join(".DS_Store").exists(), "a dry run removes nothing");

    // The home folder itself is not a folder scope.
    let output = maclean(&home, &home, &["clean", "--scope", "folder"]);
    assert_eq!(output.status.code(), Some(2), "{}", text(&output));
}

#[test]
fn scopes_that_do_not_fit_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(temp.path()).unwrap();
    for (args, says) in [
        (vec!["clean", "--scope", "nowhere"], "unknown scope"),
        (vec!["purge", "--scope", "system"], "own folders only"),
        (vec!["installer", "--scope", "system"], "own folders only"),
        (vec!["status", "--scope", "user"], "has no --scope"),
        (vec!["clean", "--scope", "user", "--path", "x"], "--path goes with --scope folder"),
    ] {
        let output = maclean(&home, &home, &args);
        assert_eq!(output.status.code(), Some(2), "{:?}: {}", args, text(&output));
        assert!(text(&output).contains(says), "{:?}: {}", args, text(&output));
    }
}

#[test]
fn commands_with_their_own_help_print_it() {
    let temp = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(temp.path()).unwrap();
    for (command, says) in [("shell", "maclean shell"), ("mcp", "maclean mcp")] {
        let output = maclean(&home, &home, &[command, "--help"]);
        assert!(output.status.success(), "{}", text(&output));
        assert!(text(&output).contains(says), "{} --help: {}", command, text(&output));
        assert!(!text(&output).contains("COMMANDS\n  clean"), "{} --help printed the general help", command);
    }
}
