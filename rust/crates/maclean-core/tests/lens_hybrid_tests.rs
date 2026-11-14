use maclean_core::lens_hybrid::{
    self, accuracy_rows, build_preview_tree, measure_paths, measure_paths_for_device,
    preview_with, run_hybrid, HybridRequest, PreviewError, PreviewOutcome, SpotlightFile,
    SpotlightMode,
};
use maclean_core::lens_tree::{self, LensOptions, LensProgress};
use maclean_core::spotlight::{
    CommandRunner, QueryError, QueryMethod, RunError, Spotlight, SpotlightConfig,
};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct FakeRunner {
    state: String,
    count: String,
    paths: Vec<u8>,
    query_delay: Duration,
    slow_all: bool,
    calls: Mutex<Vec<Vec<String>>>,
}

impl FakeRunner {
    fn new(state: &str, count: &str, paths: &[PathBuf]) -> FakeRunner {
        let mut encoded = Vec::new();
        for path in paths {
            encoded.extend_from_slice(path.as_os_str().as_bytes());
            encoded.push(0);
        }
        FakeRunner {
            state: state.to_string(),
            count: count.to_string(),
            paths: encoded,
            query_delay: Duration::ZERO,
            slow_all: false,
            calls: Mutex::new(Vec::new()),
        }
    }

    fn with_query_delay(mut self, delay: Duration) -> FakeRunner {
        self.query_delay = delay;
        self
    }

    fn with_all_queries_slow(mut self) -> FakeRunner {
        self.slow_all = true;
        self
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().map(|calls| calls.clone()).unwrap_or_default()
    }
}

impl CommandRunner for FakeRunner {
    fn run(
        &self,
        program: &Path,
        args: &[String],
        timeout: Duration,
    ) -> Result<Vec<u8>, RunError> {
        if let Ok(mut calls) = self.calls.lock() {
            let mut entry = vec![program.to_string_lossy().into_owned()];
            entry.extend(args.iter().cloned());
            calls.push(entry);
        }
        if program.to_string_lossy().contains("mdutil") {
            return Ok(self.state.clone().into_bytes());
        }
        if args.iter().any(|arg| arg == "-count") {
            return Ok(self.count.clone().into_bytes());
        }
        let slow = self.slow_all
            || args
                .last()
                .and_then(|query| query.rsplit(' ').next())
                .and_then(|value| value.parse::<i64>().ok())
                .map(|threshold| threshold <= 1_000_000)
                .unwrap_or(false);
        if slow && !self.query_delay.is_zero() {
            if self.query_delay > timeout {
                std::thread::sleep(timeout);
                return Err(RunError::TimedOut);
            }
            std::thread::sleep(self.query_delay);
        }
        Ok(self.paths.clone())
    }
}

fn write_file(path: &Path, bytes: usize) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, vec![3u8; bytes]).unwrap();
    path.to_path_buf()
}

fn allocated(path: &Path) -> i64 {
    (fs::symlink_metadata(path).unwrap().blocks() as i64).saturating_mul(512)
}

fn spotlight(runner: FakeRunner) -> Spotlight {
    Spotlight::new(
        Arc::new(runner),
        SpotlightConfig {
            method: QueryMethod::Mdfind,
            ..SpotlightConfig::default()
        },
    )
}

#[test]
fn skips_directories_packages_and_missing_items() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir_all(&root).unwrap();
    let package = root.join("Foo.app");
    let blob = write_file(&package.join("Contents/Resources/blob.bin"), 1_500_000);
    let plain = write_file(&root.join("plain.bin"), 1_100_000);
    let missing = root.join("gone.bin");

    let measured = measure_paths(
        &root,
        &[package.clone(), blob.clone(), plain.clone(), missing],
    );
    assert_eq!(measured.raw_items, 4);
    assert_eq!(measured.files.len(), 2);
    assert_eq!(measured.skipped_directories, 1);
    assert_eq!(measured.missing, 1);
    assert_eq!(measured.bytes, allocated(&blob) + allocated(&plain));
}

