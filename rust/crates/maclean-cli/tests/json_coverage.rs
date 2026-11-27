use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

fn run_text(args: &[&str], envs: &[(&str, &str)], home: Option<&Path>) -> String {
    let mut command = Command::new(env!("CARGO_BIN_EXE_maclean"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(home) = home {
        command.env("HOME", home);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command
        .output()
        .unwrap_or_else(|error| panic!("could not run {:?}: {error}", args));
    assert!(
        output.status.success(),
        "{:?} failed with {:?}\nstdout:\n{}\nstderr:\n{}",
        args,
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).expect("stdout is UTF-8")
}

fn run_json(args: &[&str], envs: &[(&str, &str)], home: Option<&Path>) -> Value {
    let text = run_text(args, envs, home);
    serde_json::from_str(&text).unwrap_or_else(|error| {
        panic!("{:?} did not return JSON: {error}\n{text}", args)
    })
}

fn pam_fixture() -> (tempfile::TempDir, String) {
    let directory = tempfile::tempdir().expect("tempdir");
    fs::write(
        directory.path().join("sudo_local"),
        "auth sufficient pam_other.so\n",
    )
    .expect("sudo_local");
    fs::write(
        directory.path().join("sudo"),
        "auth sufficient pam_tid.so\n",
    )
    .expect("sudo");
    fs::write(directory.path().join("sudo_local.template"), "").expect("template");
    let path = directory.path().to_string_lossy().into_owned();
    (directory, path)
}

#[test]
fn every_new_command_has_a_valid_json_path() {
    let version = run_json(&["version", "--json"], &[], None);
    assert_eq!(version["program"], "maclean");
    assert!(version["version"].is_string());
    assert!(version["os"].is_string());
    assert!(version["arch"].is_string());

    let flag_version = run_json(&["--version", "--json"], &[], None);
    assert_eq!(flag_version["version"], version["version"]);

    let help = run_json(&["help", "--json"], &[], None);
    assert!(help["help"].as_str().unwrap().contains("USAGE"));
    let bare = run_json(&["--json"], &[], None);
    assert!(bare["help"].as_str().unwrap().contains("USAGE"));

    let completion = run_json(&["completion", "bash", "--json"], &[], None);
    assert_eq!(completion["shell"], "bash");
    assert!(completion["completion"]
        .as_str()
        .unwrap()
        .contains("complete"));
    let command_help = run_json(&["clean", "--help", "--json"], &[], None);
    assert_eq!(command_help["command"], "clean");
    assert!(command_help["help"].as_str().unwrap().contains("clean"));

    let home = tempfile::tempdir().expect("home");
    let purge = run_json(&["purge", "--paths", "--json"], &[], Some(home.path()));
    assert!(purge["paths"].is_array());
    assert!(purge["config"].is_string());

    let reset = run_json(
        &[
            "permissions",
            "--reset",
            "kTCCServiceCamera",
            "--bundle",
            "com.example.test",
            "--json",
        ],
        &[],
        None,
    );
    assert_eq!(reset["apply"], false);
    assert_eq!(reset["command"], "tccutil reset Camera com.example.test");
}

#[test]
fn touchid_json_is_read_only_and_reports_the_plan() {
    let (_directory, pam) = pam_fixture();
    let envs = [("MACLEAN_PAM_DIR", pam.as_str())];
    let before = fs::read_to_string(Path::new(&pam).join("sudo_local")).unwrap();

    let status = run_json(&["touchid", "--json"], &envs, None);
    assert_eq!(status["action"], "status");
    assert_eq!(status["enabled_in_sudo_local"], false);
    assert_eq!(status["enabled_in_sudo"], true);
    assert_eq!(status["sudo_local_exists"], true);
    let sudo_local = Path::new(&pam).join("sudo_local");
    assert_eq!(
        status["sudo_local"].as_str().unwrap(),
        sudo_local.to_string_lossy().as_ref()
    );

    let enable = run_json(&["touchid", "enable", "--json"], &envs, None);
    assert_eq!(enable["action"], "enable");
    assert_eq!(enable["already_in_state"], false);
    assert_eq!(enable["dry_run"], true);
    assert_eq!(enable["applied"], false);
    assert!(enable["line"].as_str().unwrap().contains("pam_tid.so"));
    assert_eq!(fs::read_to_string(Path::new(&pam).join("sudo_local")).unwrap(), before);

    let disable = run_json(&["touchid", "disable", "--json"], &envs, None);
    assert_eq!(disable["action"], "disable");
    assert_eq!(disable["already_in_state"], true);
    assert_eq!(disable["applied"], false);
    assert_eq!(fs::read_to_string(Path::new(&pam).join("sudo_local")).unwrap(), before);
}

#[test]
fn help_advertises_json_for_every_public_command() {
    let help = run_text(&["--help"], &[], None);
    let usage = help
        .split("USAGE")
        .nth(1)
        .expect("USAGE section")
        .split("EXAMPLES")
        .next()
        .expect("before EXAMPLES");

    let mut checked = 0;
    let mut block: Option<String> = None;
    for line in usage.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("maclean ") {
            if let Some(previous) = block.take() {
                checked += 1;
                assert!(
                    previous.contains("--json"),
                    "public command line does not offer --json: {previous}"
                );
            }
            block = Some(trimmed.to_string());
        } else if let Some(current) = block.as_mut() {
            if line.starts_with(' ') && !trimmed.is_empty() {
                current.push(' ');
                current.push_str(trimmed);
            }
        }
    }
    if let Some(previous) = block {
        checked += 1;
        assert!(
            previous.contains("--json"),
            "public command line does not offer --json: {previous}"
        );
    }
    assert!(checked >= 30, "expected the full command list, checked {checked} lines");
    for needle in [
        "maclean permissions --reset <service> --bundle <bundle> --apply --yes [--json]",
        "maclean purge [--paths] [--include-empty] [--dry-run] [--yes] [--json]",
        "maclean touchid [status|enable|disable] [--dry-run] [--yes] [--json]",
        "maclean completion bash|zsh|fish [--json]",
        "maclean help [--json]",
        "maclean version [--json]",
    ] {
        assert!(help.contains(needle), "missing help line: {needle}");
    }
}

#[test]
fn status_watch_streams_ndjson_and_errors_are_json() {
    let home = tempfile::tempdir().expect("tempdir");
    let text = run_text(
        &[
            "status",
            "--watch",
            "--json",
            "--interval",
            "0.05",
            "--count",
            "2",
        ],
        &[],
        Some(home.path()),
    );
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "expected two NDJSON samples: {text}");
    for line in lines {
        let value: Value = serde_json::from_str(line).expect("NDJSON line");
        assert!(value["hostname"].is_string());
        assert!(value["cpu"]["usagePercent"].is_number());
    }

    let zero = run_text(
        &["status", "--watch", "--json", "--count", "0"],
        &[],
        Some(home.path()),
    );
    assert!(zero.is_empty());

    let mut command = Command::new(env!("CARGO_BIN_EXE_maclean"));
    let output = command
        .args(["status", "--watch", "--json", "--interval", "nope"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run");
    assert_eq!(output.status.code(), Some(2));
    let value: Value = serde_json::from_slice(&output.stderr).expect("JSON error on stderr");
    assert_eq!(value["code"], 2);
    assert!(value["error"].as_str().unwrap_or_default().contains("--interval"));
}
