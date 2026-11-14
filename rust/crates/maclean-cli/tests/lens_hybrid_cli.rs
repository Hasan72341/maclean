use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn write_file(path: &Path, bytes: usize) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![5u8; bytes]).unwrap();
    path.to_path_buf()
}

fn executable(path: &Path) {
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

struct FakeSpotlight {
    mdutil: PathBuf,
    mdfind: PathBuf,
    log: PathBuf,
}

fn fake_spotlight(dir: &Path, hits: &[&Path]) -> FakeSpotlight {
    fake_spotlight_state(dir, hits, "Indexing enabled.")
}

fn fake_spotlight_state(dir: &Path, hits: &[&Path], state: &str) -> FakeSpotlight {
    let mdutil = dir.join("mdutil");
    fs::write(&mdutil, format!("#!/bin/sh\necho '{}'\n", state)).unwrap();
    executable(&mdutil);

    let paths = dir.join("paths.bin");
    let mut encoded = Vec::new();
    for hit in hits {
        encoded.extend_from_slice(hit.as_os_str().as_bytes());
        encoded.push(0);
    }
    fs::write(&paths, encoded).unwrap();

    let log = dir.join("mdfind.log");
    let mdfind = dir.join("mdfind");
    let script = format!(
        "#!/bin/sh\necho \"$@\" >> '{}'\nfor arg in \"$@\"; do if [ \"$arg\" = \"-count\" ]; then echo 1; exit 0; fi; done\ncat '{}'\n",
        log.display(),
        paths.display()
    );
    fs::write(&mdfind, script).unwrap();
    executable(&mdfind);
    FakeSpotlight { mdutil, mdfind, log }
}

fn run(args: &[&str], envs: &[(&str, &Path)]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_maclean"));
    command.args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().unwrap()
}

fn spotlight_env(fake: &FakeSpotlight) -> Vec<(&str, &Path)> {
    vec![
        ("MACLEAN_SPOTLIGHT_MDUTIL", fake.mdutil.as_path()),
        ("MACLEAN_SPOTLIGHT_MDFIND", fake.mdfind.as_path()),
        ("MACLEAN_SPOTLIGHT_METHOD", Path::new("mdfind")),
    ]
}

#[test]
fn final_json_is_identical_with_spotlight_on_auto_and_off() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    write_file(&root.join("a/big.bin"), 2_000_000);
    write_file(&root.join("b/big.bin"), 3_000_000);
    write_file(&root.join("small.txt"), 10);
    let fake = fake_spotlight(dir.path(), &[&root.join("a/big.bin")]);
    let envs = spotlight_env(&fake);
    let root = root.to_string_lossy().into_owned();

    let off = run(&["lens", &root, "--spotlight", "off", "--json"], &[]);
    assert!(off.status.success());
    assert!(
        !fake.log.exists() || fs::read_to_string(&fake.log).unwrap().trim().is_empty(),
        "spotlight off must not run mdfind"
    );

    let on = run(&["lens", &root, "--spotlight", "on", "--json"], &envs);
    assert!(on.status.success());
    assert_eq!(off.stdout, on.stdout);

    let auto = run(&["lens", &root, "--spotlight", "auto", "--json"], &envs);
    assert!(auto.status.success());
    assert_eq!(off.stdout, auto.stdout);
    assert!(!fs::read_to_string(&fake.log).unwrap().trim().is_empty());
}

#[test]
fn stream_ends_with_the_same_exact_line_as_spotlight_off() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    write_file(&root.join("a/big.bin"), 2_000_000);
    write_file(&root.join("b/big.bin"), 3_000_000);
    let fake = fake_spotlight(dir.path(), &[&root.join("a/big.bin")]);
    let envs = spotlight_env(&fake);
    let root = root.to_string_lossy().into_owned();

    let off = run(&["lens", &root, "--spotlight", "off", "--stream"], &[]);
    assert!(off.status.success());
    let on = run(&["lens", &root, "--spotlight", "on", "--stream"], &envs);
    assert!(on.status.success());

    let on_text = String::from_utf8(on.stdout).unwrap();
    let lines: Vec<&str> = on_text.lines().filter(|line| !line.is_empty()).collect();
    assert!(lines.len() >= 2, "expected a preview line and an exact line");
    assert_eq!(lines.last().unwrap().as_bytes(), off.stdout.trim_ascii_end());
    assert!(lines[0].contains("\"type\":\"preview\""));
}