#[test]
fn sparse_files_use_allocated_size_not_logical_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sparse.img");
    let handle = fs::File::create(&path).unwrap();
    handle.set_len(64 * 1024 * 1024).unwrap();
    drop(handle);
    let metadata = fs::symlink_metadata(&path).unwrap();
    assert_eq!(metadata.len(), 64 * 1024 * 1024);
    let expected = allocated(&path);

    let measured = measure_paths(dir.path(), &[path]);
    assert_eq!(measured.files.len(), 1);
    assert_eq!(measured.bytes, expected);
    assert!(measured.bytes < 64 * 1024 * 1024);
}

#[test]
fn hard_links_are_counted_once() {
    let dir = tempfile::tempdir().unwrap();
    let first = write_file(&dir.path().join("one/data.bin"), 1_000_000);
    fs::create_dir_all(dir.path().join("two")).unwrap();
    let second = dir.path().join("two/data.bin");
    fs::hard_link(&first, &second).unwrap();

    let measured = measure_paths(dir.path(), &[first.clone(), second]);
    assert_eq!(measured.files.len(), 1);
    assert_eq!(measured.skipped_hard_links, 1);
    assert_eq!(measured.bytes, allocated(&first));
}

#[test]
fn other_devices_are_filtered_out() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_file(&dir.path().join("big.bin"), 1_000_000);
    let device = fs::symlink_metadata(dir.path()).unwrap().dev();
    let measured = measure_paths_for_device(dir.path(), &[file], device.wrapping_add(1));
    assert!(measured.files.is_empty());
    assert_eq!(measured.skipped_other_devices, 1);
}

#[test]
fn paths_outside_the_root_are_filtered_out() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let file = write_file(&outside.path().join("big.bin"), 1_000_000);
    let measured = measure_paths(root.path(), &[file]);
    assert!(measured.files.is_empty());
    assert_eq!(measured.skipped_outside_root, 1);
}

#[test]
fn preview_tree_aggregates_and_truncates_to_depth() {
    let root = Path::new("/r");
    let files = vec![
        SpotlightFile {
            path: PathBuf::from("/r/a/x.bin"),
            bytes: 100,
            device: 1,
            inode: 1,
        },
        SpotlightFile {
            path: PathBuf::from("/r/a/y.bin"),
            bytes: 50,
            device: 1,
            inode: 2,
        },
        SpotlightFile {
            path: PathBuf::from("/r/b/z.bin"),
            bytes: 25,
            device: 1,
            inode: 3,
        },
        SpotlightFile {
            path: PathBuf::from("/r/direct.bin"),
            bytes: 10,
            device: 1,
            inode: 4,
        },
    ];
    let node = build_preview_tree(root, &files, 1);
    assert_eq!(node.bytes, 185);
    assert_eq!(node.files, 4);
    assert_eq!(node.children.len(), 3);
    let a = node.children.iter().find(|child| child.name == "a").unwrap();
    assert!(a.is_directory);
    assert_eq!(a.bytes, 150);
    assert_eq!(a.files, 2);
    assert!(a.children.is_empty());
    let direct = node
        .children
        .iter()
        .find(|child| child.name == "direct.bin")
        .unwrap();
    assert!(!direct.is_directory);
    assert_eq!(direct.bytes, 10);
}

#[test]
fn preview_raises_the_threshold_when_the_query_is_slow() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_file(&dir.path().join("big.bin"), 1_000_000);
    let runner = FakeRunner::new("", "1", &[file]).with_query_delay(Duration::from_millis(80));
    let spotlight = spotlight(runner);
    let outcome = preview_with(
        dir.path(),
        2,
        &spotlight,
        Duration::from_secs(2),
        Duration::from_millis(50),
    )
    .unwrap();
    assert_eq!(outcome.threshold, 10_000_000);
    assert_eq!(outcome.attempts.len(), 2);
    assert_eq!(outcome.attempts[0].threshold, 1_000_000);
    assert_eq!(outcome.attempts[1].threshold, 10_000_000);
}

