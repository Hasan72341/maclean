mod common;

use common::{set_mtime, write};
use maclean_core::artifact::{Artifact, ArtifactCleaner};
use maclean_core::date::Date;
use maclean_core::project_artifacts::{self, GitProbe, ProjectScanOptions};
use maclean_core::safety::resolve;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn age_tree(path: &Path, date: Date) {
    if let Ok(metadata) = std::fs::symlink_metadata(path) {
        if metadata.is_dir() {
            for entry in std::fs::read_dir(path).unwrap().flatten() {
                age_tree(&entry.path(), date);
            }
        }
    }
    set_mtime(path, date);
}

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

    /// Dates `relative` and everything inside it, so a folder reads as untouched since.
    fn touch(&self, relative: &str, date: Date) {
        age_tree(&self.projects.join(relative), date);
    }

    fn options(&self, git: Option<String>) -> ProjectScanOptions<'static> {
        ProjectScanOptions {
            home: self.home.clone(),
            roots: Some(vec![self.projects.clone()]),
            recent_days: 7,
            min_bytes: 0,
            max_depth: 8,
            git,
            include_empty: false,
            progress: None,
            is_cancelled: None,
        }
    }

    /// Scans with no process holding anything open, so tests never run lsof.
    fn scan(&self, git: Option<String>) -> Vec<Artifact> {
        self.scan_with_open(git, Vec::new())
    }

    fn scan_with_open(&self, git: Option<String>, open: Vec<String>) -> Vec<Artifact> {
        project_artifacts::scan_with_open_paths(self.options(git), Some(open))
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

    let listed = project_artifacts::scan_with_open_paths(
        ProjectScanOptions {
            include_empty: true,
            ..fixture.options(None)
        },
        Some(Vec::new()),
    );
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].bytes, 0);
    assert!(listed[0].path.ends_with("web/node_modules"));
}

fn by_name(artifacts: &[Artifact], name: &str) -> Artifact {
    artifacts
        .iter()
        .find(|artifact| artifact.path.ends_with(&format!("/{}", name)))
        .unwrap_or_else(|| panic!("{} not listed", name))
        .clone()
}

#[test]
fn dotnet_bin_and_obj_need_a_project_file() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    // Without a project file, bin and obj are someone's folders.
    fixture.write("scripts/bin/Debug/tool.dll", 4096, None);
    fixture.write("scripts/obj/cache.bin", 4096, None);
    assert!(fixture.scan(None).is_empty());

    fixture.write("api/Api.csproj", 4096, None);
    fixture.write("api/bin/Release/net8.0/Api.dll", 4096, None);
    fixture.write("api/obj/project.assets.json", 4096, None);
    fixture.write("lib/Lib.fsproj", 4096, None);
    // A bin with no Debug or Release folder is not .NET output.
    fixture.write("lib/bin/run.sh", 4096, None);
    for path in ["api", "lib"] {
        fixture.touch(path, old);
    }

    let artifacts = fixture.scan(None);
    assert_eq!(fixture.names(&artifacts), vec!["api/bin", "api/obj"]);
    assert!(artifacts.iter().all(|artifact| artifact.autoselect));
    assert_eq!(by_name(&artifacts, "bin").group, ".NET build output");
}

#[test]
fn pycache_needs_bytecode() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("tool/pkg/__pycache__/notes.txt", 4096, None);
    fixture.touch("tool", old);
    assert!(fixture.scan(None).is_empty());

    fixture.write("tool/pkg/__pycache__/mod.cpython-312.pyc", 4096, None);
    fixture.touch("tool", old);
    let artifacts = fixture.scan(None);
    assert_eq!(fixture.names(&artifacts), vec!["tool/pkg/__pycache__"]);
    assert!(artifacts[0].autoselect);
    assert_eq!(artifacts[0].group, "Python bytecode");
}

#[test]
fn cargo_cachedir_tag_proves_a_target_folder() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    let tag = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by cargo.\n";
    // Relocated build output, with no Cargo.toml next to it and any name.
    fixture.write("builds/rust-out/debug/app", 4096, None);
    fixture.write("builds/rust-out/.rustc_info.json", 64, None);
    std::fs::write(fixture.projects.join("builds/rust-out/CACHEDIR.TAG"), tag).unwrap();
    // A note that only mentions cargo, unsigned, is someone's files.
    fixture.write("builds/notes/thesis.txt", 4096, None);
    std::fs::write(
        fixture.projects.join("builds/notes/CACHEDIR.TAG"),
        "Backup created by cargo-backup tool\n",
    )
    .unwrap();
    // Cargo's signed wording without Cargo's own files is not proof either.
    fixture.write("builds/copied/report.pdf", 4096, None);
    std::fs::write(fixture.projects.join("builds/copied/CACHEDIR.TAG"), tag).unwrap();
    // A folder whose tag was written by something else is left alone.
    fixture.write("builds/other/data.bin", 4096, None);
    std::fs::write(
        fixture.projects.join("builds/other/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n# created by some backup tool\n",
    )
    .unwrap();
    fixture.touch("builds", old);

    let artifacts = fixture.scan(None);
    assert_eq!(fixture.names(&artifacts), vec!["builds/rust-out"]);
    assert_eq!(artifacts[0].group, "Rust build output");
    assert!(artifacts[0].autoselect);
}