#[test]
fn preview_prints_a_provisional_tree_and_exits() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    write_file(&root.join("a/big.bin"), 2_000_000);
    write_file(&root.join("nested/deep/huge.bin"), 4_000_000);
    let fake = fake_spotlight(
        dir.path(),
        &[&root.join("a/big.bin"), &root.join("nested/deep/huge.bin")],
    );
    let envs = spotlight_env(&fake);
    let root = root.to_string_lossy().into_owned();

    let out = run(&["lens", &root, "--spotlight", "on", "--preview", "--json"], &envs);
    assert!(out.status.success());
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["provisional"], true);
    assert_eq!(value["type"], "preview");
    assert!(value["coveredBytes"].as_i64().unwrap() > 0);
    assert!(value["node"]["children"].as_array().unwrap().len() >= 2);

    let off = run(&["lens", &root, "--spotlight", "off", "--preview"], &[]);
    assert_eq!(off.status.code(), Some(3));
}

#[test]
fn preview_accuracy_reports_root_and_top_level_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    write_file(&root.join("a/big.bin"), 2_000_000);
    write_file(&root.join("b/big.bin"), 3_000_000);
    let fake = fake_spotlight(dir.path(), &[&root.join("a/big.bin")]);
    let envs = spotlight_env(&fake);
    let root = root.to_string_lossy().into_owned();

    let out = run(
        &["lens", &root, "--spotlight", "on", "--preview-accuracy"],
        &envs,
    );
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("preview accuracy"));
    assert!(text.contains("folder"));
    assert!(text.contains('a'));
    assert!(text.contains('b'));

    let json = run(
        &[
            "lens",
            &root,
            "--spotlight",
            "on",
            "--preview-accuracy",
            "--json",
        ],
        &envs,
    );
    assert!(json.status.success());
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let rows = value["rows"].as_array().unwrap();
    assert!(rows.len() >= 3);
}

#[test]
fn unknown_indexing_state_walks_without_any_query() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    write_file(&root.join("big.bin"), 2_000_000);
    let fake = fake_spotlight_state(
        dir.path(),
        &[],
        "Error: unknown indexing state.",
    );
    let envs = spotlight_env(&fake);
    let root = root.to_string_lossy().into_owned();

    let off = run(&["lens", &root, "--spotlight", "off", "--json"], &[]);
    assert!(off.status.success());
    let auto = run(&["lens", &root, "--spotlight", "auto", "--json"], &envs);
    assert!(auto.status.success());
    assert_eq!(off.stdout, auto.stdout);
    assert!(
        !fake.log.exists() || fs::read_to_string(&fake.log).unwrap().trim().is_empty(),
        "unknown state must not probe or query"
    );
}

#[test]
fn trace_names_the_chosen_approach() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    write_file(&root.join("big.bin"), 2_000_000);
    let fake = fake_spotlight(dir.path(), &[&root.join("big.bin")]);
    let envs = spotlight_env(&fake);
    let root = root.to_string_lossy().into_owned();

    let off = run(&["lens", &root, "--spotlight", "off", "--trace", "--json"], &[]);
    assert!(off.status.success());
    let off_trace = String::from_utf8_lossy(&off.stderr);
    assert!(off_trace.contains("chosen=walk-only"));
    assert!(!off_trace.contains("spotlight query"));

    let on = run(&["lens", &root, "--spotlight", "on", "--trace", "--json"], &envs);
    assert!(on.status.success());
    let on_trace = String::from_utf8_lossy(&on.stderr);
    assert!(on_trace.contains("chosen=spotlight-preview+walk"));
    assert!(on_trace.contains("bench: preview="));
}