#[test]
fn a_timed_out_query_returns_no_preview() {
    let dir = tempfile::tempdir().unwrap();
    let file = write_file(&dir.path().join("big.bin"), 1_000_000);
    let runner = FakeRunner::new("", "1", &[file])
        .with_query_delay(Duration::from_millis(100))
        .with_all_queries_slow();
    let spotlight = Spotlight::new(
        Arc::new(runner),
        SpotlightConfig {
            method: QueryMethod::Mdfind,
            query_timeout: Duration::from_millis(50),
            ..SpotlightConfig::default()
        },
    );
    let result = preview_with(
        dir.path(),
        2,
        &spotlight,
        Duration::from_millis(400),
        Duration::from_millis(50),
    );
    assert!(matches!(
        result,
        Err(PreviewError::Query(QueryError::TimedOut))
    ));
}

#[test]
fn hybrid_final_result_matches_a_walk_only_run() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write_file(&root.join("a/big.bin"), 2_000_000);
    write_file(&root.join("b/big.bin"), 3_000_000);
    write_file(&root.join("small.txt"), 10);

    let options = LensOptions::default();
    let exact = lens_tree::scan(root, &options, &LensProgress::new());
    let runner = FakeRunner::new(
        "Indexing enabled.",
        "1",
        &[root.join("a/big.bin")],
    );
    let spotlight = spotlight(runner);
    let plan = lens_hybrid::plan(root, &spotlight, SpotlightMode::Auto);
    assert!(plan.usable);

    let mut preview_seen = false;
    let run = run_hybrid(
        HybridRequest {
            root,
            options: &options,
            progress: &LensProgress::new(),
            spotlight: &spotlight,
            plan,
            depth: 3,
            budget: Duration::from_secs(2),
        },
        &mut |preview: &PreviewOutcome| {
            preview_seen = true;
            assert!(preview.provisional);
        },
    );
    assert!(preview_seen);
    let preview = run.preview.expect("preview");
    assert!(preview.covered_bytes > 0);
    assert_eq!(run.result.root.node(3), exact.root.node(3));
}

#[test]
fn disabled_indexing_never_calls_mdfind() {
    let dir = tempfile::tempdir().unwrap();
    let runner = FakeRunner::new("Indexing disabled.", "1", &[]);
    let runner = Arc::new(runner);
    let spotlight = Spotlight::new(
        runner.clone(),
        SpotlightConfig {
            method: QueryMethod::Mdfind,
            ..SpotlightConfig::default()
        },
    );
    let plan = lens_hybrid::plan(dir.path(), &spotlight, SpotlightMode::Auto);
    assert!(!plan.usable);
    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert!(calls[0][0].contains("mdutil"));
}

#[test]
fn off_mode_touches_no_spotlight_tool_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let runner = Arc::new(FakeRunner::new("Indexing enabled.", "1", &[]));
    let spotlight = Spotlight::new(
        runner.clone(),
        SpotlightConfig {
            method: QueryMethod::Mdfind,
            ..SpotlightConfig::default()
        },
    );
    let plan = lens_hybrid::plan(dir.path(), &spotlight, SpotlightMode::Off);
    assert!(!plan.usable);
    assert!(runner.calls().is_empty());
}

#[test]
fn accuracy_rows_compare_preview_with_exact_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let a_big = write_file(&root.join("a/big.bin"), 4_000_000);
    write_file(&root.join("b/small.txt"), 1_000);
    write_file(&root.join("c/big.bin"), 2_000_000);

    let exact = lens_tree::scan(root, &LensOptions::default(), &LensProgress::new());
    let preview_files = vec![SpotlightFile {
        path: a_big.clone(),
        bytes: allocated(&a_big),
        device: fs::symlink_metadata(&a_big).unwrap().dev(),
        inode: fs::symlink_metadata(&a_big).unwrap().ino(),
    }];
    let preview = build_preview_tree(root, &preview_files, 3);
    let rows = accuracy_rows(&preview, &exact.root, root);
    let root_row = &rows[0];
    assert_eq!(root_row.preview_bytes, preview.bytes);
    assert!(root_row.exact_bytes >= root_row.preview_bytes);
    let a = rows.iter().find(|row| row.name == "a").unwrap();
    assert!(a.covered_percent.unwrap() > 0.0);
    let b = rows.iter().find(|row| row.name == "b").unwrap();
    assert_eq!(b.preview_bytes, 0);
    assert_eq!(b.covered_percent, Some(0.0));
    let c = rows.iter().find(|row| row.name == "c").unwrap();
    assert_eq!(c.preview_bytes, 0);
}
