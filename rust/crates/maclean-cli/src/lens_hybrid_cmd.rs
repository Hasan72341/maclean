use super::{
    abbreviated, chown_path, home_directory, human_bytes, padded, print_json, stdout_is_tty, CliError,
    ParsedArgs,
};
use crate::analyze_view;
use crate::tui::{self, Tone};
use std::io::IsTerminal;
use maclean_core::date::Date;
use maclean_core::json;
use maclean_core::lens::LensNode;
use maclean_core::lens_archive;
use maclean_core::lens_cache::{CacheOutcome, CacheReport, EventSource};
use maclean_core::lens_hybrid::{
    self, AccuracyRow, HybridRequest, Plan, PreviewOutcome, PreviewSkips, QueryAttempt,
    SpotlightMode, PREVIEW_BUDGET,
};
use maclean_core::lens_tree::{self, LensItem, LensOptions, LensProgress, LensResult};
use maclean_core::rules;
use maclean_core::spotlight::Spotlight;
use serde::Serialize;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LensMode {
    Default,
    Fast,
    Full,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PreviewPayload<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    provisional: bool,
    threshold: i64,
    method: &'a str,
    covered_bytes: i64,
    covered_files: i64,
    raw_items: usize,
    total_seconds: f64,
    query_seconds: f64,
    measure_seconds: f64,
    skipped: &'a PreviewSkips,
    attempts: &'a [QueryAttempt],
    node: &'a LensNode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AccuracyPayload<'a> {
    root: &'a str,
    threshold: i64,
    method: &'a str,
    provisional: bool,
    preview_bytes: i64,
    exact_bytes: i64,
    covered_percent: Option<f64>,
    rows: &'a [AccuracyRow],
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FastPayload<'a> {
    mode: &'static str,
    approximate: bool,
    threshold_bytes: i64,
    covered_bytes: i64,
    covered_files: i64,
    #[serde(flatten)]
    node: &'a LensNode,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FallbackPayload<'a> {
    mode: &'static str,
    approximate: bool,
    fallback_reason: &'a str,
    #[serde(flatten)]
    node: &'a LensNode,
}

struct ExactRun {
    result: LensResult,
    snapshot_ready: bool,
    ninety_seconds: Option<f64>,
}

#[cfg(target_os = "macos")]
extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, priority: libc::c_int) -> libc::c_int;
}

/// Keep the preview from competing with the exact walk for CPU. Spotlight
/// itself answers in the daemon, so the background work is measuring hits.
fn lower_preview_priority() {
    #[cfg(target_os = "macos")]
    unsafe {
        // QOS_CLASS_UTILITY
        let _ = pthread_set_qos_class_self_np(0x11, 0);
    }
}

/// Samples the walk's accumulated bytes so the benchmark can report the time
/// at which 90% of the final total was accounted for.
struct ProgressTimeline {
    samples: Arc<Mutex<Vec<(f64, i64)>>>,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ProgressTimeline {
    fn start(progress: Arc<LensProgress>) -> ProgressTimeline {
        let samples = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let writer = Arc::clone(&samples);
        let flag = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            let started = Instant::now();
            while !flag.load(Ordering::Relaxed) {
                let bytes = progress.snapshot().bytes;
                if let Ok(mut list) = writer.lock() {
                    list.push((started.elapsed().as_secs_f64(), bytes));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        ProgressTimeline {
            samples,
            stop,
            handle: Some(handle),
        }
    }

    fn finish(mut self, total: i64) -> Option<f64> {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
        if total <= 0 {
            return Some(0.0);
        }
        let target = total as f64 * 0.9;
        let samples = self.samples.lock().ok()?;
        samples
            .iter()
            .find(|(_, bytes)| *bytes as f64 >= target)
            .map(|(seconds, _)| *seconds)
    }
}

/// Whether the result opens in the folder browser: plain text output on a
/// terminal someone is typing at.
fn interactive_view(args: &ParsedArgs) -> bool {
    !args.has("--json")
        && !args.has("--stream")
        && !args.has("--no-input")
        && !args.has("--verbose")
        && !args.has("--trace")
        && !args.has("--debug")
        && args.last_value("--archive").is_none()
        && tui::stdin_is_tty()
        && stdout_is_tty()
}

/// The spinner shown while a folder is mapped. Whoever prints the result
/// stops it first, so the two never share a line.
static SCAN_SPINNER: Mutex<Option<tui::Spinner>> = Mutex::new(None);

fn stop_scan_spinner() {
    if let Ok(mut spinner) = SCAN_SPINNER.lock() {
        spinner.take();
    }
}

/// Keeps the progress readers alive for the duration of a command and stops
/// them on every return path.
struct ProgressThreads {
    stop: Arc<AtomicBool>,
    handles: Vec<std::thread::JoinHandle<()>>,
}

impl ProgressThreads {
    fn start(args: &ParsedArgs, progress: Arc<LensProgress>, label: &str) -> ProgressThreads {
        let stop = Arc::new(AtomicBool::new(false));
        let mut handles = Vec::new();

        let quiet = args.has("--json")
            || args.has("--stream")
            || args.has("--verbose")
            || args.has("--trace")
            || args.has("--debug")
            || args.last_value("--archive").is_some();
        if !quiet && stdout_is_tty() && io::stderr().is_terminal() {
            if let Ok(mut slot) = SCAN_SPINNER.lock() {
                *slot = Some(tui::Spinner::start(&format!("Mapping {}…", label)));
            }
            let progress = Arc::clone(&progress);
            let flag = Arc::clone(&stop);
            let label = label.to_string();
            handles.push(std::thread::spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(150));
                    let snapshot = progress.snapshot();
                    if snapshot.files > 0 {
                        if let Ok(slot) = SCAN_SPINNER.lock() {
                            if let Some(spinner) = slot.as_ref() {
                                spinner.set_label(&format!(
                                    "Mapping {} · {} files · {}",
                                    label,
                                    analyze_view::count(snapshot.files),
                                    human_bytes(snapshot.bytes)
                                ));
                            }
                        }
                    }
                }
                stop_scan_spinner();
            }));
        }

        if args.has("--verbose") {
            let progress = Arc::clone(&progress);
            let flag = Arc::clone(&stop);
            handles.push(std::thread::spawn(move || {
                let mut last = Instant::now();
                while !flag.load(Ordering::Relaxed) {
                    std::thread::sleep(Duration::from_millis(50));
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    if last.elapsed() < Duration::from_secs(1) {
                        continue;
                    }
                    last = Instant::now();
                    let snapshot = progress.snapshot();
                    eprint!(
                        "\r{} files · {} folders · {}    ",
                        snapshot.files,
                        snapshot.folders,
                        human_bytes(snapshot.bytes)
                    );
                    let _ = io::stderr().flush();
                }
            }));
        }