#[test]
fn signed_cache_stays_selected_when_git_does_not_ignore_it() {
    let Some(git) = GitProbe::executable() else {
        return;
    };
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    let repo = fixture.projects.join("svc");
    fixture.write("svc/Cargo.toml", 4096, None);
    fixture.write("svc/target/debug/svc", 4096, None);
    std::fs::write(
        repo.join("target/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55\n# created by cargo.\n",
    )
    .unwrap();
    fixture.write("site/package.json", 4096, None);
    fixture.write("site/dist/app.js", 4096, None);
    let result = maclean_core::process_runner::run(
        &git,
        &[
            "-C".to_string(),
            repo.to_string_lossy().into_owned(),
            "init".to_string(),
            "-q".to_string(),
        ],
        Duration::from_secs(30),
    );
    assert_eq!(result.status, 0, "{}", result.stderr);
    fixture.touch("svc", old);

    let artifacts = fixture.scan(Some(git));
    let target = by_name(&artifacts, "target");
    assert!(target.autoselect, "{}", target.detail);
    assert!(target.detail.contains("not in .gitignore"));
}

#[test]
fn project_local_derived_data_needs_xcode_contents() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("notes/DerivedData/list.txt", 4096, None);
    fixture.write("ios/App.xcodeproj/project.pbxproj", 4096, None);
    fixture.write("ios/DerivedData/Build/Products/Debug/App", 4096, None);
    fixture.write("mac/DerivedData/info.plist", 4096, None);
    fixture.write("mac/DerivedData/Index.noindex/x", 4096, None);
    for path in ["notes", "ios", "mac"] {
        fixture.touch(path, old);
    }

    let artifacts = fixture.scan(None);
    assert_eq!(
        fixture.names(&artifacts),
        vec!["ios/DerivedData", "mac/DerivedData"]
    );
    assert!(artifacts.iter().all(|artifact| artifact.autoselect));
    assert_eq!(artifacts[0].group, "Xcode derived data");
}

#[test]
fn folders_in_use_are_not_preselected() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("web/package.json", 4096, None);
    fixture.write("web/node_modules/esbuild/bin/esbuild", 4096, None);
    fixture.write("api/Cargo.toml", 4096, None);
    fixture.write("api/target/debug/api", 4096, None);
    // A sibling whose name starts the same is not inside.
    fixture.write("api/target-other/x", 4096, None);
    fixture.write("app/package.json", 4096, None);
    fixture.write("app/node_modules/dep/index.js", 4096, None);
    for path in ["web", "api", "app"] {
        fixture.touch(path, old);
    }
    let root = resolve(&fixture.projects.to_string_lossy());
    let open = vec![
        format!("{}/web/node_modules/esbuild/bin/esbuild", root),
        format!("{}/api/target", root),
        format!("{}/app/node_modules-old/file", root),
        "/dev/null".to_string(),
    ];

    let artifacts = fixture.scan_with_open(None, open);
    assert_eq!(
        fixture.names(&artifacts),
        vec!["api/target", "app/node_modules", "web/node_modules"]
    );
    for name in ["web/node_modules", "api/target"] {
        let artifact = artifacts
            .iter()
            .find(|artifact| artifact.path.ends_with(name))
            .unwrap();
        assert!(!artifact.autoselect, "{} is in use", name);
        assert!(artifact.detail.contains("in use"), "{}", artifact.detail);
    }
    let free = artifacts
        .iter()
        .find(|artifact| artifact.path.ends_with("app/node_modules"))
        .unwrap();
    assert!(free.autoselect);
    assert!(!free.detail.contains("in use"));
}

