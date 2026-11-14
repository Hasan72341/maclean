mod common;

use common::{set_mtime, write};
use maclean_core::artifact::{Artifact, ArtifactCleaner};
use maclean_core::date::Date;
use maclean_core::project_artifacts::{self, GitProbe, ProjectScanOptions};
use maclean_core::safety::resolve;
use std::path::{Path, PathBuf};
use std::time::Duration;

struct Fixture {
    home: PathBuf,
    projects: PathBuf,
    _dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        let projects = home.join("Projects");
        std::fs::create_dir_all(&projects).unwrap();
        Fixture {
            home,
            projects,
            _dir: dir,
        }
    }

    fn write(&self, relative: &str, bytes: usize, age: Option<Date>) -> PathBuf {
        let url = write(&self.projects, relative, bytes);
        if let Some(age) = age {
            set_mtime(&url, age);
        }
        url
    }

    fn touch(&self, relative: &str, date: Date) {
        set_mtime(&self.projects.join(relative), date);
    }

    fn scan(&self, git: Option<String>) -> Vec<Artifact> {
        project_artifacts::scan(ProjectScanOptions {
            home: self.home.clone(),
            roots: Some(vec![self.projects.clone()]),
            recent_days: 7,
            min_bytes: 0,
            max_depth: 8,
            git,
            include_empty: false,
            progress: None,
            is_cancelled: None,
        })
    }

    fn names(&self, artifacts: &[Artifact]) -> Vec<String> {
        let prefix = format!("{}/", resolve(&self.projects.to_string_lossy()));
        let mut names: Vec<String> = artifacts
            .iter()
            .map(|artifact| artifact.path.trim_start_matches(&prefix).to_string())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn finds_old_node_modules_next_to_package_json() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("web/package.json", 4096, Some(old));
    fixture.write("web/node_modules/left-pad/index.js", 4096, None);
    fixture.write(
        "web/node_modules/left-pad/node_modules/x/index.js",
        4096,
        None,
    );
    fixture.touch("web/node_modules", old);

    let artifacts = fixture.scan(None);

    assert_eq!(fixture.names(&artifacts), vec!["web/node_modules"]);
    assert!(artifacts[0].autoselect);
    assert_eq!(artifacts[0].group, "Node.js dependencies");
    assert_eq!(
        artifacts[0].allowed_root,
        resolve(&fixture.projects.join("web").to_string_lossy())
    );
}

#[test]
fn ignores_folders_without_their_project_marker() {
    let fixture = Fixture::new();
    fixture.write("photos/node_modules/a.txt", 4096, None);
    fixture.write("notes/build/report.pdf", 4096, None);
    fixture.write("notes/target/plan.txt", 4096, None);

    assert!(fixture.scan(None).is_empty());
}

#[test]
fn recent_projects_are_not_preselected() {
    let fixture = Fixture::new();
    fixture.write("api/Cargo.toml", 4096, None);
    fixture.write("api/target/debug/api", 4096, None);

    let artifacts = fixture.scan(None);
    assert_eq!(fixture.names(&artifacts), vec!["api/target"]);
    assert!(!artifacts[0].autoselect);
    assert!(artifacts[0].detail.contains("recently active"));
}

#[test]
fn ambiguous_folders_need_review_outside_git() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("site/package.json", 4096, Some(old));
    fixture.write("site/dist/app.js", 4096, None);
    fixture.touch("site/dist", old);

    let artifacts = fixture.scan(None);
    assert_eq!(fixture.names(&artifacts), vec!["site/dist"]);
    assert!(!artifacts[0].autoselect);
}

#[test]
fn virtualenv_needs_pyvenv_cfg() {
    let fixture = Fixture::new();
    fixture.write("ml/venv/lib/site.py", 4096, None);
    assert!(fixture.scan(None).is_empty());

    fixture.write("ml/.venv/pyvenv.cfg", 4096, None);
    assert_eq!(fixture.names(&fixture.scan(None)), vec!["ml/.venv"]);
}

#[test]
fn skips_nested_repositories() {
    let fixture = Fixture::new();
    fixture.write(
        "tool/package.json",
        4096,
        Some(Date::now().adding_days(-60)),
    );
    fixture.write("tool/node_modules/.git/HEAD", 4096, None);
    assert!(fixture.scan(None).is_empty());
}

#[test]
fn git_tracked_folders_are_skipped_and_ignored_ones_selected() {
    let Some(git) = GitProbe::executable() else {
        return;
    };
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    let repo = fixture.projects.join("app");
    fixture.write("app/package.json", 4096, Some(old));
    fixture.write("app/.gitignore", 4096, Some(old));
    std::fs::write(repo.join(".gitignore"), "node_modules/\n").unwrap();
    fixture.write("app/dist/committed.js", 4096, None);
    fixture.write("app/build/output.js", 4096, None);
    fixture.write("app/node_modules/dep/index.js", 4096, None);

    let run_git = |args: &[&str]| {
        let mut full: Vec<String> = vec!["-C".to_string(), repo.to_string_lossy().into_owned()];
        full.extend(args.iter().map(|value| value.to_string()));
        let result = maclean_core::process_runner::run(&git, &full, Duration::from_secs(30));
        assert_eq!(result.status, 0, "{}", result.stderr);
    };
    run_git(&["init", "-q"]);
    run_git(&["add", "package.json", ".gitignore", "dist/committed.js"]);
    run_git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-qm",
        "init",
    ]);
    for path in ["app/package.json", "app/node_modules", "app/build"] {
        fixture.touch(path, old);
    }

    let artifacts = fixture.scan(Some(git));
    assert_eq!(
        fixture.names(&artifacts),
        vec!["app/build", "app/node_modules"]
    );
    let by_name: std::collections::HashMap<String, &Artifact> = artifacts
        .iter()
        .map(|artifact| {
            (
                Path::new(&artifact.path)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                artifact,
            )
        })
        .collect();
    assert!(by_name["node_modules"].autoselect);
    assert!(
        !by_name["build"].autoselect,
        "build is not ignored by Git, so it needs review"
    );
}

#[test]
fn cleaner_moves_selected_artifacts_only() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("web/package.json", 4096, Some(old));
    fixture.write("web/node_modules/dep/index.js", 4096, None);
    fixture.touch("web/node_modules", old);
    fixture.write("site/package.json", 4096, Some(old));
    fixture.write("site/dist/app.js", 4096, None);
    fixture.touch("site/dist", old);

    let artifacts = fixture.scan(None);
    let result = ArtifactCleaner::new(fixture.home.clone()).clean(&artifacts, true, true, false);

    assert_eq!(result.deleted.len(), 1);
    assert!(!fixture.projects.join("web/node_modules").exists());
    assert!(fixture.projects.join("site/dist").exists());
    assert!(fixture.projects.join("web/package.json").exists());
}

#[test]
fn empty_artifacts_are_hidden_unless_requested() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("web/package.json", 4096, Some(old));
    std::fs::create_dir_all(fixture.projects.join("web/node_modules")).unwrap();
    fixture.touch("web/node_modules", old);

    let default = fixture.scan(None);
    assert!(default.is_empty());

    let listed = project_artifacts::scan(ProjectScanOptions {
        home: fixture.home.clone(),
        roots: Some(vec![fixture.projects.clone()]),
        recent_days: 7,
        min_bytes: 0,
        max_depth: 8,
        git: None,
        include_empty: true,
        progress: None,
        is_cancelled: None,
    });
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].bytes, 0);
    assert!(listed[0].path.ends_with("web/node_modules"));
}