        if let Some(file) = args.last_value("--progress-file").map(str::to_string) {
            let progress = Arc::clone(&progress);
            let flag = Arc::clone(&stop);
            handles.push(std::thread::spawn(move || {
                let mut last = Instant::now();
                while !flag.load(Ordering::Relaxed) {
                    if Path::new(&format!("{}.cancel", file)).exists() {
                        progress.cancel();
                    }
                    if last.elapsed() >= Duration::from_millis(500) {
                        last = Instant::now();
                        let snapshot = progress.snapshot();
                        let _ = std::fs::write(
                            &file,
                            format!(
                                "{}\t{}\t{}\t{}\t{}",
                                snapshot.files,
                                snapshot.folders,
                                snapshot.bytes,
                                snapshot.unreadable,
                                snapshot.current
                            ),
                        );
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }));
        }

        ProgressThreads { stop, handles }
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for handle in self.handles.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for ProgressThreads {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Writes the map of what a folder's "smaller items" entry stands for: every
/// entry of `folder` that the map does not show by name, each measured.
///
/// The names it does show come on standard input as a JSON array. The answer
/// is an archive like a scan's, the folder at its root and the items as its
/// children, so the app reads both the same way.
fn folded_command(args: &ParsedArgs, folder: &str) -> Result<i32, CliError> {
    use std::io::Read;
    let Some(archive) = args.last_value("--archive") else {
        return Err(CliError::new("--folded-of needs --archive <file>", 2));
    };
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| CliError::new(format!("could not read the kept names: {}", error), 2))?;
    let kept: Vec<String> = if input.trim().is_empty() {
        Vec::new()
    } else {
        serde_json::from_str(&input)
            .map_err(|error| CliError::new(format!("invalid kept names: {}", error), 2))?
    };
    let path = maclean_core::safety::standardized(folder);
    if !Path::new(&path).is_dir() {
        return Err(CliError::new(format!("not a folder: {}", path), 2));
    }
    let item = |path: String, name: String, children: Vec<LensItem>| LensItem {
        path,
        name,
        is_directory: true,
        is_package: false,
        is_aggregate: false,
        aggregate_count: 0,
        kind: lens_tree::LensKind::Other,
        bytes: 0,
        files: 0,
        folders: 0,
        modified: None,
        children,
        kind_bytes: vec![0; lens_tree::LensKind::ALL.len()],
        unreadable: 0,
    };
    let name = Path::new(&path)
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.clone());
    let shown = kept
        .into_iter()
        .map(|name| item(format!("{}/{}", path.trim_end_matches('/'), name), name, Vec::new()))
        .collect();
    let mut root = item(path, name, shown);
    let items = lens_tree::folded_items(&root);
    root.bytes = items.iter().map(|item| item.bytes).sum();
    root.files = items.iter().map(|item| item.files).sum();
    root.folders = items.iter().filter(|item| item.is_directory).count() as i64;
    let count = items.len();
    root.children = items;
    let result = LensResult {
        root,
        largest: Vec::new(),
        duration: 0.0,
        unreadable_samples: Vec::new(),
        cancelled: false,
        volume_total: None,
        volume_available: None,
    };
    let (data, _) = lens_archive::encode(&result, Date::now());
    let Some(data) = data else {
        return Err(CliError::new("could not encode the items", 1));
    };
    std::fs::write(archive, &data)
        .map_err(|error| CliError::new(format!("could not write the items: {}", error), 1))?;
    println!("{} items · {}", count, human_bytes(result.root.bytes));
    Ok(0)
}

pub fn lens_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let command_started = Instant::now();
    if let Some(folder) = args.last_value("--folded-of") {
        return folded_command(args, folder);
    }
    if let Some(directory) = args.last_value("--cache-dir") {
        std::env::set_var("MACLEAN_LENS_CACHE", directory);
    }
    if args.has("--clear-cache") {
        let removed = lens_archive::clear();
        println!(
            "Cleared {} from {}.",
            crate::tui::amount(removed, "lens snapshot"),
            lens_archive::directory().display()
        );
        return Ok(0);
    }

    let home = home_directory();
    // Mole's MO_ANALYZE_PATH names the folder when the command line does not.
    let mut args = args.clone();
    if args.positionals.is_empty() {
        if let Some(path) = std::env::var("MO_ANALYZE_PATH").ok().filter(|path| !path.trim().is_empty()) {
            args.positionals.push(path);
        }
    }
    let args = &args;
    if crate::mole_compat::entered_as_mole() && args.has("--json") && args.positionals.is_empty() {
        print_json(&mole_overview_json(&home))?;
        return Ok(0);
    }
    let root = args
        .positionals
        .first()
        .map(|path| PathBuf::from(rules::expand_tilde(path)))
        .unwrap_or_else(|| home.clone());
    let depth = args
        .last_value("--depth")
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(3)
        .clamp(0, 10);
    let top = args
        .last_value("--top")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(20)
        .max(1);

    if !root.exists() {
        return Err(CliError::new(
            format!("not found: {}", root.to_string_lossy()),
            2,
        ));
    }

    let mode = requested_mode(args)?;
    let trace = args.has("--trace") || args.has("--debug");
    let spotlight = Spotlight::system();
    let spotlight_mode = match args.last_value("--spotlight") {
        Some(value) => SpotlightMode::parse(value).ok_or_else(|| {
            CliError::new(
                format!(
                    "invalid --spotlight value '{}' (expected auto, on or off)",
                    value
                ),
                2,
            )
        })?,
        None => SpotlightMode::Auto,
    };

    if args.has("--preview-accuracy") {
        return preview_accuracy_command(args, &root, depth, spotlight_mode, trace, &spotlight);
    }

    if args.has("--preview") {
        return legacy_preview(
            args,
            &root,
            &home,
            depth,
            top,
            spotlight_mode,
            trace,
            &spotlight,
            command_started,
        );
    }

    let options = LensOptions::default();
    let root_text = maclean_core::safety::standardized(&root.to_string_lossy());
    let progress = Arc::new(LensProgress::new());
    let mut progress_threads = ProgressThreads::start(args, Arc::clone(&progress), &abbreviated(&root_text, &home));

    let code = match mode {
        LensMode::Full => {
            if trace {
                eprintln!("trace: spotlight chosen=walk-only reason=full mode");
            }
            let run = run_and_measure_exact(args, &root, depth, &progress, &options, None, trace)?;
            let exact_seconds = command_started.elapsed().as_secs_f64();
            progress_threads.stop();
            if trace {
                print_bench(
                    None,
                    Some(exact_seconds),
                    Some(exact_seconds),
                    run.ninety_seconds,
                );
            }
            finish_exact(args, &run, &root_text, &home, depth, top, &options, None)?
        }
        LensMode::Fast => run_fast(
            args,
            &root,
            &root_text,
            &home,
            depth,
            top,
            &progress,
            &options,
            &spotlight,
            spotlight_mode,
            trace,
            command_started,
        )?,
        LensMode::Default => run_default(
            args,
            &root,
            &root_text,
            &home,
            depth,
            top,
            &progress,
            &options,
            &spotlight,
            spotlight_mode,
            trace,
            command_started,
        )?,
    };
    progress_threads.stop();
    Ok(code)
}

fn requested_mode(args: &ParsedArgs) -> Result<LensMode, CliError> {
    if let Some(value) = args.last_value("--mode") {
        return match value.trim().to_ascii_lowercase().as_str() {
            "fast" => Ok(LensMode::Fast),
            "full" => Ok(LensMode::Full),
            _ => Err(CliError::new(
                format!("invalid --mode value '{}' (expected fast or full)", value),
                2,
            )),
        };
    }
    // Mole's JSON has exact sizes only.
    if crate::mole_compat::entered_as_mole() && args.has("--json") {
        return Ok(LensMode::Full);
    }
    if args.has("--fast") {
        return Ok(LensMode::Fast);
    }
    if args.has("--full") {
        return Ok(LensMode::Full);
    }
    if let Some(value) = args.last_value("--spotlight") {
        if value.trim().eq_ignore_ascii_case("off") {
            return Ok(LensMode::Full);
        }
    }
    Ok(LensMode::Default)
}

#[allow(clippy::too_many_arguments)]
fn run_default(
    args: &ParsedArgs,
    root: &Path,
    root_text: &str,
    home: &Path,
    depth: i64,
    top: usize,
    progress: &Arc<LensProgress>,
    options: &LensOptions,
    spotlight: &Spotlight,
    spotlight_mode: SpotlightMode,
    trace: bool,
    command_started: Instant,
) -> Result<i32, CliError> {
    let stream = args.has("--stream");
    let preview_wanted = stream
        || stdout_is_tty()
        || trace
        || args.last_value("--spotlight").is_some();
    if !preview_wanted {
        // Scripts and `--json` on a pipe get exactly the full result, with no
        // Spotlight work at all.
        let run = run_and_measure_exact(args, root, depth, progress, options, None, trace)?;
        return finish_exact(args, &run, root_text, home, depth, top, options, None);
    }

    let plan = lens_hybrid::plan(root, spotlight, spotlight_mode);
    print_plan_trace(&plan, trace);
    // The browser has its own progress line; a provisional tree above it
    // would only be read twice.
    let emit_preview = stream || (stdout_is_tty() && !args.has("--json") && !interactive_view(args));

    if stream {
        // Preview and exact share stdout, so the preview has to be written
        // before the exact line. The walk runs alongside it.
        let (run, preview_seconds, preview_error, walk_seconds) =
            std::thread::scope(|scope| {
                let walk = scope.spawn(|| {
                    let started = Instant::now();
                    let result =
                        run_and_measure_exact(args, root, depth, progress, options, None, trace);
                    (result, started.elapsed().as_secs_f64())
                });
                let mut preview_seconds = None;
                let mut preview_error = None;
                if plan.usable {
                    lower_preview_priority();
                    match lens_hybrid::preview(root, depth, spotlight, PREVIEW_BUDGET) {
                        Ok(outcome) => {
                            preview_seconds = Some(command_started.elapsed().as_secs_f64());
                            let _ = write_preview(&outcome, args, home, top, depth, true);
                        }
                        Err(error) => preview_error = Some(error.to_string()),
                    }
                }
                let (walked, walk_seconds) = walk
                    .join()
                    .unwrap_or_else(|_| (Err(CliError::new("lens walk failed", 1)), 0.0));
                (walked, preview_seconds, preview_error, walk_seconds)
            });
        let run = run?;
        let exact_seconds = command_started.elapsed().as_secs_f64();
        if trace {
            if let Some(error) = preview_error {
                eprintln!("trace: spotlight preview unavailable: {}", error);
            }
            print_bench(
                preview_seconds,
                Some(exact_seconds),
                Some(walk_seconds),
                run.ninety_seconds,
            );
        }
        return finish_exact(args, &run, root_text, home, depth, top, options, None);
    }

    // The default hybrid must not make the exact result wait for the preview:
    // the walk stays on this thread and the preview reports on its own.
    let preview_slot: Arc<Mutex<(Option<f64>, Option<String>)>> =
        Arc::new(Mutex::new((None, None)));
    let mut exact_seconds = 0.0;
    let mut walk_seconds = 0.0;
    let mut ninety = None;
    let mut preview_seconds = None;
    let mut preview_error = None;

    std::thread::scope(|scope| -> Result<(), CliError> {
        let slot = Arc::clone(&preview_slot);
        let result_slot = Arc::clone(&preview_slot);
        let preview_handle = if plan.usable {
            let root = root.to_path_buf();
            let home = home.to_path_buf();
            Some(scope.spawn(move || {
                lower_preview_priority();
                match lens_hybrid::preview(&root, depth, spotlight, PREVIEW_BUDGET) {
                    Ok(outcome) => {
                        let seconds = command_started.elapsed().as_secs_f64();
                        if emit_preview {
                            let text = preview_text(&outcome, &home, top, depth);
                            eprint!("{}", text);
                            let _ = io::stderr().flush();
                        }
                        if let Ok(mut value) = slot.lock() {
                            value.0 = Some(seconds);
                        }
                    }
                    Err(error) => {
                        if let Ok(mut value) = slot.lock() {
                            value.1 = Some(error.to_string());
                        }
                    }
                }
            }))
        } else {
            None
        };

        let walk_started = Instant::now();
        let run = run_and_measure_exact(args, root, depth, progress, options, None, trace)?;
        walk_seconds = walk_started.elapsed().as_secs_f64();
        exact_seconds = command_started.elapsed().as_secs_f64();
        ninety = run.ninety_seconds;
        if emit_preview {
            // Text mode promises the preview first; the walk itself already
            // finished at its own pace, only the display waits.
            if let Some(handle) = preview_handle {
                let _ = handle.join();
            }
            finish_exact(args, &run, root_text, home, depth, top, options, None)?;
        } else {
            finish_exact(args, &run, root_text, home, depth, top, options, None)?;
            if let Some(handle) = preview_handle {
                let _ = handle.join();
            }
        }
        if let Ok(value) = result_slot.lock() {
            preview_seconds = value.0;
            preview_error = value.1.clone();
        }
        Ok(())
    })?;

    if trace {
        if let Some(error) = preview_error {
            eprintln!("trace: spotlight preview unavailable: {}", error);
        }
        print_bench(
            preview_seconds,
            Some(exact_seconds),
            Some(walk_seconds),
            ninety,
        );
    }
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
fn run_fast(
    args: &ParsedArgs,
    root: &Path,
    root_text: &str,
    home: &Path,
    depth: i64,
    top: usize,
    progress: &Arc<LensProgress>,
    options: &LensOptions,
    spotlight: &Spotlight,
    spotlight_mode: SpotlightMode,
    trace: bool,
    command_started: Instant,
) -> Result<i32, CliError> {
    let plan = lens_hybrid::plan(root, spotlight, spotlight_mode);
    print_plan_trace(&plan, trace);

    let needs_exact = args.has("--archive") || args.has("--save");
    let mut fallback: Option<String> = None;
    // A fast-mode tree that is already available seeds the exact walk with its
    // biggest folders first; it never contributes bytes to the result.
    let mut hint: Option<PreviewOutcome> = None;

    if plan.usable || plan.probe_uncertain {
        match lens_hybrid::preview(root, depth, spotlight, PREVIEW_BUDGET) {
            Ok(outcome)
                if !needs_exact
                    && (outcome.covered_files > 0
                        || outcome.node.bytes > 0
                        || root_is_empty(root)) =>
            {
                write_fast(&outcome, args, home, top, depth)?;
                if trace {
                    print_preview_trace(&outcome);
                    print_bench(
                        Some(command_started.elapsed().as_secs_f64()),
                        None,
                        None,
                        None,
                    );
                }
                return Ok(0);
            }
            Ok(outcome) => {
                if !needs_exact {
                    fallback = Some(format!(
                        "Spotlight returned no results above {}",
                        human_bytes(outcome.threshold)
                    ));
                }
                if trace {
                    print_preview_trace(&outcome);
                }
                hint = Some(outcome);
            }
            Err(error) => fallback = Some(error.to_string()),
        }
    } else {
        fallback = Some(plan.trace.reason.clone());
    }
    if needs_exact && fallback.is_none() {
        fallback = Some("--archive and --save need the exact walk".to_string());
    }
    let reason = fallback.unwrap_or_else(|| "Spotlight is unavailable".to_string());

    let seed_hint = hint.as_ref().map(|outcome| &outcome.node);
    let walk_started = Instant::now();
    let run = run_and_measure_exact(args, root, depth, progress, options, seed_hint, trace)?;
    let walk_seconds = walk_started.elapsed().as_secs_f64();
    let exact_seconds = command_started.elapsed().as_secs_f64();
    if trace {
        print_bench(
            None,
            Some(exact_seconds),
            Some(walk_seconds),
            run.ninety_seconds,
        );
    }
    finish_exact(
        args,
        &run,
        root_text,
        home,
        depth,
        top,
        options,
        Some(&reason),
    )
}

fn root_is_empty(root: &Path) -> bool {
    std::fs::read_dir(root)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(true)
}

fn run_and_measure_exact(
    args: &ParsedArgs,
    root: &Path,
    depth: i64,
    progress: &Arc<LensProgress>,
    options: &LensOptions,
    seed_hint: Option<&LensNode>,
    trace: bool,
) -> Result<ExactRun, CliError> {
    let timeline = if trace {
        Some(ProgressTimeline::start(Arc::clone(progress)))
    } else {
        None
    };
    let mut run = acquire_exact(args, root, depth, progress, options, seed_hint)?;
    if let Some(timeline) = timeline {
        run.ninety_seconds = timeline.finish(run.result.root.bytes);
    }
    if trace {
        // Absent when the map came from the cache and nothing was walked.
        if let Some(walk) = progress.walk_report() {
            eprintln!(
                "trace: walk threads={} of {}-{} widened={} wide={:.2}s cpu={:.2}s computing={:.0}% directories-read={}",
                walk.threads,
                walk.lean,
                walk.wide,
                walk.widened,
                walk.wide_seconds,
                walk.cpu_seconds,
                walk.duty() * 100.0,
                walk.jobs
            );
        }
    }
    Ok(run)
}

fn acquire_exact(
    args: &ParsedArgs,
    root: &Path,
    depth: i64,
    progress: &Arc<LensProgress>,
    options: &LensOptions,
    seed_hint: Option<&LensNode>,
) -> Result<ExactRun, CliError> {
    let root_text = maclean_core::safety::standardized(&root.to_string_lossy());
    let events = maclean_core::lens_fsevents::FsEvents;
    let verify = args.has("--verify-cache");
    let use_cache = !args.has("--no-cache") || verify;
    let full_load = verify || args.has("--archive") || args.has("--save");
    // Flush first so events still held by the daemon are part of the marker
    // rather than being replayed as new after a full scan.
    let capture = |events: &maclean_core::lens_fsevents::FsEvents| {
        events.flush(Path::new(&root_text));
        events.journal(Path::new(&root_text))
    };

    let mut cache_report: Option<CacheReport> = None;
    let mut served_from_cache = false;
    let mut snapshot_ready = false;
    let mut result = if use_cache {
        let (report, cached) = maclean_core::lens_cache::load(
            &events,
            &maclean_core::lens_cache::LoadRequest {
                root: &root_text,
                options,
                depth,
                full: full_load,
            },
            progress,
            8,
        );
        cache_report = Some(report);
        match cached.filter(|result| !result.cancelled) {
            Some(cached) => {
                served_from_cache = true;
                snapshot_ready = true;
                cached
            }
            None => {
                let seed = seed_paths(&root_text, seed_hint);
                // Read the marker before the walk: changes made while it runs
                // get later ids and are replayed by the next run.
                let journal = capture(&events);
                let fresh = lens_tree::scan_seeded(root, options, progress, &seed);
                if let Some(journal) = journal {
                    if !fresh.cancelled {
                        lens_archive::write_snapshot(&fresh, Date::now(), 8, &journal, options);
                        snapshot_ready = true;
                    }
                }
                fresh
            }
        }
    } else {
        let seed = seed_paths(&root_text, seed_hint);
        lens_tree::scan_seeded(root, options, progress, &seed)
    };

    if verify {
        let seed = seed_paths(&root_text, seed_hint);
        let fresh = lens_tree::scan_seeded(root, options, progress, &seed);
        if served_from_cache {
            if let Err(reason) = maclean_core::lens_cache::same_result(&result, &fresh) {
                // Which member of a hard-link group carries the bytes depends
                // on walk order in every version of this scan. If a second
                // fresh scan disagrees with the first, that race is the cause,
                // not the cache.
                let again = lens_tree::scan_seeded(root, options, progress, &seed);
                if maclean_core::lens_cache::same_result(&fresh, &again).is_err() {
                    eprintln!("cache verification: totals match; per-node bytes vary with hard-link order in this tree");
                } else {
                    return Err(CliError::new(
                        format!("cache verification failed: {}", reason),
                        1,
                    ));
                }
            }
        } else if !snapshot_ready {
            if let Some(journal) = capture(&events) {
                if !fresh.cancelled {
                    lens_archive::write_snapshot(&fresh, Date::now(), 8, &journal, options);
                    snapshot_ready = true;
                }
            }
        }
        let state = match cache_report.as_ref() {
            Some(report) => match report.outcome {
                CacheOutcome::Hit => "hit, identical".to_string(),
                CacheOutcome::Refresh => format!(
                    "refreshed {} director{}, identical",
                    report.rescanned,
                    if report.rescanned == 1 { "y" } else { "ies" }
                ),
                CacheOutcome::Miss => format!(
                    "miss ({})",
                    report.reason.map(|reason| reason.text()).unwrap_or("unknown")
                ),
            },
            None => "miss (volume journal unavailable)".to_string(),
        };
        eprintln!("cache verification: {}", state);
        result = fresh;
    }
    // How the repeat-scan cache did is a diagnostic for logs and scripts; on
    // a terminal it would land in the middle of the progress line.
    let diagnostics =
        args.has("--verbose") || args.has("--trace") || args.has("--debug") || !io::stderr().is_terminal();
    if let Some(report) = cache_report.as_ref().filter(|_| diagnostics) {
        if !verify && report.outcome == CacheOutcome::Miss {
            eprintln!(
                "lens cache: full scan ({})",
                report.reason.map(|reason| reason.text()).unwrap_or("unknown")
            );
        } else if !verify && report.outcome == CacheOutcome::Refresh {
            eprintln!(
                "lens cache: refreshed {} director{}",
                report.rescanned,
                if report.rescanned == 1 { "y" } else { "ies" }
            );
            if std::env::var_os("MACLEAN_LENS_DEBUG").is_some() {
                for path in &report.rescanned_roots {
                    eprintln!("lens cache:   {}", path);
                }
            }
        }
    }

    Ok(ExactRun {
        result,
        snapshot_ready,
        ninety_seconds: None,
    })
}

/// Directory order for the walk: the previous snapshot's largest folders, or
/// the top level of a fast-mode preview if one is already available.
fn seed_paths(root_text: &str, hint: Option<&LensNode>) -> Vec<String> {
    if let Some(node) = hint {
        let mut children: Vec<&LensNode> = node
            .children
            .iter()
            .filter(|child| child.is_directory)
            .collect();
        children.sort_by_key(|child| std::cmp::Reverse(child.bytes));
        if !children.is_empty() {
            return children
                .into_iter()
                .map(|child| child.path.clone())
                .collect();
        }
    }
    let url = lens_archive::file_for(root_text);
    let Some(header) = lens_archive::header_at(&url) else {
        return Vec::new();
    };
    if header.root != root_text {
        return Vec::new();
    }
    let Some(cached) = lens_archive::read_depth(&url, 1) else {
        return Vec::new();
    };
    let mut children: Vec<&LensItem> = cached
        .root
        .children
        .iter()
        .filter(|child| child.is_directory && !child.is_aggregate)
        .collect();
    children.sort_by_key(|child| std::cmp::Reverse(child.bytes));
    children
        .into_iter()
        .map(|child| child.path.clone())
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn finish_exact(
    args: &ParsedArgs,
    run: &ExactRun,
    root_text: &str,
    home: &Path,
    depth: i64,
    top: usize,
    options: &LensOptions,
    fallback: Option<&str>,
) -> Result<i32, CliError> {
    stop_scan_spinner();
    if let Some(archive) = args.last_value("--archive") {
        if run.result.cancelled {
            return Err(CliError::new("cancelled", 130));
        }
        let target = PathBuf::from(archive);
        let temporary = target.with_extension("mlens.tmp");
        // A scan that left its map in the store hands over that same map. It
        // carries the journal point the next scan starts from, so whoever
        // edits the map and stores it again does not end that.
        let stored = lens_archive::file_for(root_text);
        let copied = run.snapshot_ready
            && lens_archive::header_at(&stored).is_some_and(|header| header.root == root_text)
            && std::fs::copy(&stored, &temporary).is_ok();
        if !copied {
            let Some(data) = lens_archive::encode_shaped(&run.result, Date::now(), options) else {
                return Err(CliError::new("could not encode the map", 1));
            };
            std::fs::write(&temporary, &data)
                .map_err(|error| CliError::new(format!("could not write map: {}", error), 1))?;
        }
        std::fs::rename(&temporary, &target)
            .map_err(|error| CliError::new(format!("could not write map: {}", error), 1))?;
        if let Some(owner) = args.last_value("--owner") {
            if let Ok(uid) = owner.parse::<u32>() {
                let _ = chown_path(&target, uid);
                if let Some(file) = args.last_value("--progress-file") {
                    let _ = chown_path(Path::new(file), uid);
                }
            }
        }
        println!(
            "{} files · {} · {} unreadable",
            run.result.root.files,
            human_bytes(run.result.root.bytes),
            run.result.root.unreadable
        );
        return Ok(0);
    }

    if args.has("--verbose") {
        eprintln!();
    }

    if args.has("--save") {
        let started = Instant::now();
        let saved = if run.snapshot_ready {
            Some(lens_archive::file_for(root_text))
        } else {
            let events = maclean_core::lens_fsevents::FsEvents;
            events.flush(Path::new(root_text));
            match events.journal(Path::new(root_text)) {
                Some(journal) => {
                    lens_archive::write_snapshot(&run.result, Date::now(), 8, &journal, options)
                }
                None => lens_archive::write(&run.result, Date::now(), 8),
            }
        };
        if let Some(url) = saved {
            let size = std::fs::metadata(&url).map(|value| value.len()).unwrap_or(0);
            let written = started.elapsed().as_secs_f64();
            let read_started = Instant::now();
            let loaded = lens_archive::read(&url);
            let read_seconds = read_started.elapsed().as_secs_f64();
            let items = lens_archive::header_at(&url)
                .map(|header| header.items)
                .unwrap_or(0);
            let same = loaded
                .as_ref()
                .map(|loaded_result| {
                    loaded_result.root.bytes == run.result.root.bytes
                        && loaded_result.root.files == run.result.root.files
                        && items > 0
                })
                .unwrap_or(false);
            eprintln!(
                "saved map: {} · {} items · write {:.2} s · read {:.2} s · round-trip {}",
                human_bytes(size as i64),
                items,
                written,
                read_seconds,
                if same { "identical" } else { "MISMATCH" }
            );
        }
    }

    if args.has("--json") && crate::mole_compat::entered_as_mole() {
        print_json(&mole_json(&run.result.root))?;
        return Ok(0);
    }
    let node = run.result.root.node(depth);
    if args.has("--json") {
        match fallback {
            Some(reason) => {
                let payload = FallbackPayload {
                    mode: "full",
                    approximate: false,
                    fallback_reason: reason,
                    node: &node,
                };
                print_json(&payload)?;
            }
            None => print_json(&node)?,
        }
        return Ok(0);
    }
    if args.has("--stream") {
        let text = match fallback {
            Some(reason) => {
                let payload = FallbackPayload {
                    mode: "full",
                    approximate: false,
                    fallback_reason: reason,
                    node: &node,
                };
                serde_json::to_string(&payload)
            }
            None => serde_json::to_string(&node),
        }
        .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
        println!("{}", text);
        return Ok(0);
    }

    if let Some(reason) = fallback {
        eprintln!(
            "{}",
            tui::hint(&format!("Fast mode: Spotlight is not usable ({}); showing the exact walk instead.", reason))
        );
    }
    let summary = exact_summary(&run.result);
    if interactive_view(args) {
        // r in the browser maps the folder again; the cache's journal means
        // only what changed is read.
        let label = abbreviated(root_text, home);
        let mut rescan = || {
            let progress = Arc::new(LensProgress::new());
            let spinner = tui::Spinner::start(&format!("Mapping {} again…", label));
            let fresh = run_and_measure_exact(args, Path::new(root_text), depth, &progress, options, None, false).ok();
            spinner.stop();
            fresh.filter(|run| !run.result.cancelled).map(|run| {
                let summary = exact_summary(&run.result);
                (run.result.root, summary)
            })
        };
        analyze_view::browse(&run.result.root, home, &summary, &mut rescan)
            .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
    } else {
        analyze_view::print_tree(&node, home, top, depth, &[summary]);
    }
    Ok(0)
}

/// "N files · N folders · 1.2s", and the folders that could not be read.
fn exact_summary(result: &LensResult) -> String {
    let unreadable = if result.root.unreadable > 0 {
        format!(" · {} folders could not be read", analyze_view::count(result.root.unreadable))
    } else {
        String::new()
    };
    format!(
        "{} files · {} folders · {}{}",
        analyze_view::count(result.root.files),
        analyze_view::count(result.root.folders),
        tui::elapsed(Duration::from_secs_f64(result.duration.max(0.0))),
        unreadable
    )
}

fn write_fast(
    outcome: &PreviewOutcome,
    args: &ParsedArgs,
    home: &Path,
    top: usize,
    depth: i64,
) -> Result<(), CliError> {
    if args.has("--json") {
        let payload = FastPayload {
            mode: "fast",
            approximate: true,
            threshold_bytes: outcome.threshold,
            covered_bytes: outcome.covered_bytes,
            covered_files: outcome.covered_files,
            node: &outcome.node,
        };
        print_json(&payload)?;
        return Ok(());
    }
    if args.has("--stream") {
        let payload = FastPayload {
            mode: "fast",
            approximate: true,
            threshold_bytes: outcome.threshold,
            covered_bytes: outcome.covered_bytes,
            covered_files: outcome.covered_files,
            node: &outcome.node,
        };
        let text = serde_json::to_string(&payload)
            .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
        println!("{}", text);
        return Ok(());
    }
    stop_scan_spinner();
    analyze_view::print_tree(
        &outcome.node,
        home,
        top,
        depth,
        &[
            format!(
                "Fast mode: approximate, from Spotlight · {} files at or above {}",
                analyze_view::count(outcome.covered_files),
                human_bytes(outcome.threshold)
            ),
            tui::tone(Tone::Dim, "Totals are a lower bound; --mode full gives the exact map."),
        ],
    );
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn legacy_preview(
    args: &ParsedArgs,
    root: &Path,
    home: &Path,
    depth: i64,
    top: usize,
    spotlight_mode: SpotlightMode,
    trace: bool,
    spotlight: &Spotlight,
    command_started: Instant,
) -> Result<i32, CliError> {
    let plan = lens_hybrid::plan(root, spotlight, spotlight_mode);
    print_plan_trace(&plan, trace);
    if !plan.usable && !plan.probe_uncertain {
        return Err(CliError::new(
            format!(
                "Spotlight is not usable: {} ({})",
                plan.trace.reason, plan.trace.chosen
            ),
            3,
        ));
    }
    match lens_hybrid::preview(root, depth, spotlight, PREVIEW_BUDGET) {
        Ok(outcome) => {
            write_preview(&outcome, args, home, top, depth, true)?;
            if trace {
                print_preview_trace(&outcome);
                print_bench(
                    Some(command_started.elapsed().as_secs_f64()),
                    None,
                    None,
                    None,
                );
            }
            Ok(0)
        }
        Err(error) => {
            // A timed-out probe is not proof that Spotlight is off. Never
            // leave the caller with an empty result: run the exact walk.
            if plan.trace.state == "enabled" {
                let reason = format!("Spotlight preview unavailable: {}", error);
                let options = LensOptions::default();
                let progress = Arc::new(LensProgress::new());
                let run =
                    run_and_measure_exact(args, root, depth, &progress, &options, None, trace)?;
                let root_text = maclean_core::safety::standardized(&root.to_string_lossy());
                finish_exact(
                    args,
                    &run,
                    &root_text,
                    home,
                    depth,
                    top,
                    &options,
                    Some(&reason),
                )
            } else {
                Err(CliError::new(format!("preview unavailable: {}", error), 3))
            }
        }
    }
}

fn preview_accuracy_command(
    args: &ParsedArgs,
    root: &Path,
    depth: i64,
    mode: SpotlightMode,
    trace: bool,
    spotlight: &Spotlight,
) -> Result<i32, CliError> {
    let plan = lens_hybrid::plan(root, spotlight, mode);
    print_plan_trace(&plan, trace);
    if !plan.usable {
        return Err(CliError::new(
            format!(
                "Spotlight is not usable: {} ({})",
                plan.trace.reason, plan.trace.chosen
            ),
            3,
        ));
    }
    let options = LensOptions::default();
    let progress = LensProgress::new();
    let run = lens_hybrid::run_hybrid(
        HybridRequest {
            root,
            options: &options,
            progress: &progress,
            spotlight,
            plan,
            depth,
            budget: PREVIEW_BUDGET,
        },
        &mut |_: &PreviewOutcome| {},
    );
    let Some(preview) = run.preview else {
        return Err(CliError::new(
            format!(
                "preview unavailable: {}",
                run.preview_error.unwrap_or_default()
            ),
            3,
        ));
    };
    if trace {
        print_preview_trace(&preview);
    }
    let rows = lens_hybrid::accuracy_rows(&preview.node, &run.result.root, root);
    let root_row = rows.first();
    if args.has("--json") {
        let payload = AccuracyPayload {
            root: root_row.map(|row| row.path.as_str()).unwrap_or(""),
            threshold: preview.threshold,
            method: &preview.method,
            provisional: true,
            preview_bytes: root_row.map(|row| row.preview_bytes).unwrap_or(0),
            exact_bytes: root_row.map(|row| row.exact_bytes).unwrap_or(0),
            covered_percent: root_row.and_then(|row| row.covered_percent),
            rows: &rows,
        };
        print_json(&payload)?;
        return Ok(0);
    }
    let covered = root_row
        .and_then(|row| row.covered_percent)
        .map(|value| format!("{:.1}%", value))
        .unwrap_or_else(|| "n/a".to_string());
    println!(
        "preview accuracy · {} · threshold {} · {} · preview {} of {} ({})",
        root_row.map(|row| row.path.as_str()).unwrap_or(""),
        human_bytes(preview.threshold),
        preview.method,
        human_bytes(root_row.map(|row| row.preview_bytes).unwrap_or(0)),
        human_bytes(root_row.map(|row| row.exact_bytes).unwrap_or(0)),
        covered
    );
    println!(
        "  {:<44} {:>12} {:>12} {:>9}",
        "folder", "preview", "exact", "covered"
    );
    for row in &rows {
        let percent = row
            .covered_percent
            .map(|value| format!("{:.1}%", value))
            .unwrap_or_else(|| "n/a".to_string());
        println!(
            "  {:<44} {:>12} {:>12} {:>9}",
            clip(&row.name, 44),
            human_bytes(row.preview_bytes),
            human_bytes(row.exact_bytes),
            percent
        );
    }
    Ok(0)
}

fn clip(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_string();
    }
    let mut out: String = text.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn write_preview(
    outcome: &PreviewOutcome,
    args: &ParsedArgs,
    home: &Path,
    top: usize,
    depth: i64,
    stdout: bool,
) -> Result<(), CliError> {
    let payload = PreviewPayload {
        kind: "preview",
        provisional: true,
        threshold: outcome.threshold,
        method: &outcome.method,
        covered_bytes: outcome.covered_bytes,
        covered_files: outcome.covered_files,
        raw_items: outcome.raw_items,
        total_seconds: outcome.total_seconds,
        query_seconds: outcome.query_seconds,
        measure_seconds: outcome.measure_seconds,
        skipped: &outcome.skipped,
        attempts: &outcome.attempts,
        node: &outcome.node,
    };
    let text = if args.has("--stream") {
        serde_json::to_string(&payload)
            .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?
    } else if args.has("--json") {
        json::to_pretty(&payload)
            .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?
    } else {
        preview_text(outcome, home, top, depth)
    };
    let target_is_stdout = stdout || args.has("--stream");
    let mut out: Box<dyn Write> = if target_is_stdout {
        Box::new(io::stdout())
    } else {
        Box::new(io::stderr())
    };
    let _ = out.write_all(text.as_bytes());
    if !text.ends_with('\n') {
        let _ = out.write_all(b"\n");
    }
    let _ = out.flush();
    Ok(())
}

fn preview_text(outcome: &PreviewOutcome, home: &Path, top: usize, depth: i64) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "preview (provisional) · covered {} in {} large files · threshold {} (logical) · {} · {:.2}s\n",
        human_bytes(outcome.covered_bytes),
        outcome.covered_files,
        human_bytes(outcome.threshold),
        outcome.method,
        outcome.total_seconds
    ));
    text.push_str(&format!(
        "{}  {}  ({} items, provisional)\n",
        human_bytes(outcome.node.bytes),
        abbreviated(&outcome.node.path, home),
        outcome.covered_files
    ));
    let mut buffer = Vec::new();
    let _ = render_node_to(&mut buffer, &outcome.node, top, depth, 1);
    text.push_str(&String::from_utf8_lossy(&buffer));
    text
}

fn render_node_to<W: Write>(
    writer: &mut W,
    node: &LensNode,
    top: usize,
    remaining: i64,
    indent: usize,
) -> io::Result<()> {
    if remaining <= 0 {
        return Ok(());
    }
    for child in node.children.iter().take(top) {
        let prefix = "  ".repeat(indent);
        let suffix = if child.is_directory { "/" } else { "" };
        writeln!(
            writer,
            "{}{}  {}{}",
            prefix,
            padded(&human_bytes(child.bytes), 10),
            child.name,
            suffix
        )?;
        if child.is_directory && !child.children.is_empty() {
            render_node_to(writer, child, top, remaining - 1, indent + 1)?;
        }
    }
    Ok(())
}

fn print_plan_trace(plan: &Plan, trace: bool) {
    if !trace {
        return;
    }
    eprintln!(
        "trace: spotlight mode={} mount={} state={} detection={:.3}s",
        plan.trace.mode,
        plan.trace.mount.as_deref().unwrap_or("?"),
        plan.trace.state,
        plan.trace.detection_seconds
    );
    if let Some(probe) = &plan.trace.probe {
        eprintln!(
            "trace: spotlight probe healthy={} timed_out={} in {:.3}s ({})",
            probe.healthy, probe.timed_out, probe.elapsed_seconds, probe.detail
        );
    }
    eprintln!(
        "trace: spotlight chosen={} reason={}",
        plan.trace.chosen, plan.trace.reason
    );
}

fn print_preview_trace(outcome: &PreviewOutcome) {
    for attempt in &outcome.attempts {
        eprintln!(
            "trace: spotlight query threshold={} method={} items={} in {:.3}s (measure {:.3}s){}",
            attempt.threshold,
            attempt.method,
            attempt.raw_items,
            attempt.query_seconds,
            attempt.measure_seconds,
            if attempt.fallback_used {
                " fallback"
            } else {
                ""
            }
        );
    }
    eprintln!(
        "trace: spotlight preview provisional covered={} files={} threshold={} total={:.3}s skipped(dirs={} symlinks={} devices={} hardlinks={} outside={} missing={})",
        human_bytes(outcome.covered_bytes),
        outcome.covered_files,
        human_bytes(outcome.threshold),
        outcome.total_seconds,
        outcome.skipped.directories,
        outcome.skipped.symlinks,
        outcome.skipped.other_devices,
        outcome.skipped.hard_links,
        outcome.skipped.outside_root,
        outcome.skipped.missing
    );
}

fn print_bench(
    preview: Option<f64>,
    exact: Option<f64>,
    walk: Option<f64>,
    ninety: Option<f64>,
) {
    eprintln!(
        "bench: preview={} exact={} walk={} ninety={}",
        format_seconds(preview),
        format_seconds(exact),
        format_seconds(walk),
        format_seconds(ninety)
    );
}

fn format_seconds(value: Option<f64>) -> String {
    value
        .map(|seconds| format!("{:.3}", seconds))
        .unwrap_or_else(|| "-".to_string())
}

/// `mo analyze <path> --json` in Mole's shape: the folder's own entries,
/// largest first, and the 20 largest files of 1 MiB or more anywhere below.
fn mole_json(root: &maclean_core::lens_tree::LensItem) -> serde_json::Value {
    fn status(item: &maclean_core::lens_tree::LensItem) -> &'static str {
        if item.unreadable > 0 { "partial" } else { "complete" }
    }
    fn large_files<'a>(item: &'a maclean_core::lens_tree::LensItem, found: &mut Vec<&'a maclean_core::lens_tree::LensItem>) {
        for child in &item.children {
            if child.is_aggregate {
                continue;
            }
            if child.is_directory && !child.is_package {
                large_files(child, found);
            } else if child.bytes >= 1 << 20 {
                found.push(child);
            }
        }
    }
    let mut entries: Vec<&maclean_core::lens_tree::LensItem> = root.children.iter().filter(|child| !child.is_aggregate).collect();
    entries.sort_by(|left, right| right.bytes.cmp(&left.bytes));
    let mut files = Vec::new();
    large_files(root, &mut files);
    files.sort_by(|left, right| right.bytes.cmp(&left.bytes));
    files.truncate(20);
    let mut payload = serde_json::json!({
        "scan_status": status(root),
        "path": root.path,
        "overview": false,
        "entries": entries.iter().map(|entry| serde_json::json!({
            "scan_status": status(entry),
            "name": entry.name,
            "path": entry.path,
            "size": entry.bytes,
            "is_dir": entry.is_directory,
        })).collect::<Vec<_>>(),
        "total_size": root.bytes,
    });
    if !files.is_empty() {
        payload["large_files"] = serde_json::json!(files.iter().map(|file| serde_json::json!({
            "name": file.name,
            "path": file.path,
            "size": file.bytes,
        })).collect::<Vec<_>>());
    }
    if root.files > 0 {
        payload["total_files"] = serde_json::json!(root.files);
    }
    payload
}