#[test]
fn artifacts_in_cloud_folders_need_review() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    let cloud = fixture.home.join("Library/CloudStorage/Dropbox/web");
    write(&cloud, "package.json", 4096);
    write(&cloud, "node_modules/dep/index.js", 4096);
    age_tree(&cloud, old);

    let artifacts = project_artifacts::scan_with_open_paths(
        ProjectScanOptions {
            roots: Some(vec![fixture.home.join("Library/CloudStorage")]),
            ..fixture.options(None)
        },
        Some(Vec::new()),
    );
    assert_eq!(artifacts.len(), 1);
    assert!(!artifacts[0].autoselect);
    assert!(artifacts[0].detail.contains("in a cloud folder"));
}

#[test]
fn a_recent_file_deep_inside_makes_the_folder_recent() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("api/Cargo.toml", 4096, None);
    fixture.write("api/target/debug/deps/api-1234", 4096, None);
    fixture.touch("api", old);
    assert!(fixture.scan(None)[0].autoselect);

    // A fresh build rewrote a file deep inside; the folders above kept their dates.
    let fresh = fixture.projects.join("api/target/debug/deps/api-1234");
    std::fs::write(&fresh, vec![0u8; 4096]).unwrap();
    for path in ["api/target", "api/target/debug", "api/target/debug/deps"] {
        set_mtime(&fixture.projects.join(path), old);
    }
    let artifacts = fixture.scan(None);
    assert!(!artifacts[0].autoselect);
    assert!(artifacts[0].detail.contains("recently active"));
}

#[test]
fn new_kinds_are_found_next_to_their_markers() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    for (relative, marker) in [
        ("py/.pytest_cache/v/cache/lastfailed", None),
        ("py/.mypy_cache/3.12/x.json", None),
        ("py/.ruff_cache/0.5/x", None),
        ("py/.tox/py312/x", Some("py/tox.ini")),
        (
            "infra/.terragrunt-cache/abc/main.tf",
            Some("infra/terragrunt.hcl"),
        ),
        ("nuxt/.output/server/index.mjs", Some("nuxt/package.json")),
        ("astro/.astro/types.d.ts", Some("astro/package.json")),
        ("expo/.expo/devices.json", Some("expo/package.json")),
        (
            "android/app/.cxx/Debug/x.o",
            Some("android/app/build.gradle"),
        ),
        ("js/coverage/lcov.info", Some("js/package.json")),
    ] {
        fixture.write(relative, 4096, None);
        if let Some(marker) = marker {
            fixture.write(marker, 4096, None);
        }
    }
    // Generated report folders can be committed work, so they need review.
    for path in ["py", "infra", "nuxt", "astro", "expo", "android", "js"] {
        fixture.touch(path, old);
    }

    let artifacts = fixture.scan(None);
    assert_eq!(
        fixture.names(&artifacts),
        vec![
            "android/app/.cxx",
            "astro/.astro",
            "expo/.expo",
            "infra/.terragrunt-cache",
            "js/coverage",
            "nuxt/.output",
            "py/.mypy_cache",
            "py/.pytest_cache",
            "py/.ruff_cache",
            "py/.tox",
        ]
    );
    assert!(!by_name(&artifacts, "coverage").autoselect);
    assert!(by_name(&artifacts, ".mypy_cache").autoselect);
    assert!(by_name(&artifacts, ".cxx").autoselect);
}

#[test]
fn applications_folders_are_not_walked() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("Applications/tool/package.json", 4096, None);
    fixture.write("Applications/tool/node_modules/dep/index.js", 4096, None);
    fixture.touch("Applications", old);
    assert!(fixture.scan(None).is_empty());
}

#[test]
fn a_cache_tag_does_not_preselect_a_virtualenv() {
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    fixture.write("ml/.venv/pyvenv.cfg", 4096, None);
    // uv writes this tag into every virtualenv it makes.
    std::fs::write(
        fixture.projects.join("ml/.venv/CACHEDIR.TAG"),
        "Signature: 8a477f597d28d172789f06886806bc55",
    )
    .unwrap();
    fixture.touch("ml", old);
    let artifacts = fixture.scan(None);
    assert_eq!(fixture.names(&artifacts), vec!["ml/.venv"]);
    assert!(!artifacts[0].autoselect);
}

