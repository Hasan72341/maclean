use super::{
    abbreviated, chown_path, color, home_directory, human_bytes, padded, print_json, render_lens,
    CliError, ParsedArgs,
};
use maclean_core::date::Date;
use maclean_core::json;
use maclean_core::lens::LensNode;
use maclean_core::lens_archive;
use maclean_core::lens_hybrid::{
    self, AccuracyRow, HybridRequest, Plan, PreviewOutcome, PreviewSkips, QueryAttempt,
    SpotlightMode, PREVIEW_BUDGET,
};
use maclean_core::lens_tree::{LensOptions, LensProgress};
use maclean_core::rules;
use maclean_core::spotlight::Spotlight;
use serde::Serialize;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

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

pub fn lens_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let command_started = Instant::now();
    let home = home_directory();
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

    let mode_value = args.last_value("--spotlight").unwrap_or("auto");
    let mode = SpotlightMode::parse(mode_value).ok_or_else(|| {
        CliError::new(
            format!(
                "invalid --spotlight value '{}' (expected auto, on or off)",
                mode_value
            ),
            2,
        )
    })?;
    let trace = args.has("--trace") || args.has("--debug");
    let spotlight = Spotlight::system();

    if args.has("--preview-accuracy") {
        return preview_accuracy_command(args, &root, depth, mode, trace, &spotlight);
    }

    if args.has("--preview") {
        let plan = lens_hybrid::plan(&root, &spotlight, mode);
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
        let outcome = lens_hybrid::preview(&root, depth, &spotlight, PREVIEW_BUDGET)
            .map_err(|error| CliError::new(format!("preview unavailable: {}", error), 3))?;
        let stdout = true;
        write_preview(&outcome, args, &home, top, depth, stdout)?;
        if trace {
            print_preview_trace(&outcome);
            print_bench(Some(command_started.elapsed().as_secs_f64()), None);
        }
        return Ok(0);
    }

    let plan = lens_hybrid::plan(&root, &spotlight, mode);
    print_plan_trace(&plan, trace);

    let progress = Arc::new(LensProgress::new());
    let stop = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::new();

    if args.has("--verbose") {
        let progress = Arc::clone(&progress);
        let stop = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if stop.load(Ordering::Relaxed) {
                    break;
                }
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
        let stop = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                if Path::new(&format!("{}.cancel", file)).exists() {
                    progress.cancel();
                }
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
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        }));
    }

    let options = LensOptions::default();
    let mut preview_seconds = None;
    let mut preview_emitted = false;
    let mut sink = |preview: &PreviewOutcome| {
        preview_seconds = Some(command_started.elapsed().as_secs_f64());
        preview_emitted = true;
        let _ = write_preview(preview, args, &home, top, depth, false);
    };
    let run = lens_hybrid::run_hybrid(
        HybridRequest {
            root: &root,
            options: &options,
            progress: &progress,
            spotlight: &spotlight,
            plan,
            depth,
            budget: PREVIEW_BUDGET,
        },
        &mut sink,
    );
    let exact_seconds = command_started.elapsed().as_secs_f64();
    stop.store(true, Ordering::Relaxed);
    for handle in handles {
        let _ = handle.join();
    }

    if trace {
        if let Some(preview) = &run.preview {
            print_preview_trace(preview);
        }
        if let Some(error) = &run.preview_error {
            eprintln!("trace: spotlight preview unavailable: {}", error);
        }
        print_bench(
            if preview_emitted { preview_seconds } else { None },
            Some(exact_seconds),
        );
    }

    if args.has("--verbose") {
        eprintln!();
    }

    if let Some(archive) = args.last_value("--archive") {
        if run.result.cancelled {
            return Err(CliError::new("cancelled", 130));
        }
        let (data, _) = lens_archive::encode(&run.result, Date::now());
        let Some(data) = data else {
            return Err(CliError::new("could not encode the map", 1));
        };
        let target = PathBuf::from(archive);
        let temporary = target.with_extension("mlens.tmp");
        std::fs::write(&temporary, &data)
            .map_err(|error| CliError::new(format!("could not write map: {}", error), 1))?;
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

    if args.has("--save") {
        let started = Instant::now();
        if let Some(url) = lens_archive::write(&run.result, Date::now(), 8) {
            let size = std::fs::metadata(&url).map(|value| value.len()).unwrap_or(0);
            let written = started.elapsed().as_secs_f64();
            let read_started = Instant::now();
            let loaded = lens_archive::read(&url);
            let read_seconds = read_started.elapsed().as_secs_f64();
            let same = loaded
                .as_ref()
                .map(|(header, loaded_result)| {
                    loaded_result.root.bytes == run.result.root.bytes
                        && loaded_result.root.files == run.result.root.files
                        && header.items > 0
                })
                .unwrap_or(false);
            let items = loaded.as_ref().map(|(header, _)| header.items).unwrap_or(0);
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

    print_final(args, &run.result, &home, depth, top)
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
    if target_is_stdout {
        let mut out = io::stdout();
        let _ = out.write_all(text.as_bytes());
        if !text.ends_with('\n') {
            let _ = out.write_all(b"\n");
        }
        let _ = out.flush();
    } else {
        let mut out = io::stderr();
        let _ = out.write_all(text.as_bytes());
        if !text.ends_with('\n') {
            let _ = out.write_all(b"\n");
        }
        let _ = out.flush();
    }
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

fn print_final(
    args: &ParsedArgs,
    result: &maclean_core::lens_tree::LensResult,
    home: &Path,
    depth: i64,
    top: usize,
) -> Result<i32, CliError> {
    let node = result.root.node(depth);
    if args.has("--stream") {
        let text = serde_json::to_string(&node)
            .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
        let mut out = io::stdout();
        let _ = out.write_all(text.as_bytes());
        let _ = out.write_all(b"\n");
        let _ = out.flush();
        return Ok(0);
    }
    if args.has("--json") {
        print_json(&node)?;
        return Ok(0);
    }
    let unreadable = if result.root.unreadable > 0 {
        format!(" · {} unreadable folders", result.root.unreadable)
    } else {
        String::new()
    };
    let summary = format!(
        "{} files · {} folders · {:.1}s{}",
        node.files, result.root.folders, result.duration, unreadable
    );
    println!(
        "{}  {}  {}",
        color("1;36", &human_bytes(node.bytes)),
        abbreviated(&node.path, home),
        color("2", &format!("({})", summary))
    );
    render_lens(&node, top, depth, 1);
    Ok(0)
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
            "trace: spotlight probe healthy={} in {:.3}s ({})",
            probe.healthy, probe.elapsed_seconds, probe.detail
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

fn print_bench(preview: Option<f64>, exact: Option<f64>) {
    eprintln!(
        "bench: preview={} exact={}",
        format_seconds(preview),
        format_seconds(exact)
    );
}

fn format_seconds(value: Option<f64>) -> String {
    value
        .map(|seconds| format!("{:.3}", seconds))
        .unwrap_or_else(|| "-".to_string())
}