/// `mo analyze --json` with no path: Mole's machine-wide overview rows, each
/// measured exactly. The home row does not count its Library twice.
/// How an overview row is measured.
#[derive(Clone, Copy, PartialEq)]
enum OverviewSize {
    Folder,
    /// Home without ~/Library, which has its own row.
    HomeWithoutLibrary,
    /// Only what has not been modified for 90 days.
    OldDownloads,
    /// The space used on a mounted volume.
    Volume,
}

/// One row of Mole's overview: name, path, how to size it, and whether it is
/// one of the "hidden space" insights.
fn overview_rows(home: &Path) -> Vec<(String, PathBuf, OverviewSize, bool)> {
    let library = home.join("Library");
    let mut rows = vec![
        ("Home".to_string(), home.to_path_buf(), OverviewSize::HomeWithoutLibrary, false),
        ("User Library".to_string(), library.clone(), OverviewSize::Folder, false),
        ("Applications".to_string(), PathBuf::from("/Applications"), OverviewSize::Folder, false),
        ("System Library".to_string(), PathBuf::from("/Library"), OverviewSize::Folder, false),
    ];
    rows.extend(mounted_volumes().into_iter().map(|path| {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        (name, path, OverviewSize::Volume, false)
    }));
    // Places that fill up without anyone noticing.
    let mut insights: Vec<(&str, PathBuf, OverviewSize)> = vec![
        ("iOS Backups", library.join("Application Support/MobileSync/Backup"), OverviewSize::Folder),
        ("Old Downloads (90d+)", home.join("Downloads"), OverviewSize::OldDownloads),
        ("System Logs", library.join("Logs"), OverviewSize::Folder),
        ("Homebrew Cache", library.join("Caches/Homebrew"), OverviewSize::Folder),
        ("Xcode DerivedData", library.join("Developer/Xcode/DerivedData"), OverviewSize::Folder),
        ("Xcode Simulators", library.join("Developer/CoreSimulator/Devices"), OverviewSize::Folder),
        ("Xcode Archives", library.join("Developer/Xcode/Archives"), OverviewSize::Folder),
        ("Spotify Cache", library.join("Application Support/Spotify/PersistentCache"), OverviewSize::Folder),
        ("JetBrains Cache", library.join("Caches/JetBrains"), OverviewSize::Folder),
        ("Docker Data", library.join("Containers/com.docker.docker/Data"), OverviewSize::Folder),
        ("pip Cache", library.join("Caches/pip"), OverviewSize::Folder),
        ("uv Cache", home.join(".cache/uv"), OverviewSize::Folder),
        ("Gradle Cache", home.join(".gradle/caches"), OverviewSize::Folder),
        ("CocoaPods Cache", library.join("Caches/CocoaPods"), OverviewSize::Folder),
    ];
    let group_containers = std::fs::read_dir(library.join("Group Containers")).into_iter().flatten().flatten();
    if let Some(orbstack) = group_containers
        .filter(|entry| entry.file_name().to_string_lossy().ends_with("dev.orbstack"))
        .map(|entry| entry.path().join("data"))
        .find(|path| path.is_dir())
    {
        insights.push(("OrbStack Data", orbstack, OverviewSize::Folder));
    }
    rows.extend(
        insights
            .into_iter()
            .filter(|(_, path, _)| path.is_dir())
            .map(|(name, path, size)| (name.to_string(), path, size, true)),
    );
    rows
}