#[test]
fn git_is_asked_once_per_repository_for_many_folders() {
    let Some(git) = GitProbe::executable() else {
        return;
    };
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    let repo = fixture.projects.join("mono");
    fixture.write("mono/.gitignore", 64, None);
    std::fs::write(repo.join(".gitignore"), "__pycache__/\n").unwrap();
    // Names Git would read as glob patterns, and spaces.
    fixture.write("mono/svc [a]/pkg/__pycache__/m.pyc", 4096, None);
    fixture.write("mono/svc*/__pycache__/m.pyc", 4096, None);
    fixture.write("mono/web app/package.json", 64, None);
    fixture.write("mono/web app/dist/app.js", 4096, None);
    // One file inside this one is committed, so it is not output to delete.
    fixture.write("mono/lib/package.json", 64, None);
    fixture.write("mono/lib/dist/kept.js", 4096, None);
    fixture.write("mono/lib/dist/other.js", 4096, None);

    let run_git = |args: &[&str]| {
        let mut full: Vec<String> = vec!["-C".to_string(), repo.to_string_lossy().into_owned()];
        full.extend(args.iter().map(|value| value.to_string()));
        let result = maclean_core::process_runner::run(&git, &full, Duration::from_secs(30));
        assert_eq!(result.status, 0, "{}", result.stderr);
    };
    run_git(&["init", "-q"]);
    run_git(&["add", ".gitignore", "lib/dist/kept.js"]);
    run_git(&[
        "-c",
        "user.name=t",
        "-c",
        "user.email=t@t",
        "commit",
        "-qm",
        "init",
    ]);
    fixture.touch("mono", old);

    let artifacts = fixture.scan(Some(git));
    assert_eq!(
        fixture.names(&artifacts),
        vec![
            "mono/svc [a]/pkg/__pycache__",
            "mono/svc*/__pycache__",
            "mono/web app/dist",
        ]
    );
    for artifact in &artifacts {
        if artifact.path.ends_with("__pycache__") {
            assert!(artifact.autoselect, "{}", artifact.detail);
            assert!(artifact.detail.contains("ignored by Git"));
        } else {
            assert!(!artifact.autoselect);
            assert!(artifact.detail.contains("not in .gitignore"));
        }
    }
}

/// The case the batched Git check could get wrong: an accented folder
/// inside a repository. The disk keeps the decomposed spelling, Git prints
/// the composed one, so a batch would not see the folder as tracked.
#[test]
fn committed_build_folders_inside_accented_folders_are_never_listed() {
    let Some(git) = GitProbe::executable() else {
        return;
    };
    for name in ["Cafe\u{301}", "Caf\u{e9}"] {
        let fixture = Fixture::new();
        let old = Date::now().adding_days(-60);
        let repo = fixture.projects.join("shop");
        fixture.write("shop/.keep", 1, None);
        fixture.write(&format!("shop/{name}/package.json"), 64, None);
        fixture.write(&format!("shop/{name}/dist/app.js"), 4096, None);
        let run = |arguments: &[&str]| {
            let mut all = vec!["-C".to_string(), repo.to_string_lossy().into_owned()];
            all.extend(arguments.iter().map(|argument| argument.to_string()));
            let result = maclean_core::process_runner::run(&git, &all, Duration::from_secs(30));
            assert_eq!(result.status, 0, "{}", result.stderr);
        };
        run(&["init", "-q"]);
        run(&["add", "-A"]);
        run(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "x"]);
        fixture.touch("shop", old);

        let artifacts = fixture.scan(Some(git.clone()));
        assert!(
            artifacts.iter().all(|artifact| !artifact.path.ends_with("/dist")),
            "a committed dist in {:?} was listed: {:?}",
            name,
            fixture.names(&artifacts)
        );
    }
}

#[test]
fn committed_folders_with_decomposed_accents_are_never_listed() {
    let Some(git) = GitProbe::executable() else {
        return;
    };
    let fixture = Fixture::new();
    let old = Date::now().adding_days(-60);
    // "Café" spelled with a combining accent, as some apps write it to disk.
    let name = "Cafe\u{301}";
    let repo = fixture.projects.join(name);
    fixture.write(&format!("{name}/package.json"), 64, None);
    fixture.write(&format!("{name}/dist/app.js"), 4096, None);
    fixture.write(&format!("{name}/node_modules/left-pad/index.js"), 4096, None);
    let run = |arguments: &[&str]| {
        let mut all = vec!["-C".to_string(), repo.to_string_lossy().into_owned()];
        all.extend(arguments.iter().map(|argument| argument.to_string()));
        let result = maclean_core::process_runner::run(&git, &all, Duration::from_secs(30));
        assert_eq!(result.status, 0, "{}", result.stderr);
    };
    run(&["init", "-q"]);
    run(&["add", "-A"]);
    run(&["-c", "user.name=t", "-c", "user.email=t@example.com", "commit", "-q", "-m", "x"]);
    fixture.touch(name, old);

    let artifacts = fixture.scan(Some(git));
    assert!(
        artifacts.iter().all(|artifact| !artifact.path.ends_with("/dist") && !artifact.path.ends_with("/node_modules")),
        "a committed dist was listed: {:?}",
        fixture.names(&artifacts)
    );
}