/// Local, writable disks mounted directly under /Volumes (not disk images
/// that are read-only, network shares or hidden system mounts).
fn mounted_volumes() -> Vec<PathBuf> {
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count <= 0 {
        return Vec::new();
    }
    let mut mounts: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; count as usize + 8];
    let size = (mounts.len() * std::mem::size_of::<libc::statfs>()) as libc::c_int;
    let count = unsafe { libc::getfsstat(mounts.as_mut_ptr(), size, libc::MNT_NOWAIT) };
    let text = |raw: &[libc::c_char]| unsafe { std::ffi::CStr::from_ptr(raw.as_ptr()) }.to_string_lossy().into_owned();
    let mut found: Vec<PathBuf> = Vec::new();
    for mount in mounts.iter().take(count.max(0) as usize) {
        let flags = mount.f_flags as i64;
        let path = PathBuf::from(text(&mount.f_mntonname));
        let local = flags & libc::MNT_LOCAL as i64 != 0;
        let hidden = flags & (libc::MNT_RDONLY as i64 | libc::MNT_DONTBROWSE as i64) != 0;
        if local && !hidden && text(&mount.f_mntfromname).starts_with("/dev/disk") && path.parent() == Some(Path::new("/Volumes")) && !found.contains(&path) {
            found.push(path);
        }
    }
    found
}

/// Bytes in the top-level items of `folder` not modified for `days` days.
fn old_items_size(folder: &Path, days: u64) -> i64 {
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
    std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .filter(|entry| entry.metadata().and_then(|metadata| metadata.modified()).map_or(false, |modified| modified < cutoff))
        .map(|entry| maclean_core::file_sizer::measure(&entry.path()).bytes.max(0))
        .sum()
}

fn overview_size(path: &Path, kind: OverviewSize) -> i64 {
    match kind {
        OverviewSize::Folder => maclean_core::file_sizer::measure(path).bytes,
        OverviewSize::HomeWithoutLibrary => std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name() != "Library")
            .map(|entry| maclean_core::file_sizer::measure(&entry.path()).bytes.max(0))
            .sum(),
        OverviewSize::OldDownloads => old_items_size(path, 90),
        OverviewSize::Volume => crate::status::disk(&path.to_string_lossy()).map_or(0, |disk| disk.used_bytes as i64),
    }
}

/// `mo analyze --json` with no path: Mole's overview of where space goes
/// (Home, the two Libraries, Applications, mounted volumes), then the
/// insight rows Mole adds for places that quietly grow. Rows are measured in
/// parallel; empty ones are left out, as Mole does.
fn mole_overview_json(home: &Path) -> serde_json::Value {
    let library = home.join("Library");
    let rows = overview_rows(home);
    let mut entries: Vec<(String, PathBuf, i64, bool, bool)> = std::thread::scope(|scope| {
        let handles: Vec<_> = rows
            .iter()
            .map(|(name, path, kind, insight)| {
                scope.spawn(move || {
                    let readable = std::fs::read_dir(path).is_ok();
                    (name.clone(), path.clone(), overview_size(path, *kind), readable, *insight)
                })
            })
            .collect();
        handles.into_iter().filter_map(|handle| handle.join().ok()).collect()
    });
    entries.retain(|(_, _, size, readable, _)| *size > 0 || !*readable);
    entries.sort_by(|left, right| right.2.cmp(&left.2));
    // A row inside another measured row is already counted there; Home's
    // figure leaves out ~/Library, so rows under it count with User Library.
    let total: i64 = entries
        .iter()
        .filter(|(_, path, _, _, _)| {
            !entries.iter().any(|(_, parent, size, _, _)| {
                *size > 0 && parent != path && path.starts_with(parent) && !(parent.as_path() == home && path.starts_with(&library))
            })
        })
        .map(|(_, _, size, _, _)| (*size).max(0))
        .sum();
    let partial = entries.iter().any(|(_, _, _, readable, _)| !readable);
    serde_json::json!({
        "scan_status": if partial { "partial" } else { "complete" },
        "path": "/",
        "overview": true,
        "entries": entries.iter().map(|(name, path, size, readable, insight)| {
            let mut entry = serde_json::json!({
                "scan_status": if *readable { "complete" } else { "unavailable" },
                "name": name,
                "path": path.to_string_lossy(),
                "size": size,
                "is_dir": true,
            });
            if *insight {
                entry["insight"] = serde_json::json!(true);
            }
            entry
        }).collect::<Vec<_>>(),
        "total_size": total,
    })
}

#[cfg(test)]
mod overview_tests {
    use super::*;

    /// Only the insights that exist are listed, flagged as insights, and Old
    /// Downloads counts only what is 90 days old.
    #[test]
    fn insight_rows_and_old_downloads() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        std::fs::create_dir_all(home.join("Downloads")).unwrap();
        std::fs::create_dir_all(home.join(".gradle/caches")).unwrap();
        std::fs::write(home.join("Downloads/new.zip"), vec![0u8; 50_000]).unwrap();
        let old = home.join("Downloads/old.zip");
        std::fs::write(&old, vec![0u8; 80_000]).unwrap();
        let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(200 * 86_400);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(long_ago).unwrap();

        let rows = overview_rows(home);
        let insight = |name: &str| rows.iter().find(|row| row.0 == name).map(|row| row.3);
        assert_eq!(insight("Home"), Some(false));
        assert_eq!(insight("Gradle Cache"), Some(true));
        assert_eq!(insight("Old Downloads (90d+)"), Some(true));
        assert_eq!(insight("iOS Backups"), None);

        let size = old_items_size(&home.join("Downloads"), 90);
        assert!(size >= 80_000 && size < 130_000, "{}", size);
    }
}
