mod auth;
mod brew_cmd;
mod dev_cmd;
mod swap_cmd;
mod pkg_cmd;
mod shell_cmd;
mod app_updates_cmd;
mod completion;
mod config;
mod engine_cmd;
mod history;
mod interactive;
mod analyze_view;
mod lens_hybrid_cmd;
mod mcp;
mod mole_compat;
mod mole_mode;
mod self_cmd;
mod whitelist_menu;
mod status;
mod tui;
use tui::Tone;

use maclean_core::artifact::{Artifact, ArtifactCleanResult, ArtifactCleaner, ArtifactBuilder};
use maclean_core::bundled_rules;
use maclean_core::cleaner::{CleanOptions, CleanResult, Cleaner};
use maclean_core::corpus_fetcher;
use maclean_core::panther_corpus::PantherCorpus;
use maclean_core::protection_scanner::{ProtectionFinding, ProtectionScanner, Severity};
use maclean_core::date::Date;
use maclean_core::deep_cleaner::{self, DeepCleanResult};
use maclean_core::deep_scan::{self, DeepScanOptions};
use maclean_core::document_versions;
use maclean_core::duplicates::{self, DuplicateGroup, SimilarImageGroup};
use maclean_core::json;
use maclean_core::leftovers;
use maclean_core::mail_scanner;
use maclean_core::mail_trash;
use maclean_core::models::{JunkCategory, JunkItem, Risk, ScanReport};
use maclean_core::performance;
use maclean_core::permissions;
use maclean_core::photos;
use maclean_core::privacy;
use maclean_core::project_artifacts;
use maclean_core::protected_stores;
use maclean_core::quarantine;
use maclean_core::removal::{self, TrashMove};
use maclean_core::rule_book::RuleBook;
use maclean_core::rules::{self, RuleOrigin};
use maclean_core::scanner::{JunkScanner, ScanEvent, ScanOptions};
use maclean_core::system_registry::SystemRegistry;
use maclean_core::universal_thinner;
use maclean_core::{app_catalog, cloud, disk_images, folder_junk, uninstaller, updates};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug)]
struct CliError {
    message: String,
    code: i32,
}

impl CliError {
    fn new(message: impl Into<String>, code: i32) -> CliError {
        CliError {
            message: message.into(),
            code,
        }
    }
}

#[derive(Clone, Default)]
struct ParsedArgs {
    command: Option<String>,
    flags: HashSet<String>,
    values: HashMap<String, Vec<String>>,
    positionals: Vec<String>,
}

const VALUE_FLAGS: [&str; 68] = [
    "--add-path",
    "--remove-path",
    "--dir",
    "--shell",
    "--cache-dir",
    "--category",
    "--mode",
    "--categories",
    "--min-size",
    "--remove",
    "--path",
    "--depth",
    "--top",
    "--spotlight",
    "--older-than",
    "--max-distance",
    "--profile",
    "--yara-rules",
    "--clamav-db",
    "--files",
    "--forget",
    "--corpus",
    "--reason",
    "--unused-days",
    "--service",
    "--bundle",
    "--library",
    "--reset",
    "--include",
    "--thin",
    "--archive",
    "--progress-file",
    "--owner",
    "--recent-days",
    "--folded-of",
    "--min-bytes",
    "--large-bytes",
    "--rule-override",
    "--rule-enable",
    "--rule-disable",
    "--rule-delete",
    "--rule-roots",
    "--corpus-status",
    "--restore-id",
    "--delete-ids",
    "--ext",
    "--keep-bytes",
    "--keep",
    "--moves-file",
    "--limit",
    "--app",
    "--interval",
    "--count",
    "--search",
    "--info",
    "--install",
    "--uninstall",
    "--upgrade",
    "--service-start",
    "--service-stop",
    "--tap-add",
    "--tap-remove",
    "--tool",
    "--scope",
    "--external",
    "--proc-cpu-window",
    "--proc-cpu-threshold",
    "--quit",
];

impl ParsedArgs {
    fn parse(raw: &[String]) -> Result<ParsedArgs, CliError> {
        let mut parsed = ParsedArgs::default();
        let mut index = 0;
        while index < raw.len() {
            let arg = &raw[index];
            if arg == "-h" || arg == "--help" {
                parsed.flags.insert("--help".to_string());
            } else if let Some(stripped) = arg.strip_prefix("--") {
                if let Some((name, value)) = stripped.split_once('=') {
                    parsed
                        .values
                        .entry(format!("--{}", name))
                        .or_default()
                        .push(value.to_string());
                } else if VALUE_FLAGS.contains(&arg.as_str()) {
                    if index + 1 >= raw.len() {
                        return Err(CliError::new(format!("missing value for {}", arg), 2));
                    }
                    parsed
                        .values
                        .entry(arg.clone())
                        .or_default()
                        .push(raw[index + 1].clone());
                    index += 1;
                } else {
                    parsed.flags.insert(arg.clone());
                }
            } else if parsed.command.is_none() {
                parsed.command = Some(arg.clone());
            } else {
                parsed.positionals.push(arg.clone());
            }
            index += 1;
        }
        Ok(parsed)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.contains(flag)
    }

    fn last_value(&self, flag: &str) -> Option<&str> {
        self.values
            .get(flag)
            .and_then(|values| values.last())
            .map(|value| value.as_str())
    }
}

fn stdout_is_tty() -> bool {
    unsafe { libc::isatty(libc::STDOUT_FILENO) == 1 }
}

/// Colours output in MacLean's palette. The ANSI-style codes the printers
/// pass are names for tones: `1;36` heading, `32` done, `33` review,
/// `31` failed, `2` dim, `1` bold.
fn color(code: &str, text: &str) -> String {
    let tone = match code {
        "1;36" | "36" | "1;35" | "35" => Tone::AccentBold,
        "32" | "1;32" => Tone::Success,
        "33" | "1;33" => Tone::Warning,
        "31" | "1;31" => Tone::Danger,
        "34" | "1;34" => Tone::Info,
        "2" => Tone::Dim,
        _ => Tone::Bold,
    };
    tui::tone(tone, text)
}

/// A spinner for a slow human-readable command on a terminal. Nothing for
/// `--json`, pipes, or the verbose modes that print their own progress.
fn progress(args: &ParsedArgs, label: &str) -> Option<tui::Spinner> {
    let verbose = ["--verbose", "--trace", "--debug"].iter().any(|flag| args.has(flag));
    (!args.has("--json") && !verbose && tui::stdout_is_tty()).then(|| tui::Spinner::start(label))
}

/// One listed item: `● 1.2 GB  ~/path  why`, the dot showing whether it is
/// picked by default.
fn item_line(picked: bool, bytes: i64, path: &str, note: &str) -> String {
    let marker = if picked { color("32", "●") } else { color("33", "○") };
    let note = if note.is_empty() {
        String::new()
    } else if picked {
        format!("  {}", color("2", note))
    } else {
        format!("  {}", color("33", note))
    };
    // On a terminal the path is cut in the middle to keep the row on one
    // line, the name at its end still readable; pipes get it whole.
    let (path, note) = if stdout_is_tty() {
        let room = tui::width().saturating_sub(5 + 2 + 9 + 2);
        let with_note = room.saturating_sub(tui::visible_width(&note));
        if with_note >= 28 {
            (tui::truncate_middle(path, with_note), note)
        } else {
            (tui::truncate_middle(path, room.max(16)), String::new())
        }
    } else {
        (path.to_string(), note)
    };
    format!("{} {}  {}{}", marker, color("2", &padded(&human_bytes(bytes), 9)), path, note)
}

fn failure_lines(failures: &[(String, String)], tone: &str, home: &Path) -> Vec<String> {
    let mut lines: Vec<String> = failures
        .iter()
        .take(10)
        .map(|(path, reason)| format!("{} {}", color(tone, &abbreviated(path, home)), color("2", &format!("— {}", reason))))
        .collect();
    if failures.len() > 10 {
        lines.push(color("2", &format!("… {} more · --json lists them all", failures.len() - 10)));
    }
    lines
}

/// Disk and file sizes in 1000s, as Finder shows them.
fn human_bytes(bytes: i64) -> String {
    scaled_bytes(bytes, 1000.0)
}

/// Memory in 1024s, as About This Mac and Activity Monitor show it: 24 GB of
/// RAM reads "24 GB", not "25.77 GB".
fn human_memory(bytes: i64) -> String {
    scaled_bytes(bytes, 1024.0)
}

fn scaled_bytes(bytes: i64, step: f64) -> String {
    if bytes == 0 {
        return "0 bytes".to_string();
    }
    let negative = bytes < 0;
    let mut value = (bytes as f64).abs();
    let units = ["bytes", "KB", "MB", "GB", "TB", "PB", "EB"];
    let decimals = [0usize, 0, 1, 2, 2, 2, 2];
    let mut unit = 0;
    while value >= step && unit + 1 < units.len() {
        value /= step;
        unit += 1;
    }
    if unit == 0 {
        let whole = value.round() as i64;
        let text = if whole == 1 {
            "1 byte".to_string()
        } else {
            format!("{} bytes", whole)
        };
        return if negative { format!("-{}", text) } else { text };
    }

    loop {
        let factor = 10f64.powi(decimals[unit] as i32);
        let rounded = (value * factor).round() / factor;
        if rounded >= step && unit + 1 < units.len() {
            value /= step;
            unit += 1;
            continue;
        }
        let mut text = format!("{:.*}", decimals[unit], rounded);
        if text.contains('.') {
            while text.ends_with('0') {
                text.pop();
            }
            if text.ends_with('.') {
                text.pop();
            }
        }
        let result = format!("{} {}", text, units[unit]);
        return if negative {
            format!("-{}", result)
        } else {
            result
        };
    }
}

fn abbreviated(path: &str, home: &Path) -> String {
    let home_path = maclean_core::safety::standardized(&home.to_string_lossy());
    if path == home_path {
        return "~".to_string();
    }
    if let Some(rest) = path.strip_prefix(&format!("{}/", home_path)) {
        return format!("~/{}", rest);
    }
    path.to_string()
}

fn padded(text: &str, to: usize) -> String {
    let count = text.chars().count();
    if count >= to {
        return text.to_string();
    }
    format!("{}{}", " ".repeat(to - count), text)
}

fn parse_categories(args: &ParsedArgs) -> Result<Option<HashSet<JunkCategory>>, CliError> {
    let raw = args
        .values
        .get("--category")
        .or_else(|| args.values.get("--categories"));
    let Some(raw) = raw else { return Ok(None) };

    let mut categories = HashSet::new();
    for chunk in raw.join(",").split(',') {
        let name = chunk.trim().to_lowercase();
        let Some(category) = JunkCategory::parse(&name) else {
            let valid = JunkCategory::ALL
                .iter()
                .map(|category| category.raw_value())
                .collect::<Vec<&str>>()
                .join(", ");
            return Err(CliError::new(
                format!("unknown category '{}'. Valid categories: {}", name, valid),
                2,
            ));
        };
        categories.insert(category);
    }
    Ok(Some(categories))
}

fn parse_min_bytes(args: &ParsedArgs) -> Result<i64, CliError> {
    let Some(raw) = args.last_value("--min-size") else {
        return Ok(0);
    };
    match raw.parse::<i64>() {
        Ok(megabytes) if megabytes >= 0 => Ok(megabytes * 1024 * 1024),
        _ => Err(CliError::new(
            "--min-size expects a non-negative integer number of MB",
            2,
        )),
    }
}

fn print_json<T: Serialize>(value: &T) -> Result<(), CliError> {
    let text = json::to_pretty(value)
        .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(text.as_bytes());
    let _ = stdout.write_all(b"\n");
    Ok(())
}

fn print_json_line<T: Serialize>(value: &T) -> Result<(), CliError> {
    let text = serde_json::to_string(value)
        .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|_| stdout.write_all(b"\n"))
        .and_then(|_| stdout.flush())
        .map_err(|error| CliError::new(format!("could not write JSON: {}", error), 1))?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ScanPayload {
    total_bytes: i64,
    total_files: i64,
    items: Vec<JunkItem>,
}

#[derive(Serialize)]
struct FailurePayload {
    path: String,
    reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CleanPayload {
    apply: bool,
    reclaimed_bytes: i64,
    trashed_bytes: i64,
    planned: Vec<String>,
    moved_to_trash: Vec<String>,
    deleted: Vec<String>,
    skipped: Vec<FailurePayload>,
    failed: Vec<FailurePayload>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum RemoveItemsRequest {
    Junk {
        items: Vec<JunkItem>,
        #[serde(default = "maclean_core::removal::preferred_permanent")]
        permanent: bool,
    },
    Artifact {
        items: Vec<Artifact>,
        #[serde(default = "maclean_core::removal::preferred_permanent")]
        permanent: bool,
    },
    /// Files the user picked from a list (duplicates, large files, disk
    /// images). `bytes` gives sizes already known.
    Files {
        paths: Vec<String>,
        #[serde(default)]
        bytes: HashMap<String, i64>,
        #[serde(default = "maclean_core::removal::preferred_permanent")]
        permanent: bool,
    },
    /// Duplicate groups from the scan, rechecked before removing a copy.
    Duplicates {
        paths: Vec<String>,
        groups: Vec<DuplicateGroup>,
        #[serde(default = "maclean_core::removal::preferred_permanent")]
        permanent: bool,
    },
    /// Everything in the user's Trash, deleted.
    Trash,
    /// Launch agents and daemons the user picked, each removed from the
    /// folder it sits in.
    Startup {
        paths: Vec<String>,
        #[serde(default = "maclean_core::removal::preferred_permanent")]
        permanent: bool,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemoveItemsPayload {
    apply: bool,
    removed: i64,
    bytes: i64,
    failures: Vec<FailurePayload>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    trash_moves: Vec<TrashMove>,
    /// What was removed, for the operations log: path, size, and whether it
    /// was deleted rather than moved to the Trash.
    #[serde(skip)]
    log: Vec<(String, i64, bool)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
}

impl RemoveItemsPayload {
    /// Logs the removals, as every command that removes something does, so
    /// what the app or an MCP client removed is in the history too.
    fn record(&self, command: &str) {
        if !self.apply {
            return;
        }
        let trashed: Vec<(&str, i64)> = self.log.iter().filter(|item| !item.2).map(|item| (item.0.as_str(), item.1)).collect();
        let deleted: Vec<(&str, i64)> = self.log.iter().filter(|item| item.2).map(|item| (item.0.as_str(), item.1)).collect();
        let failed: Vec<(&str, &str)> = self.failures.iter().map(|failure| (failure.path.as_str(), failure.reason.as_str())).collect();
        log_run(command, &trashed, &deleted, &[], &failed);
    }
}

#[derive(Deserialize)]
struct RestoreItemsRequest {
    moves: Vec<TrashMove>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RestoreItemsPayload {
    restored: Vec<String>,
    failures: Vec<FailurePayload>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AppsPayload {
    total_bytes: i64,
    apps: Vec<app_catalog::InstalledApp>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RulePayload {
    id: String,
    title: String,
    category: JunkCategory,
    risk: Risk,
    autoselect: bool,
    requires_root: bool,
    scan_only: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LeftoverPayload {
    #[serde(rename = "appID")]
    app_id: String,
    name: String,
    confidence: String,
    bytes: i64,
    reasons: Vec<String>,
    items: Vec<Artifact>,
}

/// The app needs the vendor/trash markers to show the same badges as the
/// in-process scanner. Kept behind `--detail` so `leftovers --json` stays
/// byte-identical to the Swift CLI.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DetailedLeftoverPayload {
    #[serde(rename = "appID")]
    app_id: String,
    name: String,
    confidence: String,
    bytes: i64,
    reasons: Vec<String>,
    items: Vec<Artifact>,
    vendor_installed: bool,
    trashed_app: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArtifactCommandPayload {
    title: String,
    apply: bool,
    total_bytes: i64,
    artifacts: Vec<Artifact>,
    planned: Vec<String>,
    moved_to_trash: Vec<String>,
    deleted: Vec<String>,
    skipped: Vec<FailurePayload>,
    failed: Vec<FailurePayload>,
    reclaimed_bytes: i64,
    trashed_bytes: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    notes: Vec<String>,
}

#[derive(Serialize)]
struct UninstallPayload {
    app: uninstaller::AppInfo,
    result: ArtifactCommandPayload,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CloudPayload {
    locations: Vec<cloud::CloudLocation>,
    large_files: Vec<cloud::CloudFile>,
}

#[derive(Serialize)]
struct UpdatesPayload {
    updates: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PerformancePayload {
    startup_items: Vec<performance::StartupItem>,
    local_snapshots: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    memory: Option<performance::MemoryStats>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DuplicatesPayload {
    similar_images: bool,
    duplicate_groups: Vec<DuplicateGroup>,
    similar_image_groups: Vec<SimilarImageGroup>,
    wasted_bytes: i64,
}

struct ArtifactRun {
    apply: bool,
    include_caution: bool,
    permanent: bool,
    result: ArtifactCleanResult,
}

fn run_artifacts(
    artifacts: &[Artifact],
    args: &ParsedArgs,
    home: &Path,
) -> Result<ArtifactRun, CliError> {
    let apply = args.has("--apply");
    let confirmed = args.has("--yes");
    let permanent = removal_permanent(args);
    let include_caution = args.has("--include-caution");

    if apply && !confirmed {
        return Err(CliError::new(
            "--apply requires --yes. Run without --apply for a dry run.",
            2,
        ));
    }

    let result = ArtifactCleaner::new(home.to_path_buf()).clean(
        artifacts,
        apply,
        permanent,
        include_caution,
    );
    if apply {
        log_run(
            args.command.as_deref().unwrap_or("clean"),
            &result.moved_to_trash.iter().map(|item| (item.path.as_str(), item.bytes)).collect::<Vec<_>>(),
            &result.deleted.iter().map(|item| (item.path.as_str(), item.bytes)).collect::<Vec<_>>(),
            &result.skipped.iter().map(|failure| (failure.path.as_str(), failure.reason.as_str())).collect::<Vec<_>>(),
            &result.failed.iter().map(|failure| (failure.path.as_str(), failure.reason.as_str())).collect::<Vec<_>>(),
        );
    }
    Ok(ArtifactRun {
        apply,
        include_caution,
        permanent,
        result,
    })
}

fn artifact_payload(
    title: &str,
    artifacts: &[Artifact],
    run: &ArtifactRun,
) -> ArtifactCommandPayload {
    ArtifactCommandPayload {
        title: title.to_string(),
        apply: run.apply,
        total_bytes: artifacts.iter().map(|artifact| artifact.bytes).sum(),
        artifacts: artifacts.to_vec(),
        planned: run.result.planned.iter().map(|a| a.path.clone()).collect(),
        moved_to_trash: run
            .result
            .moved_to_trash
            .iter()
            .map(|a| a.path.clone())
            .collect(),
        deleted: run.result.deleted.iter().map(|a| a.path.clone()).collect(),
        skipped: run
            .result
            .skipped
            .iter()
            .map(|failure| FailurePayload {
                path: failure.path.clone(),
                reason: failure.reason.clone(),
            })
            .collect(),
        failed: run
            .result
            .failed
            .iter()
            .map(|failure| FailurePayload {
                path: failure.path.clone(),
                reason: failure.reason.clone(),
            })
            .collect(),
        reclaimed_bytes: run.result.reclaimed_bytes(),
        trashed_bytes: run.result.trashed_bytes(),
        notes: run.result.notes.clone(),
    }
}

type VerboseObserver = Box<dyn FnMut(&ScanEvent)>;

fn verbose_observer(args: &ParsedArgs) -> Option<VerboseObserver> {
    let trace = args.has("--trace");
    if !(trace || args.has("--verbose") || args.has("-v")) {
        return None;
    }
    let started = Instant::now();
    Some(Box::new(move |event: &ScanEvent| {
        let elapsed = started.elapsed().as_secs_f64();
        let line: Option<String> = match event {
            ScanEvent::RuleStarted {
                rule_id,
                title,
                category,
                roots,
            } => Some(format!(
                "RULE  {} [{}] · {} · {} root(s)",
                title,
                rule_id,
                category.raw_value(),
                roots
            )),
            ScanEvent::RuleSkipped {
                rule_id, reason, ..
            } => Some(format!("SKIP  rule {}: {}", rule_id, reason)),
            ScanEvent::RootMissing { path, .. } => Some(format!("MISS  {}", path)),
            ScanEvent::RootEntered { path, entries, .. } => {
                Some(format!("DIR   {} ({} entries)", path, entries))
            }
            ScanEvent::Measuring { path, .. } => {
                if trace {
                    Some(format!("SIZE  {}", path))
                } else {
                    None
                }
            }
            ScanEvent::EntrySkipped { path, reason, .. } => {
                Some(format!("SKIP  {}: {}", path, reason.text()))
            }
            ScanEvent::ItemFound(item) => Some(format!(
                "FOUND {} {} ({} files)",
                item.path,
                junk_size(item),
                item.files
            )),
            ScanEvent::RuleFinished {
                rule_id,
                items,
                bytes,
                examined,
                seconds,
                ..
            } => Some(format!(
                "DONE  {} in {:.2}s · {} items · {} · {} examined",
                rule_id,
                seconds,
                items,
                human_bytes(*bytes),
                examined
            )),
            ScanEvent::Cancelled => Some("STOP  cancelled".to_string()),
        };
        if let Some(line) = line {
            eprintln!("{:7.2}s  {}", elapsed, line);
        }
    }))
}

fn scan_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--events") {
        return engine_cmd::scan_events(args);
    }
    let categories = parse_categories(args)?;
    let min_bytes = parse_min_bytes(args)?;
    let home = home_directory();
    let scanner = JunkScanner::new(home.clone(), true, 500 * 1024 * 1024);
    let mut observer = verbose_observer(args);
    let spinner = progress(args, "Scanning caches, logs and leftovers…");
    let report = {
        let observer_ref = observer
            .as_mut()
            .map(|callback| &mut **callback as &mut dyn FnMut(&ScanEvent));
        scanner.scan_with(ScanOptions {
            categories: categories.as_ref(),
            min_bytes,
            rules: None,
            observer: observer_ref,
            is_cancelled: None,
        })
    };
    drop(spinner);

    if args.has("--json") {
        print_json(&ScanPayload {
            total_bytes: report.total_bytes(),
            total_files: report.total_files(),
            items: report.items.clone(),
        })?;
    } else {
        print_scan_report(&report, &home);
        say_time_limits(&report);
    }
    Ok(0)
}

/// Mole's note for a group whose scan ran out of time: what it held back is
/// left for the next clean rather than listed under another group.
fn say_time_limits(report: &ScanReport) {
    for title in &report.timed_out {
        tui::say(Tone::Warning, &format!("{} · {}", title, color("2", "time limit reached, skipped remaining items")), &[]);
    }
}

fn clean_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--system") {
        return system_clean_command();
    }
    if args.values.contains_key("--path") {
        return folder_junk_command(args);
    }
    if let Some(volume) = args.last_value("--external") {
        return external_clean_command(args, volume);
    }
    let apply = args.has("--apply");
    let confirmed = args.has("--yes");
    let permanent = removal_permanent(args);
    let include_caution = args.has("--include-caution");
    let json = args.has("--json");
    let categories = parse_categories(args)?;
    let min_bytes = parse_min_bytes(args)?;

    if apply && !confirmed {
        return Err(CliError::new(
            "--apply requires --yes. Run without --apply for a dry run.",
            2,
        ));
    }

    let home = home_directory();
    let Some(whitelist) = whitelist_for(args, config::Mode::Clean, &home)? else {
        return Ok(0);
    };
    let scanner = JunkScanner::new(home.clone(), true, 500 * 1024 * 1024);
    let mut observer = verbose_observer(args);
    let spinner = progress(
        args,
        if !apply {
            "Scanning caches, logs and leftovers…"
        } else if permanent {
            "Scanning, then deleting items…"
        } else {
            "Scanning, then moving items to the Trash…"
        },
    );
    let report = {
        let observer_ref = observer
            .as_mut()
            .map(|callback| &mut **callback as &mut dyn FnMut(&ScanEvent));
        let mut report = scanner.scan_with(ScanOptions {
            categories: categories.as_ref(),
            min_bytes,
            rules: None,
            observer: observer_ref,
            is_cancelled: None,
        });
        report.items = config::filter_items(report.items, &whitelist);
        // `mo clean` cleans the home folder, then system caches with sudo.
        let home_prefix = format!("{}/", home.to_string_lossy().trim_end_matches('/'));
        if args.has("--home-only") {
            report.items.retain(|item| item.path.starts_with(&home_prefix));
        } else if args.has("--outside-home") {
            report.items.retain(|item| !item.path.starts_with(&home_prefix));
        }
        report
    };
    let options = CleanOptions {
        apply,
        permanent,
        include_caution,
        categories: categories.clone(),
    };
    let selection = options.select(&report);

    if selection.is_empty() {
        if json {
            print_json(&CleanPayload {
                apply,
                reclaimed_bytes: 0,
                trashed_bytes: 0,
                planned: Vec::new(),
                moved_to_trash: Vec::new(),
                deleted: Vec::new(),
                skipped: Vec::new(),
                failed: Vec::new(),
            })?;
        } else {
            drop(spinner);
            let hint = (!include_caution).then(|| color("2", "Some items need review; pass --include-caution to include them."));
            tui::say(Tone::Dim, "Nothing selected.", &hint.into_iter().collect::<Vec<_>>());
            say_time_limits(&report);
        }
        return Ok(0);
    }

    let cleaner = Cleaner::new(home.clone(), true);
    let result = cleaner.clean(&selection, &options);
    drop(spinner);
    if apply {
        record_history("clean", &result);
        give_logs_back();
    }

    if json {
        print_json(&CleanPayload {
            apply,
            reclaimed_bytes: result.reclaimed_bytes(),
            trashed_bytes: result.trashed_bytes(),
            planned: result
                .planned
                .iter()
                .map(|item| item.path.clone())
                .collect(),
            moved_to_trash: result
                .moved_to_trash
                .iter()
                .map(|item| item.path.clone())
                .collect(),
            deleted: result
                .deleted
                .iter()
                .map(|item| item.path.clone())
                .collect(),
            skipped: result
                .skipped
                .iter()
                .map(|failure| FailurePayload {
                    path: failure.path.clone(),
                    reason: failure.reason.clone(),
                })
                .collect(),
            failed: result
                .failed
                .iter()
                .map(|failure| FailurePayload {
                    path: failure.path.clone(),
                    reason: failure.reason.clone(),
                })
                .collect(),
        })?;
    } else {
        if apply {
            print_clean_applied(&result, permanent, &home);
        } else {
            print_clean_dry_run(&result, &home);
        }
        say_time_limits(&report);
    }

    Ok(if result.failed.is_empty() { 0 } else { 1 })
}

/// Cleans exactly the items a caller already confirmed, re-validating every
/// path against the same rule roots, allowed roots and file identity checks the
/// scanner and cleaner use. Used by the app after the user approves a selection.
/// Removes `items` and says what could not be removed, after `failures`
/// that were found before the removal began.
fn artifact_removal(
    items: &[Artifact],
    mut failures: Vec<FailurePayload>,
    apply: bool,
    permanent: bool,
    home: PathBuf,
) -> RemoveItemsPayload {
    let result = ArtifactCleaner::new(home).clean(items, apply, permanent, true);
    for failure in result.skipped.iter().chain(result.failed.iter()) {
        failures.push(FailurePayload {
            path: failure.path.clone(),
            reason: failure.reason.clone(),
        });
    }
    RemoveItemsPayload {
        apply,
        removed: (result.moved_to_trash.len() + result.deleted.len()) as i64,
        bytes: result.trashed_bytes() + result.reclaimed_bytes(),
        failures,
        trash_moves: result.trash_moves,
        notes: result.notes,
        log: result
            .moved_to_trash
            .iter()
            .map(|item| (item.path.clone(), item.bytes, false))
            .chain(result.deleted.iter().map(|item| (item.path.clone(), item.bytes, true)))
            .collect(),
    }
}

fn restore_items_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes", 2));
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| CliError::new(format!("could not read the Trash moves: {}", error), 2))?;
    let request: RestoreItemsRequest = serde_json::from_str(&input)
        .map_err(|error| CliError::new(format!("invalid Trash moves: {}", error), 2))?;
    let home = home_directory();
    let mut payload = RestoreItemsPayload { restored: Vec::new(), failures: Vec::new() };
    for item in request.moves {
        if !apply {
            payload.restored.push(item.from.clone());
            continue;
        }
        match removal::restore(&item, &home) {
            Ok(()) => payload.restored.push(item.from),
            Err(error) => payload.failures.push(FailurePayload { path: item.from, reason: error.to_string() }),
        }
    }
    if args.has("--json") {
        print_json(&payload)?;
    } else {
        println!("Restored {}", tui::amount(payload.restored.len(), "item"));
        for failure in &payload.failures {
            println!("  {} — {}", failure.path, failure.reason);
        }
    }
    Ok(if payload.failures.is_empty() { 0 } else { 1 })
}

fn remove_items_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes", 2));
    }
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| CliError::new(format!("could not read the item list: {}", error), 2))?;
    let request: RemoveItemsRequest = serde_json::from_str(&input)
        .map_err(|error| CliError::new(format!("invalid item list: {}", error), 2))?;
    let home = home_directory();

    // The name each kind of removal goes by in the history.
    let command = match &request {
        RemoveItemsRequest::Junk { .. } => "clean",
        RemoveItemsRequest::Artifact { .. } | RemoveItemsRequest::Files { .. } | RemoveItemsRequest::Duplicates { .. } => "remove",
        RemoveItemsRequest::Startup { .. } => "startup",
        RemoveItemsRequest::Trash => "empty-trash",
    }
    .to_string();
    let payload = match request {
        RemoveItemsRequest::Junk { items, permanent } => {
            let result = Cleaner::new(home, true).clean(
                &items,
                &CleanOptions {
                    apply,
                    permanent,
                    include_caution: true,
                    categories: None,
                },
            );
            let mut failures: Vec<FailurePayload> = result
                .skipped
                .iter()
                .map(|failure| FailurePayload {
                    path: failure.path.clone(),
                    reason: failure.reason.clone(),
                })
                .collect();
            failures.extend(result.failed.iter().map(|failure| FailurePayload {
                path: failure.path.clone(),
                reason: failure.reason.clone(),
            }));
            RemoveItemsPayload {
                apply,
                removed: (result.moved_to_trash.len() + result.deleted.len()) as i64,
                bytes: result.trashed_bytes() + result.reclaimed_bytes(),
                failures,
                trash_moves: Vec::new(),
                notes: Vec::new(),
                log: result
                    .moved_to_trash
                    .iter()
                    .map(|item| (item.path.clone(), item.bytes, false))
                    .chain(result.deleted.iter().map(|item| (item.path.clone(), item.bytes, true)))
                    .collect(),
            }
        }
        RemoveItemsRequest::Artifact { items, permanent } => {
            artifact_removal(&items, Vec::new(), apply, permanent, home)
        }
        RemoveItemsRequest::Startup { paths, permanent } => {
            let mut items: Vec<Artifact> = Vec::new();
            let mut missing: Vec<FailurePayload> = Vec::new();
            for path in paths {
                let source = maclean_core::safety::standardized(&rules::expand_tilde(&path));
                let url = PathBuf::from(&source);
                let parent = url
                    .parent()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let name = url
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default();
                match ArtifactBuilder::make(&source, &parent, "Startup item", &name, Risk::Caution, true) {
                    Some(artifact) => items.push(artifact),
                    None => missing.push(FailurePayload {
                        path,
                        reason: "not found or not a regular file".to_string(),
                    }),
                }
            }
            artifact_removal(&items, missing, apply, permanent, home)
        }
        RemoveItemsRequest::Files { paths, bytes, permanent } => engine_cmd::trash_files(&paths, &bytes, apply, permanent, &home),
        RemoveItemsRequest::Duplicates { paths, groups, permanent } => engine_cmd::trash_duplicates(&paths, &groups, apply, permanent, &home),
        RemoveItemsRequest::Trash => engine_cmd::empty_trash(apply, &home),
    };
    payload.record(&command);

    if args.has("--json") {
        print_json(&payload)?;
    } else {
        println!(
            "{} {}, {}",
            if apply { "Removed" } else { "Planned" },
            tui::amount(payload.removed as usize, "item"),
            human_bytes(payload.bytes)
        );
        for failure in &payload.failures {
            println!("  {} — {}", failure.path, failure.reason);
        }
    }
    // The payload reports per-item failures; the caller needs it either way.
    Ok(0)
}

fn apps_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(code) = engine_cmd::apps(args)? {
        return Ok(code);
    }
    let home = home_directory();
    let apps = match args.last_value("--unused-days") {
        Some(raw) => {
            let days = raw.parse::<i64>().ok().filter(|days| *days >= 0);
            let Some(days) = days else {
                return Err(CliError::new(
                    "--unused-days expects a non-negative integer",
                    2,
                ));
            };
            app_catalog::unused(days, &home)
        }
        None => app_catalog::installed(&home),
    };

    if args.has("--json") {
        print_json(&AppsPayload {
            total_bytes: apps.iter().map(|app| app.bytes).sum(),
            apps,
        })?;
        return Ok(0);
    }

    if apps.is_empty() {
        println!("No applications found.");
        return Ok(0);
    }

    let total: i64 = apps.iter().map(|app| app.bytes).sum();
    println!(
        "{} {}",
        color("1;36", "Applications"),
        color(
            "2",
            &format!("— {} apps, {}", apps.len(), human_bytes(total))
        )
    );
    for app in &apps {
        let identifier = app
            .bundle_id
            .clone()
            .unwrap_or_else(|| "unknown bundle id".to_string());
        let version = app
            .version
            .as_ref()
            .map(|version| format!(" v{}", version))
            .unwrap_or_default();
        let used = app
            .last_used
            .map(|date| format!(" · last used {}", date.abbreviated()))
            .unwrap_or_default();
        println!(
            "  {}  {}{}  {}",
            padded(&human_bytes(app.bytes), 10),
            app.name,
            version,
            color("2", &format!("{}{}", identifier, used))
        );
        println!("      {}", color("2", &app.path));
    }
    Ok(0)
}

fn rules_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(code) = engine_cmd::rules(args)? {
        return Ok(code);
    }
    let active = rules::all();
    let payload: Vec<RulePayload> = active
        .iter()
        .map(|rule| RulePayload {
            id: rule.id.clone(),
            title: rule.title.clone(),
            category: rule.category,
            risk: rule.risk,
            autoselect: rule.autoselect,
            requires_root: rule.requires_root,
            scan_only: rule.scan_only,
        })
        .collect();

    if args.has("--json") {
        print_json(&payload)?;
        return Ok(0);
    }

    let resolved = rules::resolved();
    let book = RuleBook::shared();
    println!(
        "{} {}",
        color("1;36", "Scan rules"),
        color(
            "2",
            &format!(
                "— {} active of {} · {}",
                payload.len(),
                resolved.len(),
                book.url.to_string_lossy()
            )
        )
    );
    for rule in &resolved {
        let mode = if rule.scan_only {
            "scan-only"
        } else if rule.autoselect {
            "auto"
        } else {
            "review"
        };
        let root = if rule.requires_root { " (root)" } else { "" };
        let state = if !book.is_enabled(&rule.id) {
            color("2", " [off]")
        } else if rule.origin == RuleOrigin::Custom {
            color("33", " [custom]")
        } else if rule.origin == RuleOrigin::Edited {
            color("36", " [edited]")
        } else {
            String::new()
        };
        println!(
            "  {} {} {}{}  {}{}",
            padded(rule.category.raw_value(), 8),
            padded(&rule.id, 26),
            rule.title,
            root,
            color("2", mode),
            state
        );
    }
    Ok(0)
}

fn leftovers_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let mut installed = leftovers::installed_bundle_ids(&home, SystemRegistry::spotlight_enabled());
    for app in uninstaller::apps(&home) {
        if let Some(bundle_id) = app.bundle_id {
            installed.insert(bundle_id);
        }
    }
    let groups = leftovers::orphans(&installed, None, true, &home, Date::now());

    if args.has("--json") {
        if args.has("--detail") {
            let payload: Vec<DetailedLeftoverPayload> = groups
                .iter()
                .map(|group| DetailedLeftoverPayload {
                    app_id: group.app_id.clone(),
                    name: group.display_name.clone(),
                    confidence: group.confidence.title().to_string(),
                    bytes: group.bytes(),
                    reasons: group.reasons.clone(),
                    items: group.items.clone(),
                    vendor_installed: group.vendor_installed,
                    trashed_app: group.trashed_app.clone(),
                })
                .collect();
            print_json(&payload)?;
            return Ok(0);
        }
        let payload: Vec<LeftoverPayload> = groups
            .iter()
            .map(|group| LeftoverPayload {
                app_id: group.app_id.clone(),
                name: group.display_name.clone(),
                confidence: group.confidence.title().to_string(),
                bytes: group.bytes(),
                reasons: group.reasons.clone(),
                items: group.items.clone(),
            })
            .collect();
        print_json(&payload)?;
        return Ok(0);
    }

    let total: i64 = groups.iter().map(|group| group.bytes()).sum();
    println!(
        "{} {}",
        color("1;36", "Leftovers of removed apps"),
        color(
            "2",
            &format!("— {} apps · {}", groups.len(), human_bytes(total))
        )
    );
    for group in &groups {
        println!(
            "  {}  {}  {}  [{}]",
            padded(&human_bytes(group.bytes()), 10),
            group.display_name,
            color("2", &group.app_id),
            group.confidence.title()
        );
        for item in &group.items {
            println!(
                "      {} {}  {}",
                color("2", &padded(&item.group, 22)),
                abbreviated(&item.path, &home),
                human_bytes(item.bytes)
            );
        }
    }
    println!(
        "{}",
        color(
            "2",
            "Read-only. Remove them from the app: Applications › Leftovers."
        )
    );
    Ok(0)
}

/// Why an app must not be uninstalled now: it, or a helper inside it, is
/// running, or MacLean could not tell. Removing an open app pulls files from
/// under it and leaves it writing its data back.
fn app_open(app: &uninstaller::AppInfo) -> Option<String> {
    match uninstaller::running_from(&app.path) {
        Some(pids) if pids.is_empty() => None,
        Some(_) => Some(format!("{} is running.", app.name)),
        None => Some(format!("Could not check whether {} is running.", app.name)),
    }
}

fn uninstall_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let Some(query) = args.positionals.first() else {
        return Err(CliError::new(
            "usage: maclean uninstall <app name, bundle id, or .app path>",
            2,
        ));
    };

    let home = home_directory();
    let apps = uninstaller::apps(&home);
    let matches = uninstaller::find(query, &apps);

    if matches.is_empty() {
        return Err(CliError::new(
            format!("no application matching '{}'", query),
            2,
        ));
    }
    if matches.len() > 1 {
        println!("Multiple applications match '{}':", query);
        for app in matches.iter().take(20) {
            println!(
                "  {}  {}  {}",
                app.name,
                app.bundle_id.as_deref().unwrap_or("unknown"),
                app.path
            );
        }
        return Err(CliError::new(
            "use a more specific name or the full .app path",
            2,
        ));
    }

    let app = &matches[0];
    if let Some(why) = uninstaller::refusal(app) {
        return Err(CliError::new(why, 2));
    }
    // An open app is never uninstalled: its files would be pulled from under
    // it, and it would write its data straight back.
    if args.has("--apply") {
        if let Some(why) = app_open(app) {
            return Err(CliError::new(format!("{} Quit it before uninstalling.", why), 2));
        }
    }
    let mut artifacts = uninstaller::plan(app, &home);
    mark_app_data(&mut artifacts, args.has("--with-data"), args.has("--keep-data"));
    let run = run_artifacts(&artifacts, args, &home)?;
    let title = format!("Uninstall {}", app.name);

    if args.has("--json") {
        print_json(&UninstallPayload {
            app: app.clone(),
            result: artifact_payload(&title, &artifacts, &run),
        })?;
    } else {
        println!(
            "{} {}",
            color("1;36", &title),
            color("2", app.bundle_id.as_deref().unwrap_or(&app.path))
        );
        print_artifact_run(&title, &artifacts, &run, &home);
    }

    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}


/// Mole's data options for an uninstall. `--keep-data` keeps every piece of
/// personal data (settings, containers, web storage, saved state) and removes
/// only the app, its caches, logs and helpers. `--with-data` also selects data
/// found by the app's name, except browser profiles and App Group
/// containers, which other apps can share.
fn mark_app_data(artifacts: &mut [Artifact], with_data: bool, keep_data: bool) {
    const DATA: [&str; 9] = [
        "/Library/Application Support/",
        "/Library/Containers/",
        "/Library/Group Containers/",
        "/Library/Preferences/",
        "/Library/WebKit/",
        "/Library/HTTPStorages/",
        "/Library/Cookies/",
        "/Library/Saved Application State/",
        "/Library/Application Scripts/",
    ];
    for artifact in artifacts.iter_mut() {
        let is_data = DATA.iter().any(|folder| artifact.path.contains(folder));
        if !is_data {
            continue;
        }
        if keep_data {
            artifact.autoselect = false;
        } else if with_data {
            let shared = artifact.path.contains("/Library/Group Containers/")
                || ["Google/Chrome", "BraveSoftware", "Firefox/Profiles", "Microsoft Edge", "Arc/User Data", "Vivaldi"]
                    .iter()
                    .any(|profile| artifact.path.contains(profile));
            if !shared {
                artifact.autoselect = true;
            }
        }
    }
}

fn disk_images_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let min_bytes = if args.values.contains_key("--min-size") {
        parse_min_bytes(args)?
    } else {
        100 * 1024 * 1024
    };
    let older_than = args
        .last_value("--older-than")
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(30);
    let artifacts = disk_images::scan(&home, None, older_than.max(0), min_bytes);
    let run = run_artifacts(&artifacts, args, &home)?;

    if args.has("--json") {
        print_json(&artifact_payload("Unused disk images", &artifacts, &run))?;
    } else {
        print_artifact_run("Unused disk images", &artifacts, &run, &home);
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

fn purge_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let Some(whitelist) = whitelist_for(args, config::Mode::Clean, &home)? else {
        return Ok(0);
    };
    let min_bytes = parse_min_bytes(args)?;
    let recent_days = match args.last_value("--recent-days") {
        Some(raw) => {
            let days = raw.parse::<i64>().ok().filter(|days| *days >= 0);
            let Some(days) = days else {
                return Err(CliError::new(
                    "--recent-days expects a non-negative number of days",
                    2,
                ));
            };
            days
        }
        None => 7,
    };
    let roots = args.values.get("--path").map(|paths| {
        paths
            .iter()
            .map(|path| {
                PathBuf::from(maclean_core::safety::standardized(&rules::expand_tilde(
                    path,
                )))
            })
            .collect::<Vec<PathBuf>>()
    });
    // Without --path, the folders in purge_paths, if it names any.
    let roots = match roots {
        Some(roots) => Some(roots),
        None => {
            let purge = config::PurgePaths::load(&config::ConfigPaths::from_environment(), &home)
                .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
            purge.from_config.then(|| purge.roots(&[]))
        }
    };
    let spinner = progress(args, "Searching your code folders for build output…");
    let artifacts = config::filter_artifacts(
        project_artifacts::scan(project_artifacts::ProjectScanOptions {
            home: home.clone(),
            roots,
            recent_days,
            min_bytes,
            max_depth: 8,
            git: project_artifacts::GitProbe::executable(),
            include_empty: args.has("--include-empty"),
            progress: None,
            is_cancelled: None,
        }),
        &whitelist,
    );
    let run = run_artifacts(&artifacts, args, &home)?;
    drop(spinner);

    if args.has("--json") {
        print_json(&artifact_payload("Project build files", &artifacts, &run))?;
    } else {
        print_artifact_run("Project build folders", &artifacts, &run, &home);
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

fn cloud_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let min_bytes = if args.values.contains_key("--min-size") {
        parse_min_bytes(args)?
    } else {
        100 * 1024 * 1024
    };
    let home = home_directory();
    let scan = cloud::scan(&home, min_bytes);

    if args.has("--json") {
        print_json(&CloudPayload {
            locations: scan.locations,
            large_files: scan.large_files,
        })?;
        return Ok(0);
    }

    if scan.locations.is_empty() {
        println!("No local cloud storage found.");
        return Ok(0);
    }

    println!(
        "{} {}",
        color("1;36", "Cloud storage"),
        color("2", &format!("— {} locations", scan.locations.len()))
    );
    for location in &scan.locations {
        let count = format!("{} files", location.files);
        println!(
            "  {}  {}  {}",
            padded(&human_bytes(location.bytes), 10),
            location.name,
            color("2", &format!("({})", count))
        );
        println!("      {}", color("2", &abbreviated(&location.path, &home)));
    }

    if !scan.large_files.is_empty() {
        println!();
        println!(
            "{} {}",
            color("1;36", "Large cloud files"),
            color("2", &format!("— {}", scan.large_files.len()))
        );
        for file in scan.large_files.iter().take(50) {
            println!(
                "  {}  {}",
                padded(&human_bytes(file.bytes), 10),
                abbreviated(&file.path, &home)
            );
        }
    }
    Ok(0)
}

fn updates_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let pending = updates::pending_system_updates();
    if args.has("--json") {
        print_json(&UpdatesPayload { updates: pending })?;
        return Ok(0);
    }

    println!("{}", color("1;36", "System updates"));
    for update in &pending {
        println!("  {}", update);
    }
    println!();
    println!(
        "{}",
        color(
            "2",
            "Run `maclean scan --category updates` for downloaded update leftovers."
        )
    );
    Ok(0)
}

fn process_running(fragment: &str) -> bool {
    let processes = maclean_core::process_runner::run(
        "/bin/ps",
        &["-axo".to_string(), "comm=".to_string()],
        std::time::Duration::from_secs(10),
    );
    processes.stdout.to_lowercase().contains(fragment)
}

fn privacy_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let apply = args.has("--apply");
    if apply && !args.has("--force") {
        let running: Vec<&str> = [
            "google chrome",
            "safari",
            "firefox",
            "microsoft edge",
            "brave browser",
            "/arc.app/",
        ]
        .into_iter()
        .filter(|name| process_running(name))
        .collect();
        if !running.is_empty() {
            return Err(CliError::new(
                format!(
                    "Quit {} before cleaning privacy data, or pass --force.",
                    running.join(", ")
                ),
                2,
            ));
        }
    }

    let home = home_directory();
    let artifacts = privacy::scan(&home);
    let run = run_artifacts(&artifacts, args, &home)?;
    if args.has("--json") {
        print_json(&artifact_payload("Privacy", &artifacts, &run))?;
    } else {
        print_artifact_run("Privacy", &artifacts, &run, &home);
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

fn mail_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    if args.has("--trash") {
        let report = mail_trash::scan(&home, args.has("--include-junk"));
        let apply = args.has("--apply");
        if apply && !args.has("--yes") {
            return Err(CliError::new("--apply requires --yes", 2));
        }
        if apply && !args.has("--force") && process_running("/mail.app/") {
            return Err(CliError::new(
                "Quit Mail before cleaning Mail Trash, or pass --force.",
                2,
            ));
        }
        let permanent = removal_permanent(args);
        if !apply {
            if args.has("--json") {
                print_json(&report)?;
            } else {
                print_mail_trash(&report, &home);
            }
            return Ok(0);
        }
        let result = deep_cleaner::clean_mail_trash(&report, apply, permanent, &home);
        if args.has("--json") {
            print_json(&result)?;
        } else {
            print_deep_clean_result(
                if permanent {
                    "Deleted Mail Trash"
                } else {
                    "Moved Mail Trash to Trash"
                },
                &result,
            );
            println!("Mail may rebuild its index when it next opens.");
        }
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    if args.has("--apply") && !args.has("--force") && process_running("/mail.app/") {
        return Err(CliError::new(
            "Quit Mail before cleaning attachments, or pass --force.",
            2,
        ));
    }
    let artifacts = mail_scanner::scan(&home);
    let run = run_artifacts(&artifacts, args, &home)?;
    if args.has("--json") {
        print_json(&artifact_payload("Mail attachments", &artifacts, &run))?;
    } else {
        print_artifact_run("Mail attachments", &artifacts, &run, &home);
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

fn performance_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(code) = engine_cmd::performance(args)? {
        return Ok(code);
    }
    let home = home_directory();

    if let Some(path) = args.values.get("--remove").and_then(|values| values.first()) {
        if !args.has("--yes") {
            return Err(CliError::new("--remove requires --yes", 2));
        }
        let source = maclean_core::safety::standardized(&rules::expand_tilde(path));
        let url = PathBuf::from(&source);
        let parent = url
            .parent()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name = url
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Some(artifact) = ArtifactBuilder::make(
            &source,
            &parent,
            "Startup item",
            &name,
            Risk::Caution,
            true,
        ) else {
            return Err(CliError::new(format!("not found: {}", source), 2));
        };

        let result = ArtifactCleaner::new(home.clone()).clean(
            std::slice::from_ref(&artifact),
            true,
            removal_permanent(args),
            true,
        );
        let run = ArtifactRun {
            apply: true,
            include_caution: true,
            permanent: removal_permanent(args),
            result,
        };
        if args.has("--json") {
            print_json(&artifact_payload(
                "Remove startup item",
                &[artifact],
                &run,
            ))?;
        } else if !run.result.failed.is_empty() {
            for failure in &run.result.failed {
                println!(
                    "{} {} — {}",
                    color("31", "failed:"),
                    failure.path,
                    failure.reason
                );
            }
        } else {
            println!("Removed {}.", name);
        }
        return Ok(if run.result.failed.is_empty() { 0 } else { 1 });
    }

    if args.has("--flush-dns") {
        return flush_dns_command(args);
    }

    let items = performance::startup_items(&home, true);
    let snapshots = performance::local_snapshots();
    let memory = performance::memory();

    if args.has("--json") {
        print_json(&PerformancePayload {
            startup_items: items,
            local_snapshots: snapshots,
            memory,
        })?;
        return Ok(0);
    }

    println!(
        "{} {}",
        color("1;36", "Startup items"),
        color("2", &format!("— {}", items.len()))
    );
    for item in &items {
        let marker = if item.broken {
            color("33", "!")
        } else {
            color("32", "●")
        };
        let broken = if item.broken {
            color("33", "  broken")
        } else {
            String::new()
        };
        let root = if item.requires_root {
            color("2", "  (root)")
        } else {
            String::new()
        };
        println!("  {} {}{}{}", marker, item.label, broken, root);
        let detail = if item.program.is_empty() {
            item.path.clone()
        } else {
            item.program.clone()
        };
        println!(
            "      {}",
            color("2", &format!("{} · {} · {}", item.kind, item.scope, detail))
        );
    }

    println!();
    println!(
        "{} {}",
        color("1;36", "Local snapshots"),
        color("2", &format!("— {}", snapshots.len()))
    );
    if snapshots.is_empty() {
        println!("  {}", color("2", "none"));
    } else {
        for snapshot in snapshots.iter().take(30) {
            println!("  {}", snapshot);
        }
    }

    if let Some(memory) = &memory {
        println!();
        println!("{}", color("1;36", "Memory"));
        println!("  Total: {}", human_memory(memory.total_bytes as i64));
        println!("  Available: {}", human_memory(memory.free_bytes as i64));
        println!("  Wired: {}", human_memory(memory.wired_bytes as i64));
        println!("  Compressed: {}", human_memory(memory.compressed_bytes as i64));
    }
    Ok(0)
}

fn artifacts_for_removing_copies(
    path_groups: Vec<Vec<String>>,
    roots: &[PathBuf],
    group: &str,
    autoselect: bool,
) -> Vec<Artifact> {
    let standard_roots: Vec<String> = roots
        .iter()
        .map(|root| maclean_core::safety::standardized(&root.to_string_lossy()))
        .collect();
    let mut artifacts = Vec::new();
    for paths in path_groups {
        if paths.len() <= 1 {
            continue;
        }
        let keep = paths.first().cloned().unwrap_or_default();
        for path in paths.into_iter().skip(1) {
            let root = standard_roots
                .iter()
                .find(|root| path.starts_with(&format!("{}/", root)))
                .cloned()
                .or_else(|| {
                    Path::new(&path)
                        .parent()
                        .map(|value| value.to_string_lossy().into_owned())
                })
                .unwrap_or_default();
            let detail = if keep.is_empty() {
                String::new()
            } else {
                format!("keep {}", keep)
            };
            if let Some(artifact) = ArtifactBuilder::make(
                &path,
                &root,
                group,
                &detail,
                Risk::Caution,
                autoselect,
            ) {
                artifacts.push(artifact);
            }
        }
    }
    artifacts
}

fn duplicates_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let similar = args.has("--similar-images");
    let min_bytes = if args.values.contains_key("--min-size") {
        parse_min_bytes(args)?
    } else {
        1024 * 1024
    };

    let directories: Vec<PathBuf> = args
        .values
        .get("--path")
        .map(|paths| {
            paths
                .iter()
                .map(|path| PathBuf::from(rules::expand_tilde(path)))
                .collect()
        })
        .unwrap_or_default();
    let roots: Vec<PathBuf> = if directories.is_empty() {
        [
            "Downloads",
            "Desktop",
            "Documents",
            "Pictures",
            "Movies",
        ]
        .into_iter()
        .map(|name| home.join(name))
        .collect()
    } else {
        directories
    };

    if similar {
        let max_distance = match args.last_value("--max-distance") {
            Some(raw) => raw.parse::<u32>().map_err(|_| {
                CliError::new("--max-distance expects a non-negative number", 2)
            })?,
            None => 10,
        };
        let groups = duplicates::scan_similar_images(
            &roots,
            max_distance as _,
            std::cmp::max(min_bytes, 16 * 1024),
            8000,
        );
        if args.has("--json") {
            print_json(&DuplicatesPayload {
                similar_images: true,
                duplicate_groups: Vec::new(),
                wasted_bytes: groups.iter().map(|group| group.bytes).sum(),
                similar_image_groups: groups,
            })?;
            return Ok(0);
        }

        if groups.is_empty() {
            println!("No similar image groups found.");
            return Ok(0);
        }

        println!(
            "{} {}",
            color("1;36", "Similar images"),
            color("2", &format!("— {} groups", groups.len()))
        );
        for group in groups.iter().take(50) {
            println!(
                "  {}  {} images",
                padded(&human_bytes(group.bytes), 10),
                group.paths.len()
            );
            for path in group.paths.iter().take(6) {
                println!("      {}", abbreviated(path, &home));
            }
            if group.paths.len() > 6 {
                println!("      {}", color("2", "…"));
            }
        }

        let artifacts = artifacts_for_removing_copies(
            groups.iter().map(|group| group.paths.clone()).collect(),
            &roots,
            "Similar image",
            false,
        );
        let run = run_artifacts(&artifacts, args, &home)?;
        println!();
        if run.apply {
            let targets = run.result.moved_to_trash.len() + run.result.deleted.len();
            if targets == 0 {
                println!("Nothing selected. Pass --include-caution --apply --yes to remove similar images.");
            } else {
                println!("{}", color("1", &format!("Cleaned {} similar images", targets)));
                println!(
                    "  Reclaimed: {}",
                    human_bytes(run.result.reclaimed_bytes() + run.result.trashed_bytes())
                );
            }
        } else {
            let bytes: i64 = run.result.planned.iter().map(|artifact| artifact.bytes).sum();
            println!(
                "{} {} files, {}. Nothing was changed.",
                color("1", "Dry run:"),
                run.result.planned.len(),
                human_bytes(bytes)
            );
            println!(
                "{}",
                color(
                    "2",
                    "Similar-image deletion needs --include-caution --apply --yes. Review the groups above first."
                )
            );
        }
        return Ok(if run.result.failed.is_empty() { 0 } else { 1 });
    }

    let groups = duplicates::scan(&roots, min_bytes);
    if args.has("--json") {
        print_json(&DuplicatesPayload {
            similar_images: false,
            wasted_bytes: groups.iter().map(|group| group.wasted_bytes()).sum(),
            duplicate_groups: groups,
            similar_image_groups: Vec::new(),
        })?;
        return Ok(0);
    }

    if groups.is_empty() {
        println!("No duplicates found.");
        return Ok(0);
    }

    let wasted: i64 = groups.iter().map(|group| group.wasted_bytes()).sum();
    println!(
        "{} {}",
        color("1;36", "Duplicates"),
        color(
            "2",
            &format!("— {} groups, {} reclaimable", groups.len(), human_bytes(wasted))
        )
    );
    for group in groups.iter().take(50) {
        println!(
            "  {}  {} copies  {}",
            padded(&human_bytes(group.size), 10),
            group.paths.len(),
            color("2", &group.hash.chars().take(12).collect::<String>())
        );
        for path in group.paths.iter().take(6) {
            println!("      {}", abbreviated(path, &home));
        }
    }

    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes. Run without --apply for a dry run.", 2));
    }
    let paths: Vec<String> = groups.iter().flat_map(|group| group.paths.iter().skip(1).cloned()).collect();
    let result = engine_cmd::trash_duplicates(&paths, &groups, apply, removal_permanent(args), &home);
    result.record("duplicates");
    println!();
    if apply {
        println!(
            "{}",
            color(
                "1",
                &format!(
                    "Cleaned {} duplicate files",
                    result.removed
                )
            )
        );
        println!(
            "  Reclaimed: {}",
            human_bytes(result.bytes)
        );
    } else {
        println!(
            "{} {} duplicate files, {}. Nothing was changed.",
            color("1", "Dry run:"),
            result.removed,
            human_bytes(result.bytes)
        );
        println!(
            "{}",
            color(
                "2",
                if removal_permanent(args) {
                    "Re-run with --apply --yes to delete all but the first copy of each group (--to-trash moves them to the Trash)."
                } else {
                    "Re-run with --apply --yes to move all but the first copy of each group to the Trash."
                }
            )
        );
    }
    for failure in &result.failures {
        println!("  {} — {}", failure.path, failure.reason);
    }
    Ok(if result.failures.is_empty() { 0 } else { 1 })
}

fn lens_command(args: &ParsedArgs) -> Result<i32, CliError> {
    lens_hybrid_cmd::lens_command(args)
}

fn chown_path(path: &Path, uid: u32) -> std::io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let text = CString::new(path.as_os_str().as_bytes())?;
    let result = unsafe { libc::chown(text.as_ptr(), uid, 20) };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

fn permissions_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(service) = args.last_value("--reset") {
        let Some(bundle) = args.last_value("--bundle") else {
            return Err(CliError::new("--reset requires --bundle <bundle id>", 2));
        };
        if service.is_empty() || bundle.is_empty() {
            return Err(CliError::new("service and bundle must not be empty", 2));
        }
        let apply = args.has("--apply");
        if apply && !args.has("--yes") {
            return Err(CliError::new("--apply requires --yes", 2));
        }
        let command = format!(
            "tccutil reset {} {}",
            permissions::tccutil_service_name(service),
            bundle
        );
        if !apply {
            if args.has("--json") {
                print_json(&serde_json::json!({ "apply": false, "command": command }))?;
            } else {
                println!(
                    "Would reset {} for {}. Pass --apply --yes to do it.",
                    service, bundle
                );
            }
            return Ok(0);
        }
        let result = permissions::reset(service, bundle);
        if args.has("--json") {
            print_json(&serde_json::json!({
                "apply": true,
                "command": command,
                "status": result.status,
                "stdout": result.stdout,
                "stderr": result.stderr,
            }))?;
            return Ok(0);
        }
        if result.status != 0 {
            return Err(CliError::new(
                format!("tccutil failed: {}", result.stderr.trim()),
                1,
            ));
        }
        println!("Reset {} for {}.", service, bundle);
        return Ok(0);
    }

    let home = home_directory();
    let report = permissions::scan(&home, None);
    if args.has("--json") {
        print_json(&report)?;
    } else {
        print_permissions(&report);
    }
    Ok(0)
}

fn photos_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let libraries: Vec<PathBuf> = args
        .values
        .get("--library")
        .map(|values| {
            values
                .iter()
                .map(|value| PathBuf::from(rules::expand_tilde(value)))
                .collect()
        })
        .unwrap_or_default();
    let max_distance = args
        .last_value("--max-distance")
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(10);
    let home = home_directory();
    let report = photos::scan(
        &home,
        if libraries.is_empty() {
            None
        } else {
            Some(&libraries)
        },
        args.has("--similar"),
        max_distance,
    );

    if args.has("--apply") {
        if !args.has("--yes") {
            return Err(CliError::new("--apply requires --yes", 2));
        }
        if !args.has("--force") && process_running("/photos.app/") {
            return Err(CliError::new(
                "Quit Photos before removing originals, or pass --force.",
                2,
            ));
        }
        let result = deep_cleaner::clean_photos_duplicates(
            &report,
            true,
            removal_permanent(args),
            &home,
        );
        if args.has("--json") {
            print_json(&result)?;
        } else {
            print_deep_clean_result("Photos duplicates", &result);
            println!("Photos may need to repair its library; keep a backup of the library.");
        }
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    if args.has("--json") {
        print_json(&report)?;
    } else {
        print_photos(&report);
    }
    Ok(0)
}

/// `system --translations`: unused `.lproj` folders in apps. Lists by default;
/// `--apply --yes` moves them to the Trash and re-signs each app;
/// `--restore --apply --yes` reads a result's `moves` (stdin) and puts them back.
fn translations_command(args: &ParsedArgs, home: &Path) -> Result<i32, CliError> {
    use maclean_core::translations;
    // Under sudo, the languages and the Trash are the invoking user's.
    let invoking = invoking_user_home();
    let home: &Path = invoking.as_deref().unwrap_or(home);
    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes", 2));
    }
    if args.has("--restore") {
        if !apply {
            return Err(CliError::new("--restore requires --apply --yes", 2));
        }
        #[derive(serde::Deserialize)]
        struct Moves {
            moves: Vec<maclean_core::removal::TrashMove>,
        }
        let input = match args.last_value("--moves-file") {
            Some(path) => std::fs::read_to_string(path)
                .map_err(|error| CliError::new(format!("could not read {}: {}", path, error), 2))?,
            None => engine_cmd::read_stdin()?,
        };
        let request: Moves = serde_json::from_str(&input)
            .map_err(|error| CliError::new(format!("invalid restore input: {}", error), 2))?;
        let result = translations::restore(&request.moves, home);
        if args.has("--json") {
            print_json(&result)?;
        } else {
            println!(
                "{} {}",
                color("1;36", "Translations restored"),
                color("2", &format!("— {}, {} re-signed", tui::amount(result.removed.len(), "folder"), tui::amount(result.resigned.len(), "app")))
            );
            for failure in result.failed.iter().take(12) {
                println!("  {}  {}", color("1;31", &failure.reason), failure.path);
            }
        }
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    let mut keep = translations::preferred_languages(home);
    if let Some(extra) = args.values.get("--keep") {
        keep.extend(extra.iter().flat_map(|value| value.split(',')).map(|value| value.trim().to_string()));
    }
    let roots = translations::default_application_roots(home);
    let report = translations::scan(&roots, &keep, translations::MIN_APP_BYTES);
    let only: Vec<String> = args.values.get("--app").cloned().unwrap_or_default();

    if !apply && only.is_empty() {
        if args.has("--json") {
            print_json(&report)?;
        } else {
            let ready: Vec<_> = report.apps.iter().filter(|app| app.status == "ready").collect();
            println!(
                "{} {}",
                color("1;36", "Unused translations"),
                color(
                    "2",
                    &format!(
                        "— keeping {}; {} across {}",
                        report.languages.join(", "),
                        human_bytes(report.bytes),
                        tui::amount(ready.len(), "app")
                    )
                )
            );
            for app in &report.apps {
                let note = if app.status == "ready" {
                    format!(
                        "{} language{}",
                        app.removable.len(),
                        if app.removable.len() == 1 { "" } else { "s" }
                    )
                } else {
                    format!("left alone: {}", app.reason.as_deref().unwrap_or(&app.status))
                };
                println!("  {:>10}  {}  {}", human_bytes(app.bytes), app.name, color("2", &note));
            }
            if !ready.is_empty() {
                println!("  Remove with: maclean system --translations --apply --yes");
            }
            if report.admin_bytes > 0 {
                println!(
                    "  {} more in apps owned by another user: sudo maclean system --translations --apply --yes",
                    human_bytes(report.admin_bytes)
                );
            }
        }
        return Ok(0);
    }

    let result = translations::remove(&report, &only, apply, home);
    if args.has("--json") {
        print_json(&result)?;
    } else {
        println!(
            "{} {}",
            color("1;36", "Unused translations"),
            color(
                "2",
                &format!(
                    "— {} {}, {}",
                    if apply { "moved to the Trash" } else { "would remove" },
                    tui::amount(if apply { result.removed.len() } else { result.planned.len() }, "folder"),
                    human_bytes(if apply { result.bytes } else { report.bytes })
                )
            )
        );
        for failure in result.failed.iter().take(12) {
            println!("  {}  {}", color("1;31", &failure.reason), failure.path);
        }
        if apply && !result.resigned.is_empty() {
            println!("  Re-signed {} ad hoc. Reinstall an app, or use --restore, to undo.", tui::amount(result.resigned.len(), "app"));
        }
    }
    Ok(if result.failed.is_empty() { 0 } else { 1 })
}

fn system_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    if args.has("--translations") {
        return translations_command(args, &home);
    }
    // Reading every app's architectures takes most of the time; whoever only
    // wants the folders can leave it out. Thinning is about the apps.
    let folders_only = args.has("--no-apps") && args.last_value("--thin").is_none();
    let report = protected_stores::scan(&protected_stores::ProtectedStoreScanOptions {
        home: home.clone(),
        application_roots: folders_only.then(Vec::new),
        ..protected_stores::ProtectedStoreScanOptions::default()
    });

    if let Some(architecture) = args.last_value("--thin") {
        let apply = args.has("--apply");
        if apply && !args.has("--yes") {
            return Err(CliError::new("--apply requires --yes", 2));
        }
        let result = universal_thinner::thin(
            &report,
            architecture,
            apply,
            !args.has("--no-resign"),
            &universal_thinner::default_backup_root(),
        );
        if args.has("--json") {
            print_json(&result)?;
        } else {
            println!(
                "{} {}",
                color("1;36", "Universal thinning"),
                color(
                    "2",
                    &format!("— {}, {} thinned", architecture, result.thinned.len())
                )
            );
            if !result.planned.is_empty() {
                println!("  Planned: {}", result.planned.len());
            }
            for failure in result.failed.iter().take(12) {
                println!("  {}  {}", color("1;31", &failure.reason), failure.path);
            }
            if apply {
                println!("  Backups: ~/Library/Application Support/MacLean/UniversalBackups");
            }
        }
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    let apply = args.has("--apply");
    if apply {
        if !args.has("--yes") {
            return Err(CliError::new("--apply requires --yes", 2));
        }
        if !args.has("--permanent") {
            return Err(CliError::new(
                "protected-store cleanup requires --permanent",
                2,
            ));
        }
        if unsafe { libc::geteuid() } != 0 {
            if auth::is_elevated_child() {
                return Err(CliError::new(
                    "protected-store cleanup requires root and elevation did not take effect",
                    2,
                ));
            }
            // One prompt for the whole command: the parent keeps the timestamp
            // alive, the child runs the same command with rights and reports.
            let mut forwarded: Vec<String> = vec![
                "system".to_string(),
                "--apply".to_string(),
                "--yes".to_string(),
                "--permanent".to_string(),
            ];
            for value in args.values.get("--include").into_iter().flatten() {
                forwarded.push("--include".to_string());
                forwarded.push(value.clone());
            }
            if args.has("--json") {
                forwarded.push("--json".to_string());
            }
            let status = auth::run_elevated(&forwarded)
                .map_err(|error| CliError::new(error, 1))?;
            return Ok(status);
        }
        let kinds: HashSet<String> = args
            .values
            .get("--include")
            .map(|values| {
                values
                    .iter()
                    .flat_map(|value| value.split(','))
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let selected: HashSet<String> = if kinds.is_empty() {
            ["deleted-user", "system-cache"]
                .iter()
                .map(|value| value.to_string())
                .collect()
        } else {
            kinds
        };
        let mut combined = DeepCleanResult::default();
        if selected.contains("document-version") {
            let document_report = document_versions::scan(&home, None, 14_400.0, 8_000);
            let document_result = document_versions::clean(&document_report, true);
            combined.planned.extend(document_result.planned);
            combined.moved_to_trash.extend(document_result.moved_to_trash);
            combined.deleted.extend(document_result.deleted);
            combined.failed.extend(document_result.failed);
        }
        let mut remaining = selected.clone();
        remaining.remove("document-version");
        if !remaining.is_empty() {
            let result = deep_cleaner::clean_protected_stores(
                &report,
                &remaining,
                true,
                true,
                true,
                &deep_cleaner::ProtectedStoreCleanOptions::default(),
            );
            combined.planned.extend(result.planned);
            combined.moved_to_trash.extend(result.moved_to_trash);
            combined.deleted.extend(result.deleted);
            combined.failed.extend(result.failed);
        }
        if args.has("--json") {
            print_json(&combined)?;
        } else {
            print_deep_clean_result("Protected stores", &combined);
        }
        return Ok(if combined.failed.is_empty() { 0 } else { 1 });
    }

    if args.has("--json") {
        print_json(&report)?;
    } else {
        print_protected_stores(&report);
    }
    Ok(0)
}

fn deep_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let report = deep_scan::scan(
        &home,
        &DeepScanOptions {
            include_permissions: !args.has("--no-permissions"),
            include_photos: !args.has("--no-photos"),
            include_mail_trash: !args.has("--no-mail"),
            include_protected_stores: !args.has("--no-system"),
            include_document_versions: !args.has("--no-document-versions"),
            include_similar_photos: args.has("--similar"),
        },
    );
    if args.has("--json") {
        print_json(&report)?;
        return Ok(0);
    }

    println!(
        "{} {}",
        color("1;36", "Deep scan"),
        color("2", &format!("— {}", report.generated.iso8601()))
    );
    println!();
    print_permissions(&report.permissions);
    println!();
    print_photos(&report.photos);
    println!();
    print_mail_trash(&report.mail_trash, &home);
    println!();
    print_document_versions(&report.document_versions);
    println!();
    print_protected_stores(&report.protected_stores);
    Ok(0)
}

fn document_versions_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let report = document_versions::scan(&home, None, 14_400.0, 8_000);
    if args.has("--apply") {
        if !args.has("--yes") {
            return Err(CliError::new("--apply requires --yes", 2));
        }
        let result = document_versions::clean(&report, true);
        if args.has("--json") {
            print_json(&result)?;
        } else {
            print_deep_clean_result("Document versions", &result);
        }
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }
    if args.has("--json") {
        print_json(&report)?;
    } else {
        println!(
            "{} {}",
            color("1;36", "Document versions"),
            color(
                "2",
                &format!("— {} files, {}", report.files.len(), human_bytes(report.total_bytes))
            )
        );
        for file in report.files.iter().take(25) {
            let selected: Vec<_> = file.versions.iter().filter(|version| version.selected).collect();
            println!(
                "  {}  {} · {}",
                padded(&human_bytes(file.bytes), 10),
                file.app,
                file.path
            );
            if !selected.is_empty() {
                let bytes: i64 = selected.iter().map(|version| version.bytes).sum();
                println!(
                    "      {}",
                    color(
                        "2",
                        &format!(
                            "selected {} versions, {}",
                            selected.len(),
                            human_bytes(bytes)
                        )
                    )
                );
            }
        }
        if let Some(error) = &report.error {
            println!("  {}", color("1;31", error));
        }
    }
    Ok(0)
}

fn protection_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(code) = engine_cmd::protection(args)? {
        return Ok(code);
    }
    let profile = args
        .last_value("--profile")
        .unwrap_or("protected")
        .to_lowercase();
    let extra_paths: Vec<PathBuf> = args
        .values
        .get("--path")
        .map(|values| {
            values
                .iter()
                .map(|value| PathBuf::from(rules::expand_tilde(value)))
                .collect()
        })
        .unwrap_or_default();
    let extra_strings: Vec<String> = extra_paths
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();

    let Some(configuration) = engine_cmd::profile_configuration(&profile, &extra_strings) else {
        return Err(CliError::new(
            format!(
                "unknown profile '{}'. Use fast, default, smart, protected, protected-dirs, paranoid, or paranoid-dirs.",
                profile
            ),
            2,
        ));
    };

    let explicit_yara = args
        .last_value("--yara-rules")
        .map(|value| PathBuf::from(rules::expand_tilde(value)));
    let yara_rules = explicit_yara.or_else(|| {
        if args.has("--no-bundled-rules") {
            None
        } else {
            bundled_rules::rules_directory()
        }
    });
    let use_clamav = args.has("--clamav");
    let clamav_database = args
        .last_value("--clamav-db")
        .map(|value| PathBuf::from(rules::expand_tilde(value)));
    let run_corpus_yara = if args.has("--corpus-yara") {
        Some(true)
    } else if args.has("--no-corpus-yara") {
        Some(false)
    } else {
        None
    };

    let home = home_directory();
    let corpus = match args.last_value("--corpus") {
        Some(source) => {
            let resolved = corpus_fetcher::resolve(
                source,
                None,
                args.has("--corpus-refresh"),
            )
            .map_err(|error| {
                CliError::new(format!("could not load corpus: {}", error), 2)
            })?;
            let corpus = PantherCorpus::load(
                &resolved.to_string_lossy(),
                &home,
                configuration.extended_rules_usage_enabled,
            )
            .map_err(|error| {
                CliError::new(format!("could not load corpus: {}", error), 2)
            })?;
            Some(corpus)
        }
        None => None,
    };

    let report = ProtectionScanner::new(configuration.clone(), home.clone()).scan(
        &extra_paths,
        yara_rules.as_deref(),
        use_clamav,
        clamav_database.as_deref(),
        corpus.as_ref(),
        run_corpus_yara,
    );

    if args.has("--json") {
        print_json(&report)?;
        return Ok(0);
    }

    let mut high = 0;
    let mut medium = 0;
    let mut low = 0;
    let mut info = 0;
    for finding in &report.findings {
        match finding.severity {
            Severity::High => high += 1,
            Severity::Medium => medium += 1,
            Severity::Low => low += 1,
            Severity::Info => info += 1,
        }
    }

    println!(
        "{} {}",
        color("1;36", "Protection audit"),
        color(
            "2",
            &format!(
                "— {} (mode {}, options 0x{:X})",
                configuration.scan_mode.title(),
                configuration.scan_mode.raw_value(),
                configuration.scan_option.raw_value
            )
        )
    );
    println!(
        "  {}",
        color(
            "2",
            &format!("Detectors: {}", configuration.options_description())
        )
    );
    let depth = if configuration.max_enumeration_depth < 0 {
        "unlimited".to_string()
    } else {
        configuration.max_enumeration_depth.to_string()
    };
    println!(
        "  {}",
        color(
            "2",
            &format!(
                "Depth: {} · extended rules: {} · privileged auth allowed: {} (never requested)",
                depth,
                configuration.extended_rules_usage_enabled,
                configuration
                    .scan_mode
                    .can_ask_privileged_agent_authorization_on_scan()
            )
        )
    );
    println!(
        "  {}",
        color("2", &format!("Scanned {} files", report.scanned_files))
    );
    if let Some(corpus) = &report.corpus {
        let version = corpus
            .version
            .as_ref()
            .map(|value| format!("v{}", value))
            .unwrap_or_else(|| "unknown version".to_string());
        println!(
            "  {}",
            color(
                "2",
                &format!(
                    "Corpus: {}, updated {} — {} hash, {} path, {} launch, {} team, {} section, {} YARA, {} targets",
                    version,
                    corpus.update_date.as_deref().unwrap_or("unknown"),
                    corpus.hash_rules,
                    corpus.path_rules,
                    corpus.launch_agent_rules,
                    corpus.team_id_rules,
                    corpus.section_hash_rules,
                    corpus.yara_rules,
                    corpus.scan_targets
                )
            )
        );
    }

    if report.findings.is_empty() {
        println!();
        println!("No findings.");
    } else {
        println!();
        println!(
            "{} {} high, {} medium, {} low, {} info",
            color("1", "Findings:"),
            high,
            medium,
            low,
            info
        );
        let visible = report.findings.len().min(100);
        for finding in report.findings.iter().take(visible) {
            print_finding(finding, &home);
        }
        if report.findings.len() > visible {
            println!(
                "  {}",
                color(
                    "2",
                    &format!(
                        "… and {} more (use --json)",
                        report.findings.len() - visible
                    )
                )
            );
        }
    }

    if let Some(yara) = &report.yara {
        println!();
        println!("{} {} matches", color("1", "YARA:"), yara.matches);
        if let Some(note) = &yara.note {
            println!("  {}", color("2", note));
        }
    } else {
        println!();
        println!(
            "{}",
            color(
                "2",
                "YARA: not requested (pass --yara-rules <file-or-directory> and --path <dir>)"
            )
        );
    }

    if let Some(corpus_yara) = &report.corpus_yara {
        println!();
        println!(
            "{} {} matches",
            color("1", "Corpus YARA:"),
            corpus_yara.matches
        );
        if let Some(note) = &corpus_yara.note {
            println!("  {}", color("2", note));
        }
    }

    if let Some(clamav) = &report.clamav {
        println!();
        println!("{} {} matches", color("1", "ClamAV:"), clamav.matches);
        if let Some(note) = &clamav.note {
            println!("  {}", color("2", note));
        }
    } else {
        println!();
        println!(
            "{}",
            color(
                "2",
                "ClamAV: not requested (pass --clamav; install with `brew install clamav`, update with `freshclam`)"
            )
        );
    }

    Ok(0)
}

fn print_finding(finding: &ProtectionFinding, home: &Path) {
    let tag = match finding.severity {
        Severity::High => color("31", "[HIGH]"),
        Severity::Medium => color("33", "[MED ]"),
        Severity::Low => color("36", "[LOW ]"),
        Severity::Info => color("2", "[INFO]"),
    };
    println!("  {} {}", tag, abbreviated(&finding.path, home));
    println!("      {}", finding.title);
    if !finding.detail.is_empty() {
        let detail: String = finding.detail.chars().take(300).collect();
        println!("      {}", color("2", &detail));
    }
}

fn quarantine_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(code) = engine_cmd::quarantine(args)? {
        return Ok(code);
    }
    let Some(path) = args.positionals.first() else {
        return Err(CliError::new(
            "usage: maclean quarantine <path> [--reason <text>]",
            2,
        ));
    };
    let expanded = rules::expand_tilde(path);
    let reason = args.last_value("--reason").unwrap_or("manual quarantine");
    let home = home_directory();
    match quarantine::quarantine(&expanded, reason, &home, None) {
        Ok(record) => {
            if args.has("--json") {
                print_json(&record)?;
            } else {
                println!("Quarantined {}", abbreviated(&record.original_path, &home));
                println!("{}", color("2", &record.quarantined_path));
            }
            Ok(0)
        }
        Err(error) => Err(CliError::new(
            format!("quarantine failed: {}", error),
            1,
        )),
    }
}

fn print_deep_clean_result(title: &str, result: &DeepCleanResult) {
    println!(
        "{} {}",
        color("1;36", title),
        color("2", &format!("— {} removed", result.removed_count()))
    );
    if !result.planned.is_empty() {
        println!("  Planned: {}", result.planned.len());
    }
    if !result.moved_to_trash.is_empty() {
        println!("  Moved to Trash: {}", result.moved_to_trash.len());
    }
    if !result.deleted.is_empty() {
        println!("  Deleted: {}", result.deleted.len());
    }
    for failure in result.failed.iter().take(12) {
        println!("  {}  {}", color("1;31", &failure.reason), failure.path);
    }
}

fn print_permissions(report: &permissions::PermissionReport) {
    let allowed = report.grants.iter().filter(|grant| grant.allowed()).count();
    println!(
        "{} {}",
        color("1;36", "Permissions"),
        color(
            "2",
            &format!("— {}/{} granted", allowed, report.grants.len())
        )
    );
    if let Some(error) = &report.error {
        println!("  {}", color("1;31", error));
        return;
    }
    for grant in report.grants.iter().take(40) {
        let state = if grant.allowed() {
            color("1;32", "allow")
        } else {
            color("2", "deny ")
        };
        let modified = grant
            .last_modified
            .map(|date| format!(" · {}", date.abbreviated()))
            .unwrap_or_default();
        println!("  {}  {}  {}{}", state, grant.service, grant.client, modified);
    }
    if report.grants.len() > 40 {
        println!(
            "  {}",
            color("2", &format!("… {} more", report.grants.len() - 40))
        );
    }
}

fn print_photos(report: &photos::PhotosDuplicateReport) {
    let originals: i64 = report.libraries.iter().map(|library| library.original_files).sum();
    println!(
        "{} {}",
        color("1;36", "Photos duplicates"),
        color(
            "2",
            &format!("— {} libraries, {} originals", report.libraries.len(), originals)
        )
    );
    if let Some(error) = &report.error {
        println!("  {}", color("2", error));
    }
    println!(
        "  Exact: {} groups, {} reclaimable",
        report.exact_groups.len(),
        human_bytes(report.wasted_bytes)
    );
    for group in report.exact_groups.iter().take(8) {
        if let Some(first) = group.paths.first() {
            println!(
                "    {} × {}  {}",
                human_bytes(group.size),
                group.paths.len(),
                first
            );
        }
    }
    if !report.similar_groups.is_empty() {
        println!(
            "  Similar: {} groups, {}",
            report.similar_groups.len(),
            human_bytes(report.similar_bytes)
        );
    }
    println!(
        "  {}",
        color(
            "2",
            "Report only: remove photos in Photos to keep its database consistent."
        )
    );
}

fn print_mail_trash(report: &mail_trash::MailTrashReport, home: &Path) {
    println!(
        "{} {}",
        color("1;36", "Mail Trash"),
        color(
            "2",
            &format!(
                "— {} mailboxes, {}",
                report.mailboxes.len(),
                human_bytes(report.total_bytes)
            )
        )
    );
    for mailbox in report.mailboxes.iter().take(20) {
        println!(
            "  {}  {} · {} messages",
            padded(&human_bytes(mailbox.bytes), 10),
            mailbox.mailbox,
            mailbox.message_count
        );
        println!("      {}", color("2", &abbreviated(&mailbox.path, home)));
    }
    println!(
        "  {}",
        color(
            "2",
            "Report only: delete messages in Mail to keep its index consistent."
        )
    );
}

fn print_protected_stores(report: &protected_stores::ProtectedStoreReport) {
    println!(
        "{} {}",
        color("1;36", "Protected stores"),
        color(
            "2",
            if report.is_root {
                "— running as root"
            } else {
                "— report only, root required for cleanup"
            }
        )
    );
    println!(
        "  Deleted users: {}, {}",
        tui::amount(report.deleted_users.len(), "item"),
        human_bytes(report.deleted_users.iter().map(|item| item.bytes).sum())
    );
    for item in report.deleted_users.iter().take(10) {
        println!("    {}  {}", padded(&human_bytes(item.bytes), 10), item.path);
    }
    println!(
        "  Document versions: {}, {}",
        tui::amount(report.document_versions.len(), "item"),
        human_bytes(
            report
                .document_versions
                .iter()
                .map(|item| item.bytes)
                .sum::<i64>()
        )
    );
    for item in report.document_versions.iter().take(10) {
        println!("    {}  {}", padded(&human_bytes(item.bytes), 10), item.path);
    }
    println!(
        "  System caches/logs: {}, {}",
        tui::amount(report.system_caches.len(), "item"),
        human_bytes(report.system_caches.iter().map(|item| item.bytes).sum())
    );
    for item in report.system_caches.iter().take(10) {
        println!("    {}  {}", padded(&human_bytes(item.bytes), 10), item.path);
    }
    println!(
        "  Universal binaries: {}, {} total, ~{} estimated savings",
        tui::amount(report.universal_binaries.len(), "item"),
        human_bytes(report.universal_bytes()),
        human_bytes(report.universal_savings())
    );
    for item in report.universal_binaries.iter().take(10) {
        println!(
            "    {}  {}  {}",
            padded(&human_bytes(item.estimated_savings), 10),
            item.name,
            item.archs.join(" ")
        );
    }
    for error in report.errors.iter().take(5) {
        println!("  {}", color("1;31", error));
    }
    println!(
        "  {}",
        color(
            "2",
            "Protected-store cleanup is not automated; universal thinning can invalidate code signatures."
        )
    );
}

fn print_document_versions(report: &document_versions::DocumentVersionsReport) {
    println!(
        "{} {}",
        color("1;36", "Document versions"),
        color(
            "2",
            &format!("— {} files, {}", report.files.len(), human_bytes(report.total_bytes))
        )
    );
    for file in report.files.iter().take(20) {
        let selected: Vec<_> = file.versions.iter().filter(|version| version.selected).collect();
        println!(
            "  {}  {} · {}",
            padded(&human_bytes(file.bytes), 10),
            file.app,
            file.path
        );
        if !selected.is_empty() {
            let bytes: i64 = selected.iter().map(|version| version.bytes).sum();
            println!(
                "      {}",
                color(
                    "2",
                    &format!("selected {} versions, {}", selected.len(), human_bytes(bytes))
                )
            );
        }
    }
    if let Some(error) = &report.error {
        println!("  {}", color("1;31", error));
    }
}

fn print_scan_report(report: &ScanReport, home: &Path) {
    if report.items.is_empty() {
        tui::say(Tone::Success, "Nothing to clean.", &[color("2", "No caches, logs or leftovers above the size limit.")]);
        return;
    }

    for category in JunkCategory::ALL {
        let items = report.items_in(category);
        if items.is_empty() {
            continue;
        }
        let bytes: i64 = items.iter().map(|item| item.bytes).sum();
        let visible = items.len().min(20);
        let mut lines: Vec<String> = items
            .iter()
            .take(visible)
            .map(|item| {
                let note = if item.autoselect {
                    item.rule_title.clone()
                } else {
                    format!("{} · review", item.rule_title)
                };
                item_line(item.autoselect, item.bytes, &abbreviated(&item.path, home), &note)
            })
            .collect();
        if items.len() > visible {
            lines.push(color(
                "2",
                &format!("… and {} more (use --json for the full list)", items.len() - visible),
            ));
        }
        tui::say(
            Tone::Accent,
            &format!(
                "{} {}",
                color("1", category.title()),
                color("2", &format!("· {} · {}", human_bytes(bytes), tui::amount(items.len(), "item")))
            ),
            &lines,
        );
        println!();
    }

    let mut lines = Vec::new();
    if !report.autoselected_items().is_empty() {
        lines.push(format!(
            "{} {} across {}",
            color("1", "Auto-selected:"),
            human_bytes(report.autoselected_bytes()),
            tui::amount(report.autoselected_items().len(), "item")
        ));
    }
    lines.push(color(
        "2",
        if maclean_core::removal::preferred_permanent() {
            "Run `maclean clean --apply --yes` to delete the auto-selected items (--to-trash to move them to the Trash)."
        } else {
            "Run `maclean clean --apply --yes` to move the auto-selected items to the Trash."
        },
    ));
    tui::say(
        Tone::Accent,
        &format!(
            "{} {} across {}",
            color("1", "Total:"),
            human_bytes(report.total_bytes()),
            tui::amount(report.items.len(), "item")
        ),
        &lines,
    );
}

/// The lines under "Cleaned N items": what went to the Trash, what was
/// deleted, what the safety checks skipped.
fn removal_lines(trashed: (usize, i64), deleted: (usize, i64), permanent: bool, skipped: &[(String, String)], home: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    if trashed.0 > 0 {
        lines.push(format!(
            "{} {}",
            color("1", &format!("Moved to Trash: {}", human_bytes(trashed.1))),
            color("2", "· empty the Trash to reclaim that space")
        ));
    }
    if permanent || deleted.0 > 0 {
        lines.push(color("1", &format!("Reclaimed: {}", human_bytes(deleted.1))));
    }
    if !skipped.is_empty() {
        lines.push(color("33", &format!("Skipped: {} by safety checks", skipped.len())));
        lines.extend(failure_lines(skipped, "33", home).into_iter().map(|line| format!("  {}", line)));
    }
    lines
}

/// A path the cleaners could not remove, and why; both cleaners have one.
trait Failure {
    fn path_and_reason(&self) -> (String, String);
}

impl Failure for maclean_core::cleaner::CleanFailure {
    fn path_and_reason(&self) -> (String, String) {
        (self.path.clone(), self.reason.clone())
    }
}

impl Failure for maclean_core::artifact::CleanFailure {
    fn path_and_reason(&self) -> (String, String) {
        (self.path.clone(), self.reason.clone())
    }
}

fn pairs<F: Failure>(failures: &[F]) -> Vec<(String, String)> {
    failures.iter().map(Failure::path_and_reason).collect()
}

fn print_clean_applied(result: &CleanResult, permanent: bool, home: &Path) {
    let targets = result.moved_to_trash.len() + result.deleted.len();
    let lines = removal_lines(
        (result.moved_to_trash.len(), result.trashed_bytes()),
        (result.deleted.len(), result.reclaimed_bytes()),
        permanent,
        &pairs(&result.skipped),
        home,
    );
    tui::say(Tone::Success, &color("1", &format!("Cleaned {}", tui::amount(targets, "item"))), &lines);
    if !result.failed.is_empty() {
        tui::say(
            Tone::Danger,
            &format!("Failed: {} could not be removed", result.failed.len()),
            &failure_lines(&pairs(&result.failed), "31", home),
        );
    }
}

/// Mole's preview file, ~/.config/mole/clean-list.txt: what `mo clean`
/// would remove, by category, with a note on how to protect a path.
fn write_clean_list(planned: &[maclean_core::models::JunkItem]) -> Result<PathBuf, String> {
    let file = config::ConfigPaths::from_environment().directory.join("clean-list.txt");
    let mut text = format!(
        "# Mole Cleanup Preview - {}\n#\n# How to protect files:\n# 1. Run mo clean --whitelist and press Enter to save your selections\n# 2. Append paths below to ~/.config/mole/whitelist, one per line\n# A saved file replaces optional defaults; built-in safety protections still apply.\n#\n# Example:\n#   /Users/*/Library/Caches/com.example.app\n#\n",
        maclean_core::date::Date::now().iso8601()
    );
    let mut section = "";
    for item in planned {
        let title = item.category.title();
        if title != section {
            text.push_str(&format!("\n=== {} ===\n", title));
            section = title;
        }
        text.push_str(&format!("{}  # {}\n", item.path, junk_size(item)));
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("Could not write {}: {}", file.display(), error))?;
    }
    std::fs::write(&file, text).map_err(|error| format!("Could not write {}: {}", file.display(), error))?;
    Ok(file)
}

fn print_clean_dry_run(result: &CleanResult, home: &Path) {
    let bytes: i64 = result.planned.iter().map(|item| item.bytes).sum();
    let mut lines: Vec<String> = result
        .planned
        .iter()
        .map(|item| format!("{}  {}", color("2", &padded(&junk_size(item), 9)), abbreviated(&item.path, home)))
        .collect();
    if mole_compat::entered_as_mole() {
        lines.push(color("2", "Run mo clean to clean them."));
        match write_clean_list(&result.planned) {
            Ok(file) => lines.push(color("2", &format!("Detailed file list: {}", abbreviated(&file.to_string_lossy(), home)))),
            Err(message) => lines.push(color("33", &message)),
        }
    } else {
        lines.push(color("2", interactive::Removal::preferred().rerun()));
    }
    tui::say(
        Tone::Accent,
        &format!(
            "{} {}, {}. Nothing was changed.",
            color("1", "Dry run:"),
            tui::amount(result.planned.len(), "item"),
            human_bytes(bytes)
        ),
        &lines,
    );
}

fn print_artifacts(
    artifacts: &[Artifact],
    title: &str,
    home: &Path,
    include_caution: bool,
    limit: usize,
) {
    if artifacts.is_empty() {
        tui::say(Tone::Success, &format!("{}: nothing found.", title), &[]);
        return;
    }

    // Build folders read best by project, as `mo purge` lists them.
    let by_project = title == "Project build folders";
    let sorted = if by_project {
        interactive::order_by_project(artifacts.to_vec())
    } else {
        let mut sorted = artifacts.to_vec();
        sorted.sort_by_key(|item| std::cmp::Reverse(item.bytes));
        sorted
    };
    let total: i64 = sorted.iter().map(|artifact| artifact.bytes).sum();
    let selected: Vec<&Artifact> = sorted
        .iter()
        .filter(|artifact| artifact.autoselect || include_caution)
        .collect();
    let selected_bytes: i64 = selected.iter().map(|artifact| artifact.bytes).sum();
    let project_of: HashMap<&str, String> = sorted
        .iter()
        .map(|artifact| (artifact.allowed_root.as_str(), interactive::project_of(&artifact.allowed_root)))
        .collect();
    let projects: HashSet<&String> = project_of.values().collect();

    let mut lines = Vec::new();
    let mut project: Option<&String> = None;
    for artifact in sorted.iter().take(limit) {
        let note = interactive::artifact_note(artifact, by_project);
        if by_project {
            let current = &project_of[artifact.allowed_root.as_str()];
            if project != Some(current) {
                project = Some(current);
                let members: Vec<&Artifact> = sorted
                    .iter()
                    .filter(|other| &project_of[other.allowed_root.as_str()] == current)
                    .collect();
                let bytes: i64 = members.iter().map(|member| member.bytes).sum();
                lines.push(format!(
                    "{} {}  {}",
                    color("1;36", "▾"),
                    color("1", &abbreviated(current, home)),
                    color("2", &format!("{} · {} folder{}", human_bytes(bytes), members.len(), if members.len() == 1 { "" } else { "s" }))
                ));
            }
            let relative = interactive::path_in_project(&artifact.path, current, home);
            lines.push(format!("  {}", item_line(artifact.autoselect, artifact.bytes, &relative, &note)));
        } else {
            lines.push(item_line(artifact.autoselect, artifact.bytes, &abbreviated(&artifact.path, home), &note));
        }
    }
    if sorted.len() > limit {
        lines.push(color(
            "2",
            &format!("… and {} more (use --json for the full list)", sorted.len() - limit),
        ));
    }
    let counted = if by_project {
        format!("· {} · {} in {}", human_bytes(total), tui::amount(sorted.len(), "folder"), tui::amount(projects.len(), "project"))
    } else {
        format!("· {} · {}", human_bytes(total), tui::amount(sorted.len(), "item"))
    };
    tui::say(Tone::Accent, &format!("{} {}", color("1", title), color("2", &counted)), &lines);
    println!();

    let mut notes = Vec::new();
    if selected.len() < sorted.len() && !include_caution {
        notes.push(color(
            "2",
            &{
                let waiting = sorted.len() - selected.len();
                format!("{} {} --include-caution.", tui::amount(waiting, "item"), if waiting == 1 { "needs" } else { "need" })
            },
        ));
    }
    tui::say(
        Tone::Accent,
        &format!(
            "{} {} across {}",
            color("1", "Selected:"),
            human_bytes(selected_bytes),
            tui::amount(selected.len(), "item")
        ),
        &notes,
    );
}

fn print_artifact_run(title: &str, artifacts: &[Artifact], run: &ArtifactRun, home: &Path) {
    if run.apply {
        let targets = run.result.moved_to_trash.len() + run.result.deleted.len();
        if targets == 0 {
            let mut lines = Vec::new();
            if !run.include_caution && artifacts.iter().any(|artifact| !artifact.autoselect) {
                lines.push(color("2", "Pass --include-caution to include review items."));
            }
            lines.extend(failure_lines(&pairs(&run.result.skipped), "33", home));
            tui::say(Tone::Dim, "Nothing selected.", &lines);
            return;
        }
        let lines = removal_lines(
            (run.result.moved_to_trash.len(), run.result.trashed_bytes()),
            (run.result.deleted.len(), run.result.reclaimed_bytes()),
            false,
            &pairs(&run.result.skipped),
            home,
        );
        tui::say(Tone::Success, &color("1", &format!("Cleaned {}", tui::amount(targets, "item"))), &lines);
        for note in &run.result.notes {
            tui::say(Tone::Info, note, &[]);
        }
        if !run.result.failed.is_empty() {
            tui::say(
                Tone::Danger,
                &format!("Failed: {} could not be removed", run.result.failed.len()),
                &failure_lines(&pairs(&run.result.failed), "31", home),
            );
        }
    } else {
        print_artifacts(artifacts, title, home, run.include_caution, 50);
        // `mo` asks right after this preview; it is not a dry run.
        if mole_mode::asking() {
            return;
        }
        let planned_bytes: i64 = run
            .result
            .planned
            .iter()
            .map(|artifact| artifact.bytes)
            .sum();
        tui::say(
            Tone::Dim,
            &format!(
                "{} {}, {}. Nothing was changed.",
                color("1", "Dry run:"),
                tui::amount(run.result.planned.len(), "item"),
                human_bytes(planned_bytes)
            ),
            &[color("2", interactive::Removal { permanent: run.permanent }.rerun())],
        );
    }
}

/// Reads the whitelist a mutating command must honour.
///
/// Returns `None` when `--whitelist` was passed: the list has been printed and
/// the caller should stop without scanning or removing anything.
fn whitelist_for(
    args: &ParsedArgs,
    mode: config::Mode,
    home: &Path,
) -> Result<Option<config::Whitelist>, CliError> {
    let paths = config::ConfigPaths::from_environment();
    let whitelist = config::Whitelist::load(&paths, mode, home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    if !args.has("--whitelist") {
        return Ok(Some(whitelist));
    }

    let tasks: Vec<(String, String)> = optimize_tasks().into_iter().map(|task| (task.id, task.title)).collect();
    whitelist_menu::manage(mode, &whitelist, home, &tasks).map_err(|message| CliError::new(message, 1))?;
    Ok(None)
}

/// Mole's process watch settings: `--proc-cpu-threshold` (percent, 100),
/// `--proc-cpu-window` (a Go duration, 5m) and `--proc-cpu-alerts`.
fn process_watch(args: &ParsedArgs) -> Result<(f64, String, bool), CliError> {
    let threshold = match args.last_value("--proc-cpu-threshold") {
        Some(raw) => raw.parse::<f64>().ok().filter(|value| value.is_finite() && *value > 0.0).ok_or_else(|| {
            CliError::new(format!("invalid value \"{}\" for flag -proc-cpu-threshold", raw), 2)
        })?,
        None => 100.0,
    };
    let window = args.last_value("--proc-cpu-window").unwrap_or("5m").to_string();
    if go_duration(&window).is_none() {
        return Err(CliError::new(format!("invalid value \"{}\" for flag -proc-cpu-window", window), 2));
    }
    let alerts = !matches!(args.last_value("--proc-cpu-alerts"), Some("false") | Some("0"));
    Ok((threshold, window, alerts))
}

/// A Go duration such as "1s", "500ms", "2m30s", or plain seconds.
fn go_duration(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    if let Ok(seconds) = raw.parse::<f64>() {
        return Some(seconds);
    }
    let mut total = 0.0;
    let mut rest = raw;
    while !rest.is_empty() {
        let digits = rest.find(|character: char| !(character.is_ascii_digit() || character == '.'))?;
        if digits == 0 {
            return None;
        }
        let value: f64 = rest[..digits].parse().ok()?;
        rest = &rest[digits..];
        let unit_length = rest.find(|character: char| character.is_ascii_digit() || character == '.').unwrap_or(rest.len());
        let scale = match &rest[..unit_length] {
            "ns" => 1e-9,
            "us" | "µs" => 1e-6,
            "ms" => 1e-3,
            "s" => 1.0,
            "m" => 60.0,
            "h" => 3_600.0,
            _ => return None,
        };
        total += value * scale;
        rest = &rest[unit_length..];
    }
    Some(total)
}

fn status_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let (threshold, window, alerts_on) = process_watch(args)?;
    if args.has("--watch") {
        return status_watch(args);
    }
    let report = status::collect();
    if args.has("--json") && mole_compat::entered_as_mole() {
        print_json(&status::mole_json(&report, threshold, &window, alerts_on))?;
        return Ok(0);
    }
    if args.has("--json") {
        print_json(&report)?;
        return Ok(0);
    }
    print_status_report(&report);
    Ok(0)
}

fn status_watch(args: &ParsedArgs) -> Result<i32, CliError> {
    let mole = mole_compat::entered_as_mole();
    let (threshold, window, alerts_on) = process_watch(args)?;
    let interval = match args.last_value("--interval") {
        Some(raw) => match go_duration(raw) {
            Some(value) if value.is_finite() && value >= 0.05 && value <= 86_400.0 => value,
            _ => {
                return Err(CliError::new(
                    "--interval expects seconds between 0.05 and 86400",
                    2,
                ))
            }
        },
        // Mole streams every second.
        None if mole => 1.0,
        None => 2.0,
    };
    let count = match args.last_value("--count") {
        Some(raw) => Some(raw.parse::<usize>().map_err(|_| {
            CliError::new("--count expects a non-negative integer", 2)
        })?),
        None => None,
    };
    if count == Some(0) {
        return Ok(0);
    }
    // Mole's --watch is always newline-delimited JSON.
    let json = args.has("--json") || mole;
    let mut seen: HashSet<i32> = HashSet::new();
    let mut emitted = 0usize;
    let mut drawn = 0usize;
    // Mole keeps the last 120 total network speeds.
    let mut received_history: std::collections::VecDeque<f64> = std::collections::VecDeque::new();
    let mut sent_history: std::collections::VecDeque<f64> = std::collections::VecDeque::new();
    loop {
        let report = status::collect();
        let alerts = watch_alerts(&report, &mut seen);
        if json && mole {
            let (received, sent) = status::network_totals(&report);
            for (history, value) in [(&mut received_history, received), (&mut sent_history, sent)] {
                history.push_back(value);
                if history.len() > 120 {
                    history.pop_front();
                }
            }
            let mut value = status::mole_json(&report, threshold, &window, alerts_on);
            value["network_history"] = serde_json::json!({ "rx_history": received_history, "tx_history": sent_history });
            print_json_line(&value)?;
        } else if json {
            let mut value = serde_json::to_value(&report)
                .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
            if !alerts.is_empty() {
                value["alerts"] = serde_json::to_value(&alerts)
                    .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
            }
            print_json_line(&value)?;
        } else {
            let mut lines = status_lines(&report);
            for alert in &alerts {
                lines.push(tui::bullet(
                    Tone::Warning,
                    &format!(
                        "{} (pid {}) is using {:.0}% CPU · {}",
                        alert.name,
                        alert.pid,
                        alert.cpu,
                        human_memory(alert.memory_bytes as i64)
                    ),
                ));
            }
            if stdout_is_tty() {
                // Redraw in place: back over the last frame, clear, draw.
                lines.push(tui::hint(&format!("Every {}s · ctrl+c to stop", interval)));
                let limit = tui::width();
                let mut frame = String::new();
                if drawn > 0 {
                    frame.push_str(&format!("\r\u{1b}[{}A\u{1b}[J", drawn));
                }
                for line in &lines {
                    frame.push_str(&tui::clip(line, limit));
                    frame.push('\n');
                }
                print!("{}", frame);
                let _ = std::io::stdout().flush();
                drawn = lines.len();
            } else {
                for line in &lines {
                    println!("{}", line);
                }
            }
        }
        emitted += 1;
        if count.map_or(false, |limit| emitted >= limit) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_secs_f64(interval));
    }
    Ok(0)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProcessAlert {
    pid: i32,
    name: String,
    cpu: f64,
    memory_bytes: u64,
    kind: &'static str,
}

fn watch_alerts(report: &status::Status, seen: &mut HashSet<i32>) -> Vec<ProcessAlert> {
    let mut alerts = Vec::new();
    for process in &report.top_processes {
        if seen.contains(&process.pid) {
            continue;
        }
        let cpu = process.cpu >= 50.0;
        let memory = process.memory_bytes >= 2 * 1024 * 1024 * 1024;
        if cpu || memory {
            alerts.push(ProcessAlert {
                pid: process.pid,
                name: process.name.clone(),
                cpu: process.cpu,
                memory_bytes: process.memory_bytes,
                kind: if cpu { "cpu" } else { "memory" },
            });
            seen.insert(process.pid);
        }
    }
    alerts
}

fn print_status_report(report: &status::Status) {
    for line in status_lines(report) {
        println!("{}", line);
    }
}

/// The status report in the transcript style: a panel of meters, then the
/// busiest processes. Shared by `status` and every refresh of `--watch`.
fn status_lines(report: &status::Status) -> Vec<String> {
    let tty = stdout_is_tty();
    let width = if tty { tui::width().min(96) } else { 80 };
    let label = |text: &str| tui::tone(Tone::Bold, &format!("{:<10}", text));
    let readings = &report.readings;
    let celsius = |value: f64| if value > 0.0 { format!(" · {:.0}°C", value) } else { String::new() };
    let rate = |bytes: f64| format!("{}/s", human_bytes(bytes.round() as i64));
    let meter = |percent: f64| {
        format!(
            "{} {}",
            tui::bar(percent / 100.0, 16, tui::load_tone(percent)),
            tui::tone(tui::load_tone(percent), &format!("{:>4}", format!("{:.0}%", percent)))
        )
    };
    let dim = |text: &str| tui::tone(Tone::Dim, text);

    let health = report.health_score;
    let health_tone = if health >= 80 {
        Tone::Success
    } else if health >= 60 {
        Tone::Warning
    } else {
        Tone::Danger
    };
    let machine = [readings.model.as_str(), readings.chip.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut body = vec![
        format!("{}  {}", tui::tone(Tone::Bold, &report.hostname), dim(&machine)),
        dim(&format!("{} · up {} · {} processes", report.platform, duration(report.uptime_seconds), report.processes)),
        format!("{}  {}", tui::tone(health_tone, &format!("Health {}/100", health)), dim(&report.health_message)),
        String::new(),
        format!(
            "{}{}  {}",
            label("CPU"),
            meter(report.cpu.usage_percent),
            dim(&format!(
                "user {:.0}% · system {:.0}% · {}{}",
                report.cpu.user_percent,
                report.cpu.system_percent,
                if readings.performance_cores > 0 && readings.efficiency_cores > 0 {
                    format!("{}P + {}E cores", readings.performance_cores, readings.efficiency_cores)
                } else {
                    format!("{} cores", report.cpu.cores)
                },
                celsius(readings.thermal.cpu_celsius)
            ))
        ),
    ];
    // Mole's per-core rows: shown under `mo`, or when status_prefs asks.
    let rows = status::core_rows_preference().or(mole_compat::entered_as_mole().then_some(2));
    if let Some(rows) = rows.filter(|_| !report.cpu.per_core.is_empty()) {
        let mut cores: Vec<(usize, f64)> = report.cpu.per_core.iter().copied().enumerate().collect();
        cores.sort_by(|left, right| right.1.total_cmp(&left.1));
        if rows > 0 {
            cores.truncate(rows);
        }
        for (index, usage) in cores {
            body.push(format!("{}{}", label(&format!(" core {}", index + 1)), meter(usage)));
        }
    }
    for gpu in &readings.gpus {
        let cores = if gpu.cores > 0 { format!(" · {} cores", gpu.cores) } else { String::new() };
        let kind = if gpu.integrated { " · integrated" } else { "" };
        body.push(format!(
            "{}{}  {}",
            label("GPU"),
            meter(gpu.usage_percent),
            dim(&format!("{}{}{}{}", gpu.name, cores, kind, celsius(readings.thermal.gpu_celsius)))
        ));
        let in_use = human_memory(gpu.memory_used_bytes as i64);
        let pool = human_memory(gpu.memory_total_bytes as i64);
        let memory = match gpu.memory {
            maclean_core::readings::GpuMemory::Unified => Some(format!("unified memory · {} in use of {}, shared with the CPU", in_use, pool)),
            maclean_core::readings::GpuMemory::Shared => Some(format!("shared memory · {} in use of {} RAM", in_use, pool)),
            maclean_core::readings::GpuMemory::Dedicated if gpu.memory_total_bytes > 0 => Some(format!("VRAM · {} in use of {}", in_use, pool)),
            _ if gpu.memory_used_bytes > 0 => Some(format!("{} in use", in_use)),
            _ => None,
        };
        if let Some(memory) = memory {
            body.push(format!("{}{}", label(""), dim(&memory)));
        }
    }
    body.extend([
        format!(
            "{}{}",
            label("Load"),
            dim(&format!(
                "{:.2}  {:.2}  {:.2}   (1, 5 and 15 minutes)",
                report.cpu.load_average[0], report.cpu.load_average[1], report.cpu.load_average[2]
            ))
        ),
        format!(
            "{}{}  {}",
            label("Memory"),
            meter(report.memory.used_percent),
            dim(&format!(
                "{} of {} · pressure {}",
                human_memory(report.memory.used_bytes as i64),
                human_memory(report.memory.total_bytes as i64),
                report.memory.pressure
            ))
        ),
    ]);
    if report.memory.swap_total_bytes > 0 {
        let percent = report.memory.swap_used_bytes as f64 * 100.0 / report.memory.swap_total_bytes as f64;
        body.push(format!(
            "{}{}  {}",
            label("Swap"),
            meter(percent),
            dim(&format!(
                "{} of {}",
                human_memory(report.memory.swap_used_bytes as i64),
                human_memory(report.memory.swap_total_bytes as i64)
            ))
        ));
    }
    for disk in &report.disks {
        let name = if disk.mount == "/" { "Disk".to_string() } else { format!("Disk {}", disk.mount) };
        body.push(format!(
            "{}{}  {}",
            label(&name),
            meter(disk.used_percent),
            dim(&format!(
                "{} free of {}{}",
                human_bytes(disk.available_bytes as i64),
                human_bytes(disk.total_bytes as i64),
                if disk.smart_status.is_empty() { String::new() } else { format!(" · SMART {}", disk.smart_status) }
            ))
        ));
    }
    if readings.trash_bytes > 0 {
        body.push(format!(
            "{}{}{}  {}",
            label("Trash"),
            if readings.trash_approximate { "over " } else { "" },
            human_bytes(readings.trash_bytes as i64),
            dim(if mole_compat::entered_as_mole() { "mo clean empties it" } else { "maclean clean --apply --yes empties it" })
        ));
    }
    body.push(format!(
        "{}{}",
        label("Disk I/O"),
        dim(&format!("read {} · write {}", rate(readings.disk_read_per_second), rate(readings.disk_write_per_second)))
    ));
    // Live speed per interface: Wi-Fi, Ethernet and the routed one.
    for (index, interface) in readings.interfaces.iter().enumerate() {
        let address = if interface.ip.is_empty() { String::new() } else { format!(" {}", interface.ip) };
        body.push(format!(
            "{}{}  {}",
            label(if index == 0 { "Network" } else { "" }),
            format!("↓ {:>9}  ↑ {:>9}", rate(interface.received_per_second), rate(interface.sent_per_second)),
            dim(&format!("{}{}", interface.name, address))
        ));
    }
    if readings.proxy.enabled {
        body.push(format!("{}{}", label("Proxy"), dim(&format!("{} {}", readings.proxy.kind, readings.proxy.host))));
    }
    // Without per-interface readings: the totals since boot. Wi-Fi and
    // Ethernet first; the dozen virtual interfaces macOS keeps are only counted.
    let mut physical: Vec<&String> = report.network.interfaces.iter().filter(|name| name.starts_with("en")).collect();
    physical.truncate(3);
    let others = report.network.interfaces.len().saturating_sub(physical.len());
    let interfaces = match (physical.is_empty(), others) {
        (true, 0) => "no interfaces".to_string(),
        (true, n) => format!("{} interfaces", n),
        (false, 0) => physical.iter().map(|name| name.as_str()).collect::<Vec<_>>().join(", "),
        (false, n) => format!(
            "{} +{} more",
            physical.iter().map(|name| name.as_str()).collect::<Vec<_>>().join(", "),
            n
        ),
    };
    if readings.interfaces.is_empty() { body.push(format!(
        "{}{}  {}",
        label("Network"),
        format!(
            "↓ {}  ↑ {}",
            human_bytes(report.network.received_bytes as i64),
            human_bytes(report.network.sent_bytes as i64)
        ),
        dim(&format!("since boot · {}", interfaces))
    )); }
    if let Some(battery) = &report.battery {
        let state = if battery.charging {
            "charging"
        } else if battery.on_ac {
            "on power"
        } else {
            "on battery"
        };
        let condition = [
            battery.capacity_percent.map(|percent| format!("health {}%", percent)),
            battery.cycle_count.filter(|count| *count > 0).map(|count| format!("{} cycles", count)),
            battery.condition.clone(),
        ]
        .into_iter()
        .flatten()
        .map(|part| format!(" · {}", part))
        .collect::<String>();
        let percent = battery.percent as f64;
        // A full battery is good news: the meter reads the other way round.
        let fill = if percent <= 10.0 {
            Tone::Danger
        } else if percent <= 25.0 {
            Tone::Warning
        } else {
            Tone::Success
        };
        body.push(format!(
            "{}{} {}  {}",
            label("Battery"),
            tui::bar(percent / 100.0, 16, fill),
            tui::tone(fill, &format!("{:>4}", format!("{}%", battery.percent))),
            dim(&format!("{}{}", state, condition))
        ));
    }
    let thermal = &readings.thermal;
    if thermal.system_watts > 0.0 || !thermal.fan_rpm.is_empty() {
        let mut parts: Vec<String> = Vec::new();
        if thermal.adapter_watts > 0.0 {
            parts.push(format!("{:.0} W adapter", thermal.adapter_watts));
        }
        if thermal.battery_watts > 0.5 {
            parts.push(format!("battery giving {:.1} W", thermal.battery_watts));
        }
        if thermal.battery_celsius > 0.0 {
            parts.push(format!("battery {:.0}°C", thermal.battery_celsius));
        }
        parts.push(if thermal.fan_rpm.is_empty() {
            "no fans".to_string()
        } else {
            format!("fans {}", thermal.fan_rpm.iter().map(|rpm| format!("{:.0} rpm", rpm)).collect::<Vec<_>>().join(", "))
        });
        let draw = if thermal.system_watts > 0.0 { format!("{:.1} W", thermal.system_watts) } else { "—".to_string() };
        body.push(format!("{}{}  {}", label("Power"), draw, dim(&parts.join(" · "))));
    }
    if !readings.bluetooth.is_empty() {
        let connected: Vec<String> = readings
            .bluetooth
            .iter()
            .filter(|device| device.connected)
            .map(|device| if device.battery.is_empty() { device.name.clone() } else { format!("{} {}", device.name, device.battery) })
            .collect();
        let paired = readings.bluetooth.len();
        let text = if connected.is_empty() {
            dim(&format!("{} paired, none connected", paired))
        } else {
            format!("{}  {}", connected.join(" · "), dim(&format!("{} paired", paired)))
        };
        body.push(format!("{}{}", label("Bluetooth"), text));
    }

    let mut lines = tui::panel(&body, width, Tone::Dim);
    if !report.top_processes.is_empty() {
        lines.push(tui::bullet(Tone::Accent, "Busiest processes"));
        let rows: Vec<String> = report
            .top_processes
            .iter()
            .map(|process| {
                format!(
                    "{}  {}  {} {}",
                    tui::tone(tui::load_tone(process.cpu.min(100.0)), &format!("{:>6}", format!("{:.0}%", process.cpu))),
                    format!("{:>9}", human_memory(process.memory_bytes as i64)),
                    process.name,
                    dim(&format!("pid {}", process.pid))
                )
            })
            .collect();
        lines.extend(tui::detail(&rows));
    }
    lines
}

fn duration(seconds: u64) -> String {
    let days = seconds / 86_400;
    let hours = (seconds % 86_400) / 3_600;
    let minutes = (seconds % 3_600) / 60;
    if days > 0 {
        format!("{}d {}h", days, hours)
    } else if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m", minutes)
    }
}

fn history_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let limit = match args.last_value("--limit") {
        Some(raw) => {
            let value = raw.parse::<usize>().ok().filter(|value| *value > 0);
            let Some(value) = value else {
                return Err(CliError::new(
                    "--limit expects a number between 1 and 200",
                    2,
                ));
            };
            history::normalize_limit(value)
        }
        None => history::DEFAULT_LIMIT,
    };
    let paths = history::LogPaths::from_environment();
    let report = history::History::read_with(&paths, history::LogPaths::counterpart().as_ref(), limit);

    if args.has("--json") {
        print_json(&report)?;
        return Ok(0);
    }

    let home = home_directory();
    let width = if stdout_is_tty() { tui::width() } else { 120 };
    let mut lines = Vec::new();
    if report.sessions.is_empty() {
        lines.push(color("2", "Nothing recorded yet."));
    }
    let command_width = report.sessions.iter().map(|session| session.command.chars().count()).max().unwrap_or(0).clamp(5, 14);
    for session in &report.sessions {
        let actions = session_actions(session);
        let mut facts = vec![history_time(&session.started_at)];
        if session.items > 0 {
            facts.push(format!("{} item{}", interactive_count(session.items as i64), if session.items == 1 { "" } else { "s" }));
        }
        if !session.size.is_empty() && session.size != "0B" {
            facts.push(session.size.replace("GB", " GB").replace("MB", " MB").replace("KB", " KB"));
        }
        facts.push(if actions.is_empty() { "no file actions".to_string() } else { actions });
        let failed = session.actions.failed > 0 || session.failed_tasks > 0;
        lines.push(format!(
            "{}  {}",
            tui::tone(if failed { Tone::Warning } else { Tone::Bold }, &pad_right(&session.command, command_width)),
            color("2", &facts.join(" · "))
        ));
    }
    tui::say(
        Tone::Accent,
        &format!("{} {}", color("1", "History"), color("2", &format!("· {} session{}", report.sessions.len(), if report.sessions.len() == 1 { "" } else { "s" }))),
        &lines,
    );
    if !report.deletions.is_empty() {
        println!();
        const SHOWN: usize = 12;
        let mut lines: Vec<String> = report
            .deletions
            .iter()
            .take(SHOWN)
            .map(|deletion| {
                let how = match deletion.mode.as_str() {
                    "permanent" => "deleted",
                    "trash" => "to Trash",
                    other => other,
                };
                let ok = deletion.status == "ok";
                let size = deletion.size_kb.map(|kb| human_bytes(kb * 1024)).unwrap_or_else(|| "?".to_string());
                let path = short_home(&deletion.path, &home);
                let room = width.saturating_sub(5 + 12 + 2 + 8 + 2 + 9 + 2).max(16);
                format!(
                    "{}  {}  {}  {}{}",
                    color("2", &history_time(&deletion.timestamp)),
                    if ok { pad_right(how, 8) } else { tui::tone(Tone::Warning, &pad_right(how, 8)) },
                    format!("{:>9}", size),
                    tui::truncate_middle(&path, room),
                    if ok { String::new() } else { tui::tone(Tone::Warning, &format!("  {}", deletion.status)) }
                )
            })
            .collect();
        if report.deletions.len() > SHOWN {
            lines.push(color("2", &format!("… {} more (--json for all)", report.deletions.len() - SHOWN)));
        }
        tui::say(Tone::Accent, &format!("{} {}", color("1", "Recent removals"), color("2", &format!("· {}", report.deletions.len()))), &lines);
    }
    println!();
    println!(
        "{}",
        tui::hint(&format!(
            "Logs: {} · {}",
            short_home(&report.logs.operations, &home),
            Path::new(&report.logs.deletions).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
        ))
    );
    Ok(0)
}

/// `2026-11-29 06:11:23` as `29 Nov 06:11`, the way the history reads.
fn history_time(stamp: &str) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let (date, time) = stamp.split_once(' ').unwrap_or((stamp, ""));
    let parts: Vec<&str> = date.split('-').collect();
    match (parts.as_slice(), time.get(..5)) {
        ([_, month, day], Some(clock)) => match month.parse::<usize>().ok().filter(|m| (1..=12).contains(m)) {
            Some(month) => format!("{:>2} {} {}", day.trim_start_matches('0'), MONTHS[month - 1], clock),
            None => stamp.to_string(),
        },
        _ => stamp.to_string(),
    }
}

fn short_home(path: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    match path.strip_prefix(home.as_ref()) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{}", rest),
        _ => path.to_string(),
    }
}

fn interactive_count(value: i64) -> String {
    analyze_view::count(value)
}

fn session_actions(session: &history::SessionEntry) -> String {
    let mut parts: Vec<String> = Vec::new();
    let actions = &session.actions;
    for (count, label) in [
        (actions.removed, "removed"),
        (actions.trashed, "trashed"),
        (actions.skipped, "skipped"),
        (actions.failed, "failed"),
        (actions.rebuilt, "rebuilt"),
        (actions.other, "other"),
    ] {
        if count > 0 {
            parts.push(format!("{} {}", label, count));
        }
    }
    parts.join(", ")
}

fn pad_right(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count >= width {
        return text.to_string();
    }
    format!("{}{}", text, " ".repeat(width - count))
}

fn completion_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let shell_name = match args.positionals.first() {
        Some(value) => value.clone(),
        None if mole_compat::entered_as_mole() => return install_completion(args),
        None => {
            println!("usage: maclean completion <bash|zsh|fish> [--json]");
            println!("{}", tui::hint("To turn completion on in your shell: maclean shell --completion"));
            return Ok(2);
        }
    };
    let Some(shell) = completion::Shell::parse(&shell_name) else {
        return Err(CliError::new(
            format!("unknown shell '{}'. Use bash, zsh or fish.", shell_name),
            2,
        ));
    };
    let program = invoked_name();
    let script = completion::for_shell(shell, &program);
    if args.has("--json") {
        print_json(&serde_json::json!({
            "command": "completion",
            "program": program,
            "shell": shell_name,
            "completion": script,
        }))?;
    } else {
        print!("{}", script);
    }
    Ok(0)
}

/// `mo completion` with no shell named, as in Mole: turns completion on in
/// the login shell's startup file; `--dry-run` says where without writing.
fn install_completion(args: &ParsedArgs) -> Result<i32, CliError> {
    let shell = std::env::var("SHELL").unwrap_or_default();
    let shell = Path::new(&shell).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if completion::Shell::parse(&shell).is_none() {
        return Err(CliError::new(
            format!("Unsupported shell: {}
Run 'mo completion bash|zsh|fish' and add the output to your shell's startup file.", if shell.is_empty() { "unknown" } else { &shell }),
            1,
        ));
    }
    let home = invoking_user_home().unwrap_or_else(home_directory);
    if args.has("--dry-run") {
        let file = shell_cmd::completion_file(&shell, &home);
        if shell_cmd::completion_installed(&shell, &home) {
            println!("Completion is already on in {}.", file.display());
        } else {
            println!("Would add {} completion to {}", shell, file.display());
        }
        return Ok(0);
    }
    let change = shell_cmd::add_completion(&shell, &home).map_err(|message| CliError::new(message, 1))?;
    tui::say(if change.changed { Tone::Success } else { Tone::Dim }, &change.message, &[]);
    Ok(0)
}

fn touchid_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let runner = auth::system_runner();
    let paths = match std::env::var_os("MACLEAN_PAM_DIR") {
        Some(directory) => auth::PamPaths::in_directory(Path::new(&directory)),
        None => auth::PamPaths::system(),
    };
    let supported = auth::hardware_supports_touch_id(runner.as_ref());
    let privileged = if unsafe { libc::geteuid() } == 0 {
        auth::Privileged::direct(runner.as_ref())
    } else {
        auth::Privileged::sudo(runner.as_ref())
    };
    let touchid = auth::TouchId {
        paths,
        privileged: &privileged,
        supported,
    };
    let status = touchid.status();
    let json = args.has("--json");

    let direction = match args.positionals.first().map(|value| value.as_str()) {
        Some("status") | None => {
            if json {
                print_json(&serde_json::json!({
                    "command": "touchid",
                    "action": "status",
                    "supported": status.supported,
                    "enabled": status.enabled_in_sudo_local || status.enabled_in_sudo,
                    "enabled_in_sudo_local": status.enabled_in_sudo_local,
                    "enabled_in_sudo": status.enabled_in_sudo,
                    "sudo_local_exists": status.sudo_local_exists,
                    "sudo_local": touchid.paths.sudo_local.to_string_lossy(),
                    "sudo": touchid.paths.sudo.to_string_lossy(),
                    "read_only": true,
                }))?;
            } else {
                print_touchid_status(&status);
            }
            return Ok(0);
        }
        Some("enable") => auth::Direction::Enable,
        Some("disable") => auth::Direction::Disable,
        Some(other) => {
            return Err(CliError::new(
                format!("unknown touchid command '{}'. Use status, enable or disable.", other),
                2,
            ))
        }
    };
    let action = match direction {
        auth::Direction::Enable => "enable",
        auth::Direction::Disable => "disable",
    };

    let plan = touchid.plan(direction);
    if plan.already_in_state() {
        if json {
            print_json(&serde_json::json!({
                "command": "touchid",
                "action": action,
                "supported": status.supported,
                "already_in_state": true,
                "dry_run": !args.has("--yes") || args.has("--dry-run"),
                "applied": false,
                "path": plan.path.to_string_lossy(),
                "line": plan.line,
                "backup": plan.backup.as_ref().map(|path| path.to_string_lossy().into_owned()),
            }))?;
        } else {
            match direction {
                auth::Direction::Enable => {
                    println!(
                        "{}",
                        color("1;32", "Touch ID is already enabled for sudo. Nothing to change.")
                    );
                }
                auth::Direction::Disable => {
                    println!(
                        "{}",
                        color("1;32", "Touch ID is not enabled for sudo. Nothing to change.")
                    );
                }
            }
        }
        return Ok(0);
    }

    if json {
        if args.has("--dry-run") || !args.has("--yes") {
            print_json(&serde_json::json!({
                "command": "touchid",
                "action": action,
                "supported": status.supported,
                "already_in_state": false,
                "dry_run": true,
                "applied": false,
                "path": plan.path.to_string_lossy(),
                "line": plan.line,
                "backup": plan.backup.as_ref().map(|path| path.to_string_lossy().into_owned()),
            }))?;
            return Ok(0);
        }
        return match touchid.apply(&plan) {
            Ok(applied) => {
                print_json(&serde_json::json!({
                    "command": "touchid",
                    "action": action,
                    "supported": status.supported,
                    "already_in_state": false,
                    "dry_run": false,
                    "applied": true,
                    "path": applied.path.to_string_lossy(),
                    "line": plan.line,
                    "backup": applied.backup.as_ref().map(|path| path.to_string_lossy().into_owned()),
                }))?;
                Ok(0)
            }
            Err(error) => Err(CliError::new(error, 1)),
        };
    }

    let verb = match direction {
        auth::Direction::Enable => "add",
        auth::Direction::Disable => "remove",
    };
    println!(
        "{} {}",
        color("1;36", "Touch ID for sudo"),
        color("2", &format!("— will {} this line:", verb))
    );
    println!("  {}", color("1", &plan.line));
    println!(
        "  {} {}",
        color("2", "file:"),
        plan.path.to_string_lossy()
    );
    if let Some(backup) = &plan.backup {
        println!("  {} {}", color("2", "backup:"), backup.to_string_lossy());
    }
    println!(
        "{}",
        color("2", "Only /etc/pam.d/sudo_local is edited; /etc/pam.d/sudo is never touched.")
    );

    if args.has("--dry-run") {
        println!("{}", color("2", "Dry run: nothing was written."));
        return Ok(0);
    }

    if !args.has("--yes") {
        if !tui::stdin_is_tty() {
            return Err(CliError::new(
                "confirmation required: re-run with --yes to apply this change",
                2,
            ));
        }
        print!("Apply this change? [y/N] ");
        let _ = std::io::stdout().flush();
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|error| CliError::new(error.to_string(), 1))?;
        if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
            println!("Cancelled. Nothing was changed.");
            return Ok(0);
        }
    }

    match touchid.apply(&plan) {
        Ok(applied) => {
            if let Some(backup) = &applied.backup {
                println!("{}", color("2", &format!("Backup: {}", backup.to_string_lossy())));
            }
            println!(
                "{}",
                color(
                    "1;32",
                    &format!("Updated {}. Try `sudo ls` to test it.", applied.path.to_string_lossy())
                )
            );
            Ok(0)
        }
        Err(error) => Err(CliError::new(error, 1)),
    }
}

fn print_touchid_status(status: &auth::TouchIdStatus) {
    let (tone, state, lines): (Tone, &str, Vec<String>) = if !status.supported {
        (Tone::Warning, "not available", vec!["This Mac does not report a Touch ID sensor.".to_string()])
    } else if status.enabled_in_sudo_local {
        (
            Tone::Success,
            "on",
            vec![
                "Set in /etc/pam.d/sudo_local, which macOS updates leave alone.".to_string(),
                format!("{}  {}", color("1", "maclean touchid disable"), color("2", "turns it off")),
            ],
        )
    } else if status.enabled_in_sudo {
        (
            Tone::Success,
            "on",
            vec![
                "Set in /etc/pam.d/sudo, which a macOS update can reset.".to_string(),
                format!("{}  {}", color("1", "maclean touchid enable"), color("2", "moves it to sudo_local, which updates keep")),
            ],
        )
    } else {
        (
            Tone::Warning,
            "off",
            vec![
                "sudo asks for your password every time.".to_string(),
                format!("{}  {}", color("1", "maclean touchid enable"), color("2", "lets a fingerprint answer sudo instead")),
            ],
        )
    };
    tui::say(tone, &format!("{} {}", color("1", "Touch ID for sudo"), tui::tone(tone, &format!("· {}", state))), &lines);
}

fn invoked_name() -> String {
    std::env::args()
        .next()
        .map(|value| {
            Path::new(&value)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "maclean".to_string())
        })
        .unwrap_or_else(|| "maclean".to_string())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OptimizeTask {
    id: String,
    title: String,
    detail: String,
    available: bool,
}

fn optimize_tasks() -> Vec<OptimizeTask> {
    [
        ("network_cache_refresh", "Network Cache Refresh", "Flush the DNS cache"),
        (
            "saved_state_cleanup",
            "App State Cleanup",
            "Removed saved application states appear in the clean scan",
        ),
        (
            "login_items_audit",
            "Login Items",
            "Report broken startup items",
        ),
        (
            "launch_agents_cleanup",
            "Launch Agents Cleanup",
            "Report launch agents whose program no longer exists",
        ),
        (
            "local_snapshots",
            "Local Snapshots",
            "List local Time Machine snapshots",
        ),
        (
            "disk_verify",
            "Disk Verify",
            if performance::disk_verify_enabled() {
                "Check the startup volume with diskutil"
            } else {
                "Off; set MOLE_ENABLE_DISK_VERIFY=1 to check the startup volume"
            },
        ),
    ]
    .into_iter()
    .map(|(id, title, detail)| OptimizeTask {
        id: id.to_string(),
        title: title.to_string(),
        detail: detail.to_string(),
        available: id != "disk_verify" || performance::disk_verify_enabled(),
    })
    .collect()
}

/// Runs the opt-in disk check when optimize applies, unless the optimize
/// whitelist names it.
fn run_disk_verify(args: &ParsedArgs, whitelist: &config::Whitelist) -> Option<performance::DiskVerify> {
    let applying = args.has("--apply") && args.has("--yes") && !args.has("--dry-run");
    let skipped = whitelist.patterns.iter().any(|pattern| pattern == "disk_verify");
    if !(applying && performance::disk_verify_enabled()) || skipped {
        return None;
    }
    Some(performance::verify_startup_volume())
}

fn optimize_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let Some(whitelist) = whitelist_for(args, config::Mode::Optimize, &home)? else {
        return Ok(0);
    };

    if args.has("--flush-dns") {
        return flush_dns_command(args);
    }

    let tasks = optimize_tasks();
    let disk_check = run_disk_verify(args, &whitelist);
    let startup = performance::startup_items(&home, false);
    let broken: Vec<&performance::StartupItem> = startup.iter().filter(|item| item.broken).collect();
    let snapshots = performance::local_snapshots();
    let memory = performance::memory();

    if args.has("--json") {
        print_json(&serde_json::json!({
            "dryRun": !args.has("--apply"),
            "whitelist": whitelist.patterns,
            "tasks": tasks,
            "brokenStartupItems": broken,
            "localSnapshots": snapshots,
            "memory": memory,
            "diskVerify": disk_check,
        }))?;
        return Ok(0);
    }

    let lines: Vec<String> = tasks
        .iter()
        .map(|task| format!("{} {}  {}", if task.available { color("32", "●") } else { color("2", "○") }, pad_right(&task.title, 24), color("2", &task.detail)))
        .collect();
    tui::say(
        Tone::Accent,
        &format!(
            "{} {}",
            color("1", "Optimize"),
            color(
                "2",
                if args.has("--apply") {
                    "· maintenance tasks"
                } else if mole_compat::entered_as_mole() {
                    "· dry run, nothing is changed"
                } else {
                    "· preview (nothing is changed without --apply --yes)"
                }
            )
        ),
        &lines,
    );
    println!();

    let mut lines: Vec<String> = broken
        .iter()
        .take(20)
        .map(|item| format!("{} {}  {}", color("33", "!"), item.label, color("2", &item.path)))
        .collect();
    if broken.is_empty() {
        lines.push(color("2", "none broken"));
    }
    tui::say(
        if broken.is_empty() { Tone::Success } else { Tone::Warning },
        &format!("{} {}", color("1", "Login items"), color("2", &format!("· {} broken of {}", broken.len(), startup.len()))),
        &lines,
    );
    println!();

    let mut lines: Vec<String> = snapshots.iter().take(10).cloned().collect();
    if snapshots.is_empty() {
        lines.push(color("2", "none"));
    }
    tui::say(
        Tone::Accent,
        &format!("{} {}", color("1", "Local snapshots"), color("2", &format!("· {}", snapshots.len()))),
        &lines,
    );

    if let Some(memory) = &memory {
        println!();
        tui::say(
            Tone::Info,
            &format!(
                "{} {}",
                color("1", "Memory"),
                color(
                    "2",
                    &format!(
                        "· {} total · {} free · {} wired · {} compressed",
                        human_memory(memory.total_bytes as i64),
                        human_memory(memory.free_bytes as i64),
                        human_memory(memory.wired_bytes as i64),
                        human_memory(memory.compressed_bytes as i64)
                    )
                )
            ),
            &[],
        );
    }

    if let Some(outcome) = &disk_check {
        println!();
        let (tone, text) = match outcome {
            performance::DiskVerify::Ok => (Tone::Success, "Disk filesystem verified OK".to_string()),
            performance::DiskVerify::Issues => (Tone::Warning, "Disk issues detected · run: sudo diskutil repairVolume /".to_string()),
            performance::DiskVerify::TimedOut => (Tone::Warning, "Disk verification timed out".to_string()),
            performance::DiskVerify::Failed { status } => (Tone::Warning, format!("Disk verification failed (exit={})", status)),
            performance::DiskVerify::Unrecognized => (Tone::Warning, "Disk verification result was not recognized".to_string()),
        };
        tui::say(tone, &format!("{} {}", color("1", "Disk verify"), color("2", &format!("· {}", text))), &[]);
    }

    println!();
    // `mo optimize` runs Mole's network cache refresh: as root it flushes
    // DNS now; otherwise it says how, rather than asking for a password.
    if mole_compat::entered_as_mole() && args.has("--apply") {
        if unsafe { libc::geteuid() } == 0 {
            return flush_dns_command(args);
        }
        println!("{}", tui::hint("Refresh the DNS cache too with: sudo mo optimize"));
        return Ok(0);
    }
    println!("{}", tui::hint("Flush DNS with: maclean optimize --flush-dns --yes"));
    Ok(0)
}

fn installer_roots(home: &Path) -> Vec<PathBuf> {
    [
        home.join("Downloads"),
        home.join("Desktop"),
        home.join("Documents"),
        home.join("Public"),
        home.join("Library/Downloads"),
        PathBuf::from("/Users/Shared"),
        PathBuf::from("/Users/Shared/Downloads"),
        home.join("Library/Caches/Homebrew"),
        home.join("Library/Mobile Documents/com~apple~CloudDocs/Downloads"),
        home.join("Library/Containers/com.apple.mail/Data/Library/Mail Downloads"),
        home.join("Library/Application Support/Telegram Desktop"),
        home.join("Downloads/Telegram Desktop"),
    ]
    .into_iter()
    .filter(|path| path.is_dir())
    .collect()
}

fn installer_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let Some(whitelist) = whitelist_for(args, config::Mode::Clean, &home)? else {
        return Ok(0);
    };
    let min_bytes = parse_min_bytes(args)?;
    let older_than = args
        .last_value("--older-than")
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    let roots = match args.values.get("--path") {
        Some(paths) => paths.iter().map(|raw| PathBuf::from(rules::expand_tilde(raw))).collect(),
        None => installer_roots(&home),
    };
    let artifacts = config::filter_artifacts(
        disk_images::scan_extensions(
            &home,
            Some(roots),
            older_than.max(0),
            min_bytes,
            &disk_images::INSTALLER_EXTENSIONS,
            "Installer file",
        ),
        &whitelist,
    );
    let run = run_artifacts(&artifacts, args, &home)?;

    if args.has("--json") {
        print_json(&artifact_payload("Installer files", &artifacts, &run))?;
    } else {
        print_artifact_run("Installer files", &artifacts, &run, &home);
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

/// `clean --path <dir>`: junk inside folders, as a dry run unless
/// `clean --external /Volumes/<disk>`, as in Mole: Finder metadata
/// (`.DS_Store`, `._` AppleDouble files) on one mounted external disk. The
/// disk's own folders (.Trashes, .Spotlight-V100, .fseventsd) are not entered.
fn external_clean_command(args: &ParsedArgs, raw: &str) -> Result<i32, CliError> {
    let volume = external_volume(raw).map_err(|message| CliError::new(message, 1))?;
    let home = home_directory();
    let Some(whitelist) = whitelist_for(args, config::Mode::Clean, &home)? else {
        return Ok(0);
    };
    let report = folder_junk::scan(&volume, None);
    let artifacts: Vec<Artifact> = report
        .artifacts
        .into_iter()
        .filter(|artifact| artifact.group == "Finder metadata")
        .map(|mut artifact| {
            // Not in a repository the scan could check: safe to pick.
            artifact.autoselect = true;
            artifact.risk = maclean_core::models::Risk::Safe;
            artifact
        })
        .collect();
    let artifacts = config::filter_artifacts(artifacts, &whitelist);
    let run = run_artifacts(&artifacts, args, &home)?;
    let title = format!("External disk {}", volume.display());
    if args.has("--json") {
        print_json(&artifact_payload(&title, &artifacts, &run))?;
    } else {
        print_artifact_run(&title, &artifacts, &run, &home);
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

/// Mole's checks for `--external`: an absolute path straight under
/// /Volumes, not a link, not /Volumes itself, and a disk that is not the
/// internal one.
fn external_volume(raw: &str) -> Result<PathBuf, String> {
    let root = std::env::var("MOLE_EXTERNAL_VOLUMES_ROOT").unwrap_or_else(|_| "/Volumes".to_string());
    let root = PathBuf::from(root.trim_end_matches('/'));
    let resolved_root = std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
    if raw.is_empty() {
        return Err("Missing external volume path".to_string());
    }
    let target = PathBuf::from(raw);
    if !target.is_absolute() {
        return Err(format!("External volume path must be absolute: {}", raw));
    }
    if target == root || target == resolved_root {
        return Err(format!("Refusing to clean the volumes root directly: {}", resolved_root.display()));
    }
    if std::fs::symlink_metadata(&target).map(|metadata| metadata.file_type().is_symlink()).unwrap_or(false) {
        return Err(format!("Refusing to clean symlinked volume path: {}", raw));
    }
    let resolved = std::fs::canonicalize(&target).map_err(|_| format!("External volume path does not exist: {}", raw))?;
    let Ok(relative) = resolved.strip_prefix(&resolved_root) else {
        return Err(format!("External volume path must be under {}: {}", resolved_root.display(), resolved.display()));
    };
    if relative.components().count() != 1 {
        return Err(format!("External cleanup only supports mounted paths directly under {}: {}", resolved_root.display(), resolved.display()));
    }
    if std::env::var_os("MOLE_EXTERNAL_VOLUMES_ROOT").is_none() {
        let info = maclean_core::process_runner::run(
            "/usr/sbin/diskutil",
            &["info".to_string(), "-plist".to_string(), resolved.to_string_lossy().into_owned()],
            maclean_core::timeouts::quick_detect(std::time::Duration::from_secs(2)),
        );
        if info.status != 0 {
            return Err(format!("Could not read disk information for {}", resolved.display()));
        }
        let internal = info.stdout.split("<key>Internal</key>").nth(1).map_or(false, |rest| rest.trim_start().starts_with("<true/>"));
        if internal {
            return Err(format!("Refusing to clean an internal volume: {}", resolved.display()));
        }
    }
    Ok(resolved)
}

/// `--apply --yes`; safe items only unless `--include-caution`.
fn folder_junk_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let Some(whitelist) = whitelist_for(args, config::Mode::Clean, &home)? else {
        return Ok(0);
    };
    let git = project_artifacts::GitProbe::executable();
    let mut artifacts = Vec::new();
    for raw in args.values.get("--path").into_iter().flatten() {
        let folder = PathBuf::from(rules::expand_tilde(raw));
        if !folder.is_dir() {
            return Err(CliError::new(format!("{} is not a folder", raw), 2));
        }
        if interactive::folder_scope(&folder, &home).is_none() {
            return Err(CliError::new(
                format!("{} is not a folder MacLean cleans inside: pick one in your home folder or on an external disk, outside ~/Library", raw),
                2,
            ));
        }
        artifacts.extend(folder_junk::scan(&folder, git.as_deref()).artifacts);
    }
    let artifacts = config::filter_artifacts(artifacts, &whitelist);
    let run = run_artifacts(&artifacts, args, &home)?;
    if args.has("--json") {
        print_json(&artifact_payload("Folder junk", &artifacts, &run))?;
    } else {
        print_artifact_run("Folder junk", &artifacts, &run, &home);
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

fn host_architecture() -> String {
    let mut info: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut info) } != 0 {
        return std::env::consts::ARCH.to_string();
    }
    let machine: String = info
        .machine
        .iter()
        .take_while(|character| **character != 0)
        .map(|character| *character as u8 as char)
        .collect();
    machine
}

fn slim_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes", 2));
    }
    let architecture = "x86_64";
    let host = host_architecture();
    if host != "arm64" {
        if args.has("--json") {
            print_json(&serde_json::json!({
                "architecture": architecture,
                "host": host,
                "planned": [],
                "thinned": [],
                "failed": ["only Apple silicon Macs can drop the Intel code"],
            }))?;
        } else {
            println!(
                "{}",
                color(
                    "33",
                    "slim removes the Intel code from universal apps; it only applies on Apple silicon."
                )
            );
            println!("{}", color("2", &format!("This Mac reports {}.", host)));
        }
        return Ok(0);
    }

    let report = protected_stores::scan(&protected_stores::ProtectedStoreScanOptions {
        home: home.clone(),
        ..protected_stores::ProtectedStoreScanOptions::default()
    });
    let result = universal_thinner::thin(
        &report,
        architecture,
        apply,
        !args.has("--no-resign"),
        &universal_thinner::default_backup_root(),
    );
    if args.has("--json") {
        print_json(&result)?;
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    println!(
        "{} {}",
        color("1;36", "Universal binaries"),
        color(
            "2",
            &format!(
                "— {} planned, {} thinned",
                result.planned.len(),
                result.thinned.len()
            )
        )
    );
    if !apply {
        for path in result.planned.iter().take(30) {
            println!("  {}", abbreviated(path, &home));
        }
        println!();
        if !mole_mode::asking() {
            let rerun = if mole_compat::entered_as_mole() {
                "Dry run: nothing was changed. Run it again without --dry-run to thin them."
            } else {
                "Dry run: nothing was changed. Re-run with --apply --yes to thin them."
            };
            println!("{}", color("2", rerun));
        }
    } else {
        for path in result.thinned.iter().take(30) {
            println!("  {}", abbreviated(path, &home));
        }
        if !result.backups.is_empty() {
            println!(
                "  {}",
                color(
                    "2",
                    &format!("Backups: {}", universal_thinner::default_backup_root().to_string_lossy())
                )
            );
        }
    }
    if !result.skipped.is_empty() {
        let apps: HashSet<&str> = result
            .skipped
            .iter()
            .map(|item| item.path.split("/Contents/").next().unwrap_or(&item.path))
            .collect();
        println!(
            "  {}",
            color("2", &format!("Left alone: {} that cannot run re-signed (App Store, Apple or developer-signed).", tui::amount(apps.len(), "app")))
        );
    }
    for failure in result.failed.iter().take(10) {
        println!("  {} {} — {}", color("31", "failed:"), failure.path, failure.reason);
    }
    Ok(if result.failed.is_empty() { 0 } else { 1 })
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
struct ListedApp {
    name: String,
    bundle_id: String,
    source: String,
    uninstall_name: String,
    path: String,
    size: String,
}

fn uninstall_list_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let apps = uninstaller::apps(&home);
    let mut listed: Vec<ListedApp> = apps
        .iter()
        .map(|app| ListedApp {
            name: app.name.clone(),
            bundle_id: app.bundle_id.clone().unwrap_or_default(),
            source: "App".to_string(),
            uninstall_name: app.name.clone(),
            path: app.path.clone(),
            size: human_bytes(app.bytes),
        })
        .collect();
    listed.sort_by_key(|app| app.name.to_lowercase());

    // Mole switches to JSON when stdout is a pipe.
    if args.has("--json") || !stdout_is_tty() {
        print_json(&listed)?;
        return Ok(0);
    }

    if listed.is_empty() {
        println!("No applications found.");
        return Ok(0);
    }

    println!(
        "{} {}",
        color("1;36", "Applications"),
        color("2", &format!("— {}", listed.len()))
    );
    println!(
        "  {} {} {} {}",
        pad_right("NAME", 36),
        pad_right("BUNDLE ID", 30),
        pad_right("UNINSTALL NAME", 30),
        pad_right("SIZE", 8)
    );
    for app in &listed {
        println!(
            "  {} {} {} {}",
            pad_right(&truncate(&app.name, 34), 36),
            pad_right(&truncate(&app.bundle_id, 28), 30),
            pad_right(&truncate(&app.uninstall_name, 28), 30),
            pad_right(&app.size, 8)
        );
    }
    println!();
    println!(
        "{}",
        color(
            "2",
            &format!(
                "{} application(s)  |  Remove with: {} uninstall <UNINSTALL NAME>",
                listed.len(),
                invoked_name()
            )
        )
    );
    Ok(0)
}

fn truncate(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count <= width {
        return text.to_string();
    }
    text.chars().take(width.saturating_sub(1)).collect::<String>() + "…"
}

fn purge_paths_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let paths = config::ConfigPaths::from_environment();
    let file = config::purge_paths_override().unwrap_or_else(|| paths.purge_paths());
    if args.has("--reset-paths") {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(CliError::new(format!("{}: {}", file.display(), error), 1)),
        }
    }
    let add = args.values.get("--add-path").cloned().unwrap_or_default();
    let remove = args.values.get("--remove-path").cloned().unwrap_or_default();
    if !add.is_empty() || !remove.is_empty() {
        config::edit_purge_paths(&file, &home, &add, &remove).map_err(|error| CliError::new(error, 1))?;
    }
    let purge = config::PurgePaths::load(&paths, &home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    let defaults = config::default_purge_roots(&home);
    // ~/Projects and ~/projects are one folder on a case-insensitive disk:
    // list it once, as the scan searches it once.
    let mut seen = std::collections::HashSet::new();
    let roots: Vec<PathBuf> = purge
        .roots(&defaults)
        .into_iter()
        .filter(|path| match std::fs::metadata(path) {
            Ok(metadata) => seen.insert((std::os::unix::fs::MetadataExt::dev(&metadata), std::os::unix::fs::MetadataExt::ino(&metadata))),
            Err(_) => true,
        })
        .collect();

    if args.has("--json") {
        print_json(&serde_json::json!({
            "config": config::purge_paths_override().unwrap_or_else(|| paths.purge_paths()),
            "custom": purge.from_config,
            "paths": roots.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<String>>(),
            "defaults": defaults.iter().map(|path| path.to_string_lossy().into_owned()).collect::<Vec<String>>(),
        }))?;
        return Ok(0);
    }

    println!(
        "{} {}",
        color("1;36", "Purge paths"),
        color("2", &paths.purge_paths().to_string_lossy())
    );
    println!();
    println!("{}", color("1", "Current scan paths:"));
    for path in &roots {
        let is_dir = path.is_dir();
        let mark = if is_dir {
            color("32", "●")
        } else {
            color("2", "○")
        };
        let note = if is_dir { "" } else { " (not found)" };
        println!(
            "  {} {}{}",
            mark,
            abbreviated(&path.to_string_lossy(), &home),
            color("2", note)
        );
    }
    println!();
    println!(
        "{}",
        color(
            "2",
            if purge.from_config {
                "Using custom paths from the config file."
            } else {
                "Using default paths; edit the config file to change them."
            }
        )
    );
    // `mo purge --paths` on a terminal opens the file, as Mole does.
    let edited = !add.is_empty() || !remove.is_empty() || args.has("--reset-paths");
    if mole_compat::entered_as_mole() && !edited && tui::stdin_is_tty() && tui::stdout_is_tty() {
        return edit_purge_paths_file(&file, &home);
    }
    Ok(0)
}

/// Opens the purge paths file in $EDITOR ($VISUAL, then vim), writing the
/// default folders into it first when it does not exist yet.
fn edit_purge_paths_file(file: &Path, home: &Path) -> Result<i32, CliError> {
    if !file.exists() {
        config::edit_purge_paths(file, home, &[], &[]).map_err(|error| CliError::new(error, 1))?;
    }
    let editor = std::env::var("EDITOR")
        .or_else(|_| std::env::var("VISUAL"))
        .ok()
        .filter(|editor| !editor.trim().is_empty())
        .unwrap_or_else(|| "vim".to_string());
    println!();
    println!("Opening in {}…", editor);
    println!("{}", color("2", "Save and exit to apply changes. Leave it empty to use the defaults."));
    // The editor may carry arguments ("code -w"); the file is passed as data.
    let status = std::process::Command::new("/bin/bash")
        .args(["-c", &format!("{} \"$@\"", editor), "mole-editor"])
        .arg(file)
        .status()
        .map_err(|error| CliError::new(format!("could not open {}: {}", editor, error), 1))?;
    if !status.success() {
        return Ok(status.code().unwrap_or(1));
    }
    tui::say(Tone::Success, "Configuration updated", &["Run mo purge to clean with the new paths.".to_string()]);
    Ok(0)
}

/// The one-line-per-command overview at the top of the help.
fn command_overview() -> String {
    let width = completion::COMMANDS.iter().map(|(name, _)| name.len()).max().unwrap_or(10) + 2;
    completion::COMMANDS
        .iter()
        .map(|(name, summary)| format!("  {:<width$}{}", name, summary, width = width))
        .collect::<Vec<_>>()
        .join("\n")
}

fn help_text() -> String {
    format!(
        "maclean {} — a safe, open-source macOS cleaner

Usage: maclean [command] [options]

  With no command on a terminal, opens the interactive menu. Nothing is
  removed without --apply --yes (or a confirmation in the menu), and removed
  items are deleted unless MacLean's Settings say Move to Trash; --to-trash
  and --permanent choose for one run.

COMMANDS
{}

USAGE
  maclean scan  [--category <list>] [--min-size <MB>] [--json] [--verbose | --trace]
  maclean leftovers [--json]
  maclean clean [--apply --yes] [--permanent] [--include-caution]
                [--category <list>] [--min-size <MB>] [--json]
  maclean clean --path <dir>... [--apply --yes] [--include-caution] [--json]
  maclean clean --external /Volumes/<disk> [--apply --yes] [--json]
  maclean uninstall <app> [--apply --yes] [--permanent] [--include-caution]
                    [--with-data | --keep-data] [--json]
  maclean restore-items --apply --yes [--json]
  maclean privacy [--apply --yes] [--permanent] [--include-caution] [--force] [--json]
  maclean performance [--json] [--flush-dns --yes]
                      [--remove <plist> --yes [--permanent]]
  maclean duplicates [--path <dir>]... [--min-size <MB>] [--similar-images]
                     [--include-caution] [--apply --yes] [--permanent] [--json]
  maclean lens [path] [--mode fast|full | --fast | --full]
               [--depth <n>] [--top <n>] [--json]
               [--no-cache] [--cache-dir <dir>] [--clear-cache] [--verify-cache]
  maclean mail [--trash] [--apply --yes] [--permanent] [--include-caution] [--force] [--json]
  maclean permissions [--json]
  maclean permissions --reset <service> --bundle <bundle> --apply --yes [--json]
  maclean photos [--similar] [--library <photoslibrary>]... [--apply --yes] [--permanent] [--json]
  maclean system [--no-apps] [--json]
  maclean system --apply --yes --permanent [--include <kind>]... [--json]
  maclean system --thin <arch> [--no-resign] [--apply --yes] [--json]
  maclean system --translations [--keep <lang>]... [--app <path>]... [--apply --yes] [--json]
  maclean system --translations --restore [--moves-file <path>] --apply --yes [--json]
  maclean deep [--no-permissions] [--no-photos] [--no-mail] [--no-system] [--no-document-versions] [--json]
  maclean documentversions [--apply --yes] [--json]
  maclean diskimages [--min-size <MB>] [--older-than <days>]
                     [--apply --yes] [--permanent] [--include-caution] [--json]
  maclean purge [--path <dir>]... [--recent-days <n>] [--min-size <MB>]
                [--apply --yes] [--permanent] [--include-caution] [--json]
  maclean cloud [--min-size <MB>] [--json]
  maclean updates [--json]
  maclean protection [--profile fast|default|smart|protected|protected-dirs|paranoid]
                     [--path <dir>]... [--yara-rules <file|dir>]
                     [--bundled-rules | --no-bundled-rules]
                     [--clamav [--clamav-db <dir>]] [--corpus <sqlite|url> [--corpus-refresh]]
                     [--corpus-yara | --no-corpus-yara] [--json]
  maclean apps  [--unused-days <n>] [--json]
  maclean brew  [--installed | --outdated | --search <q> | --info <name> | --services | --taps] [--json]
  maclean brew  --install <name> [--cask] | --uninstall <name> [--cask] [--zap]
                | --upgrade <name> [--cask] | --upgrade-all
                --apply --yes [--json]
  maclean brew  --service-start <name> | --service-stop <name>
                | --tap-add <name> | --tap-remove <name> --apply --yes [--json]
  maclean brew  --cleanup | --update --apply --yes [--json]
  maclean brew  --doctor [--json]
  maclean pkg  [--list | --files <id> | --forget <id> --apply --yes] [--json]
  maclean app-updates [--json]
  maclean quarantine <path> [--reason <text>] [--json]
  maclean rules [--json]

MOLE-COMPATIBLE
  maclean optimize [--dry-run] [--whitelist] [--flush-dns --yes] [--json]
  maclean analyze [path] [--json]                (alias of lens; analyse too)
  lens modes: full (default, exact, uses the repeat cache) and fast
  (Spotlight preview, approximate and labelled; falls back to full).
  maclean status [--json] [--watch [--interval <1s|seconds>] [--count <n>]]
                 [--proc-cpu-threshold <n>] [--proc-cpu-window <5m>] [--proc-cpu-alerts=false]
  maclean history [--json] [--limit <n>]
  maclean purge [--paths] [--include-empty] [--dry-run] [--yes] [--json]
  maclean purge --paths [--add-path <dir>]... [--remove-path <dir>]... [--reset-paths] [--json]
  maclean installer [--path <dir>]... [--dry-run] [--apply --yes] [--json]
  maclean slim [--dry-run] [--apply --yes] [--no-resign] [--json]
  maclean touchid [status|enable|disable] [--dry-run] [--yes] [--json]
  maclean completion bash|zsh|fish [--json]
  maclean shell [--link [--dir <dir>] | --unlink | --completion [shell] | --remove-completion [shell]] [--apply --yes] [--json]
  maclean dev [--tool <id>] [--json] | maclean dev --clean [--apply --yes] [--json]
  maclean swap [--json] | maclean swap --quit <name|pid>... [--force] --yes [--json]
  maclean uninstall --list [--json]
  maclean update [--force|-f] [--nightly] [--dry-run] [--json]
  maclean remove [--dry-run] [--keep-data] [--json]

  Running `maclean` with no arguments on a terminal opens the interactive
  menu. Colour is off for pipes and when NO_COLOR is set. --dry-run always
  wins over --apply. --whitelist opens a checklist on a terminal.
  update and remove run the published installer; with --json they only
  report. Mole's settings are read: whitelist, whitelist_optimize,
  purge_paths and status_prefs under ~/.config/mole ($MOLE_CONFIG_DIR), and
  MOLE_DRY_RUN, MOLE_DELETE_MODE, MO_DEBUG, MO_NO_OPLOG, MO_ANALYZE_PATH,
  OPERATIONS_LOG_FILE, MOLE_DELETE_LOG, MOLE_TIMEOUT_*_SEC,
  MOLE_CLOUD_OFFICE_SECTION_BUDGET_SEC and MOLE_ENABLE_DISK_VERIFY.
  Run as `mo` or `mole`, commands act the way Mole's do (see `mo help`).

  maclean help [--json]
  maclean version [--json]

CATEGORIES
  system   User/system/sandbox caches, logs, crash reports, saved state, mail downloads
  dev      Xcode DerivedData, archives, DeviceSupport, SwiftPM/npm/Homebrew caches
  browser  Chrome, Firefox, Safari, Edge, Brave and Arc caches
  ai       Ollama/Hugging Face/PyTorch/Whisper/LM Studio models, Cursor/Claude/ChatGPT caches
  updates  Software Update/Sparkle caches and downloaded system updates
  trash    ~/.Trash and mounted volume Trash bins
  large    Files above 500 MB in Downloads, Desktop, Documents and Movies

PURGE
  Finds node_modules, Cargo target, SwiftPM .build, .next, Pods, Gradle and other
  rebuildable project folders under ~/Projects, ~/Developer, ~/Code, ~/GitHub,
  ~/Desktop, ~/Documents and similar (or --path). Folders with Git-tracked files and
  nested repositories are never listed. Projects active in the last --recent-days
  (default 7) and folders Git doesn't ignore need --include-caution.

SAFETY
  scan never modifies anything.
  clean is a dry run unless --apply --yes is passed.
  Items are deleted by default. Choose Move to Trash in MacLean's Settings
  (or: defaults write xyz.nyora.maclean maclean.removal -string trash), or
  pass --to-trash for one run; --permanent always deletes.
  Trash contents are always deleted permanently.
  Symbolic links, protected system paths and unknown rules are refused.

EXAMPLES
  maclean scan
  maclean scan --category dev --min-size 50
  maclean clean
  maclean clean --apply --yes
  maclean clean --category system --apply --yes --permanent
  maclean purge --path ~/Projects
  maclean scan --json | jq '.items[0]'

SCOPES
  Run `maclean` with no arguments and press shift+tab to switch what the
  menu works on: this folder (purge, junk, analyze, large files and
  installers inside the folder you started in) → system (caches and logs
  only an administrator can remove; sudo asks once) → user (your home and
  apps).
  maclean --scope folder|user|system      open the menu in that scope
  maclean clean|purge|installer|analyze --scope folder|user|system
                             the same in scripts; folder is the current
                             folder or --path, system is clean --system
                             and analyze /
  In the Analyze browser, space marks items, d removes them (deleted, or
  moved to the Trash per Settings) and r maps the folder again.

ASSISTANTS (MCP)
  maclean mcp [--read-only]
  Serves MacLean's scans and removals to AI assistants over the Model
  Context Protocol (stdio). Removals need confirm and follow the removal
  setting (deleted, or moved to the Trash);
  --read-only leaves them out. Setup: claude mcp add maclean -- maclean mcp
  See `maclean mcp --help`.",
        VERSION,
        command_overview()
    )
}

/// `--flush-dns --yes` for `optimize` and `performance`. Only root may
/// signal mDNSResponder, so as a user on a terminal the restart goes through
/// `sudo` (Touch ID when `maclean touchid enable` is on); elsewhere a failed
/// restart says to run the command with sudo. Exits 1 when it failed.
fn flush_dns_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if !args.has("--yes") {
        return Err(CliError::new("--flush-dns requires --yes", 2));
    }
    let json = args.has("--json");
    let mut output = performance::flush_dns();
    if output == performance::DNS_SKIPPED_FOR_VPN {
        if json {
            print_json(&serde_json::json!({ "output": output, "restarted": false, "skipped": true }))?;
        } else {
            tui::say(Tone::Warning, &output, &[]);
        }
        return Ok(0);
    }
    let mut restarted = output.contains("mDNSResponder restart exit 0");
    let root = unsafe { libc::geteuid() } == 0;
    let pid = performance::mdns_responder_pid();
    if let (false, false, false, true, true, Some(pid)) =
        (restarted, root, json, tui::stdin_is_tty(), std::io::stderr().is_terminal(), pid)
    {
        eprintln!("{}", tui::hint("Restarting mDNSResponder needs administrator rights; sudo will ask."));
        let status = std::process::Command::new("/usr/bin/sudo")
            .args(["/bin/kill", "-HUP", &pid.to_string()])
            .status();
        let code = status.as_ref().ok().and_then(|status| status.code()).unwrap_or(-1);
        output.push_str(&format!("\nmDNSResponder restart with sudo exit {}", code));
        restarted = code == 0;
    }
    if restarted {
        if let Ok(mut session) =
            history::Session::start(&history::LogPaths::from_environment(), "optimize", false, Date::now())
        {
            session.log(
                history::Action::Rebuilt,
                "/System/Library/Displays/Contents/Resources/DNS cache",
                "flush-dns",
                0,
                Date::now(),
            );
            let _ = session.finish(Date::now());
        }
    }
    if json {
        print_json(&serde_json::json!({ "output": output, "restarted": restarted }))?;
    } else {
        println!("{}", output);
        if !restarted && !root {
            eprintln!("{}", tui::hint("Run it as administrator: sudo maclean optimize --flush-dns --yes"));
        }
    }
    Ok(if restarted { 0 } else { 1 })
}

fn print_help() {
    println!("{}", styled_help(&help_text()));
}

/// The home of the user who ran `sudo`, when running as root through it.
fn invoking_user_home() -> Option<PathBuf> {
    if unsafe { libc::geteuid() } != 0 {
        return None;
    }
    let uid: libc::uid_t = std::env::var("SUDO_UID").ok()?.parse().ok()?;
    let entry = unsafe { libc::getpwuid(uid) };
    if entry.is_null() {
        return None;
    }
    let dir = unsafe { std::ffi::CStr::from_ptr((*entry).pw_dir) };
    Some(PathBuf::from(dir.to_string_lossy().into_owned()))
}

/// How this run removes: `--to-trash` moves to the Trash, `--permanent`
/// deletes, and otherwise the saved preference decides (delete, unless
/// MacLean's Settings say Move to Trash).
fn removal_permanent(args: &ParsedArgs) -> bool {
    if args.has("--to-trash") {
        false
    } else if args.has("--permanent") {
        true
    } else {
        maclean_core::removal::preferred_permanent()
    }
}

fn home_directory() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn run(raw: &[String]) -> Result<i32, CliError> {
    let program = invoked_name();
    // The sudo pass of `mo clean` runs this binary by its real name.
    let mole_entry = mole_compat::is_mole_entry(Path::new(&program))
        || (auth::is_elevated_child() && std::env::var("MACLEAN_AS_MOLE").as_deref() == Ok("1"));
    mole_compat::set_entered_as_mole(mole_entry);
    if let Err(message) = maclean_core::removal::mole_delete_mode() {
        return Err(CliError::new(format!("Error: {}", message), 1));
    }
    let mut raw: Vec<String> = raw
        .iter()
        .map(|argument| match argument.as_str() {
            // Mole's -V, and the single-dash spelling its Go tools accept.
            "-V" => "--version".to_string(),
            "-json" | "-watch" | "-interval" | "-proc-cpu-window" | "-proc-cpu-alerts" | "-proc-cpu-threshold" => format!("-{}", argument),
            _ if argument.starts_with("-json=") || argument.starts_with("-interval=") || argument.starts_with("-proc-cpu-") => {
                format!("-{}", argument)
            }
            _ => argument.clone(),
        })
        .collect();
    raw.extend(mole_mode::environment_flags());
    let (arguments, forced_dry_run) = mole_compat::apply_dry_run_precedence(&raw);
    let mut args = apply_scope(ParsedArgs::parse(&arguments)?)?;
    let plan = if mole_entry && !args.has("--help") {
        mole_mode::adapt(&mut args, tui::stdin_is_tty() && tui::stdout_is_tty())?
    } else {
        mole_mode::Plan::default()
    };

    if args.has("--version") || args.command.as_deref() == Some("version") {
        if args.has("--json") {
            print_json(&serde_json::json!({
                "program": program,
                "version": VERSION,
                "os": std::env::consts::OS,
                "arch": std::env::consts::ARCH,
            }))?;
        } else {
            println!("{} {}", program, VERSION);
        }
        return Ok(0);
    }

    if let Some(command) = args.command.as_deref() {
        if command_help_requested(args.has("--help"), &args) {
            if let Some(text) = mole_compat::command_help(&program, command) {
                if args.has("--json") {
                    print_json(&serde_json::json!({
                        "program": program,
                        "command": command,
                        "help": text,
                    }))?;
                } else {
                    println!("{}", text);
                }
                return Ok(0);
            }
        }
    }

    // These commands print their own help.
    let own_help = matches!(
        args.command.as_deref(),
        Some("shell") | Some("mcp") | Some("dev") | Some("brew") | Some("pkg") | Some("app-updates")
    );
    if (args.has("--help") && !own_help) || args.command.as_deref() == Some("help") {
        let text = if mole_entry {
            mole_compat::help(&program, VERSION)
        } else {
            help_text()
        };
        if args.has("--json") {
            print_json(&serde_json::json!({
                "program": program,
                "version": VERSION,
                "help": text,
            }))?;
        } else {
            println!("{}", text);
        }
        return Ok(0);
    }

    // A bare `--json` with no command asks for the help catalog.
    if args.command.is_none() && args.has("--json") {
        let text = if mole_entry {
            mole_compat::help(&program, VERSION)
        } else {
            help_text()
        };
        print_json(&serde_json::json!({
            "program": program,
            "version": VERSION,
            "help": text,
        }))?;
        return Ok(0);
    }

    // No command: the interactive menu on a terminal, the help text otherwise.
    let only_scope = args.values.keys().all(|key| key == "--scope");
    if args.command.is_none() && args.flags.is_empty() && only_scope {
        if tui::stdin_is_tty() && tui::stdout_is_tty() {
            return interactive(&program, args.last_value("--scope"));
        }
        if mole_entry {
            println!("{}", styled_help(&mole_compat::help(&program, VERSION)));
        } else {
            print_help();
        }
        return Ok(0);
    }

    // An alias (`analyse`, `optimise`, `mo clean`) resolves to the real command.
    let mut resolved = args;
    if let Some(command) = resolved.command.clone() {
        if let Some(target) = mole_compat::resolve_alias(&command) {
            if target != command {
                resolved.command = Some(target.to_string());
            }
        }
    }
    let args = resolved;

    // `mo` opens a picker or asks first where Mole does.
    if plan.picker {
        match args.command.as_deref() {
            Some("purge") => return interactive_purge(None),
            Some("installer") => return interactive_installer(None),
            Some("uninstall") => return uninstall_interactive(),
            _ => {}
        }
    }
    if plan.confirm {
        return mole_confirm_then_run(&args);
    }

    let code = match args.command.as_deref() {
        Some("scan") => scan_command(&args)?,
        Some("clean") => clean_command(&args)?,
        Some("remove-items") => remove_items_command(&args)?,
        Some("restore-items") => restore_items_command(&args)?,
        Some("apps") => apps_command(&args)?,
        Some("rules") => rules_command(&args)?,
        Some("measure") => engine_cmd::measure(&args)?,
        Some("leftovers") => leftovers_command(&args)?,
        Some("uninstall") => {
            if args.has("--list") {
                uninstall_list_command(&args)?
            } else {
                uninstall_command(&args)?
            }
        }
        Some("privacy") => privacy_command(&args)?,
        Some("performance") | Some("optimize") => {
            if args.command.as_deref() == Some("optimize") {
                optimize_command(&args)?
            } else {
                performance_command(&args)?
            }
        }
        Some("swap") => swap_cmd::run(&args)?,
        Some("duplicates") => duplicates_command(&args)?,
        Some("lens") => lens_command(&args)?,
        Some("mail") => mail_command(&args)?,
        Some("permissions") => permissions_command(&args)?,
        Some("photos") => photos_command(&args)?,
        Some("system") => system_command(&args)?,
        Some("deep") => deep_command(&args)?,
        Some("documentversions") => document_versions_command(&args)?,
        Some("quarantine") => quarantine_command(&args)?,
        Some("diskimages") => disk_images_command(&args)?,
        Some("purge") => {
            if args.has("--paths") {
                purge_paths_command(&args)?
            } else {
                purge_command(&args)?
            }
        }
        Some("cloud") => cloud_command(&args)?,
        Some("updates") => updates_command(&args)?,
        Some("protection") => protection_command(&args)?,
        Some("brew") => brew_cmd::run(&args)?,
        Some("pkg") => pkg_cmd::run(&args)?,
        Some("dev") => dev_cmd::run(&args)?,
        Some("mcp") => mcp::run(&args)?,
        Some("app-updates") => app_updates_cmd::run(&args)?,
        Some("deep-clean") => engine_cmd::deep_clean(&args)?,
        Some("find") => engine_cmd::find(&args)?,
        Some("rescue") => engine_cmd::rescue(&args)?,
        Some("status") => status_command(&args)?,
        Some("history") => history_command(&args)?,
        Some("installer") => installer_command(&args)?,
        Some("slim") => slim_command(&args)?,
        Some("touchid") => touchid_command(&args)?,
        Some("completion") => completion_command(&args)?,
        Some("shell") => shell_cmd::run(&args, &invoking_user_home().unwrap_or_else(home_directory))?,
        Some("update") => self_cmd::update(&args)?,
        Some("remove") => self_cmd::remove(&args)?,
        Some(command) if mole_entry => return Err(mole_mode::unknown_command(command)),
        Some(command) => {
            return Err(CliError::new(
                format!("unknown command '{}'. Try `{} help`.", command, program),
                2,
            ))
        }
        None => 0,
    };

    // A forced preview must never be reported as an applied run.
    if forced_dry_run && args.has("--json") && code == 0 {
        return Ok(0);
    }
    if plan.system_clean_prompt && !args.has("--json") {
        let system = mole_system_clean()?;
        return Ok(code.max(system));
    }
    Ok(code)
}

/// After `mo clean` has cleaned the home folder: Mole's question before
/// system caches, then one sudo run for them. Space skips, Esc stops.
fn mole_system_clean() -> Result<i32, CliError> {
    let prompt = format!("{} System caches need sudo. {} continue, {} skip", tui::tone(Tone::Accent, "→"), tui::tone(Tone::Success, "Enter"), tui::tone(Tone::Dim, "Space"));
    let key = {
        let terminal = |error: std::io::Error| CliError::new(format!("terminal error: {}", error), 1);
        let mut live = tui::Live::enter().map_err(terminal)?;
        live.draw(&[prompt.clone()]).map_err(terminal)?;
        let key = tui::read_key().map_err(terminal);
        live.leave();
        key?
    };
    match key {
        tui::Key::Enter => {}
        tui::Key::Escape | tui::Key::Quit => return Ok(130),
        _ => {
            tui::say(Tone::Dim, "System caches skipped", &[]);
            return Ok(0);
        }
    }
    let executable = std::env::current_exe().map_err(|error| CliError::new(error.to_string(), 1))?;
    let home = home_directory();
    let status = std::process::Command::new("/usr/bin/sudo")
        .arg("--")
        .arg("/usr/bin/env")
        .arg(format!("HOME={}", home.to_string_lossy()))
        .arg("MACLEAN_ELEVATED=1")
        .arg("MACLEAN_AS_MOLE=1")
        .arg(format!("MACLEAN_REMOVAL={}", if maclean_core::removal::preferred_permanent() { "delete" } else { "trash" }))
        .arg(&executable)
        .args(["clean", "--outside-home", "--apply", "--yes"])
        .status()
        .map_err(|error| CliError::new(format!("could not run sudo: {}", error), 1))?;
    Ok(status.code().unwrap_or(1))
}

/// `mo uninstall <app>` and `mo slim` on a terminal: the preview, one
/// question, then the run, as Mole asks once before removing.
fn mole_confirm_then_run(args: &ParsedArgs) -> Result<i32, CliError> {
    let command = args.command.as_deref().unwrap_or_default();
    let run = |args: &ParsedArgs| -> Result<i32, CliError> {
        match command {
            "uninstall" => uninstall_command(args),
            _ => slim_command(args),
        }
    };
    mole_mode::set_asking(true);
    let code = run(args);
    mole_mode::set_asking(false);
    let code = code?;
    if code != 0 {
        return Ok(code);
    }
    let removal = if args.has("--permanent") { interactive::Removal { permanent: true } } else if args.has("--to-trash") { interactive::Removal { permanent: false } } else { interactive::Removal::preferred() };
    let question = match command {
        "uninstall" => removal.question(&format!("{} and the files listed", args.positionals.join(", "))),
        _ => "Remove the Intel code from these apps?".to_string(),
    };
    let answers = if command == "uninstall" { removal.answers(2) } else { ("Yes, slim them", "No, keep them") };
    let confirmed = tui::confirm(&question, &[], answers).map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
    if !confirmed {
        return Ok(0);
    }
    let mut applied = args.clone();
    applied.flags.insert("--apply".to_string());
    applied.flags.insert("--yes".to_string());
    run(&applied)
}

fn command_help_requested(help: bool, args: &ParsedArgs) -> bool {
    if !help {
        return false;
    }
    matches!(
        args.command.as_deref(),
        Some("clean")
            | Some("uninstall")
            | Some("optimize")
            | Some("analyze")
            | Some("analyse")
            | Some("lens")
            | Some("status")
            | Some("history")
            | Some("purge")
            | Some("installer")
            | Some("slim")
            | Some("touchid")
            | Some("completion")
            | Some("update")
            | Some("remove")
    )
}

fn interactive(program: &str, scope: Option<&str>) -> Result<i32, CliError> {
    classic_interactive(program, scope)
}

/// `--scope folder|user|system` for clean, purge, installer and analyze,
/// written as the flags each command already takes. Folder means `--path`
/// (or the current folder); user is each command's default; system is
/// `clean --system` and `analyze /`.
fn apply_scope(mut args: ParsedArgs) -> Result<ParsedArgs, CliError> {
    let Some(scope) = args.last_value("--scope").map(str::to_string) else {
        return Ok(args);
    };
    if !matches!(scope.as_str(), "folder" | "user" | "system") {
        return Err(CliError::new(format!("unknown scope '{}': use folder, user or system", scope), 2));
    }
    let Some(command) = args.command.clone() else {
        return Ok(args);
    };
    let analyze = matches!(command.as_str(), "analyze" | "analyse" | "lens");
    if !analyze && !matches!(command.as_str(), "clean" | "purge" | "installer") {
        return Err(CliError::new(format!("{} has no --scope; it works on clean, purge, installer and analyze", command), 2));
    }
    let paths = args.values.get("--path").cloned().unwrap_or_default();
    if scope != "folder" && !paths.is_empty() {
        return Err(CliError::new("--path goes with --scope folder", 2));
    }
    args.values.remove("--scope");
    let home = home_directory();
    match scope.as_str() {
        "folder" => {
            let folder = match paths.first().or(args.positionals.first()) {
                Some(raw) => PathBuf::from(rules::expand_tilde(raw)),
                None => std::env::current_dir().map_err(|error| CliError::new(format!("no current folder: {}", error), 2))?,
            };
            if interactive::folder_scope(&folder, &home).is_none() {
                return Err(CliError::new(
                    format!(
                        "{} is not a folder MacLean works inside: use one in your home folder (not the home folder itself or ~/Library) or on an external disk",
                        folder.display()
                    ),
                    2,
                ));
            }
            let text = folder.to_string_lossy().into_owned();
            if analyze {
                if args.positionals.is_empty() {
                    args.positionals.push(text);
                }
            } else if paths.is_empty() {
                args.values.insert("--path".to_string(), vec![text]);
                args.positionals.clear();
            }
        }
        "user" => {
            if args.has("--system") {
                return Err(CliError::new("--system goes with --scope system", 2));
            }
            if analyze && args.positionals.is_empty() {
                args.positionals.push(home.to_string_lossy().into_owned());
            }
        }
        _ => match command.as_str() {
            "clean" => {
                args.flags.insert("--system".to_string());
            }
            "purge" | "installer" => {
                return Err(CliError::new(
                    format!("{} looks in your own folders only: use --scope user or --scope folder", command),
                    2,
                ))
            }
            _ => {
                if args.positionals.is_empty() {
                    args.positionals.push("/".to_string());
                }
            }
        },
    }
    Ok(args)
}

/// The welcome panel at the top of the interactive session.
fn welcome_lines(program: &str) -> Vec<String> {
    let mut facts = Vec::new();
    if let Some(disk) = status::disk(&home_directory().to_string_lossy()) {
        facts.push(format!(
            "{} free of {}",
            human_bytes(disk.available_bytes as i64),
            human_bytes(disk.total_bytes as i64)
        ));
    }
    if let Some(version) = status::sysctl_string("kern.osproductversion") {
        facts.push(format!("macOS {}", version));
    }
    facts.push(if host_architecture() == "arm64" { "Apple silicon".to_string() } else { host_architecture() });
    vec![
        format!("{} Welcome to {} {}", color("1;36", "◆"), color("1", "MacLean"), color("2", &format!("v{}", VERSION))),
        String::new(),
        color("2", "  Nothing is removed until you confirm it."),
        color(
            "2",
            if maclean_core::removal::preferred_permanent() {
                "  Removed items are deleted; choose Move to Trash in Settings."
            } else {
                "  Removed items go to the Trash (set in MacLean's Settings)."
            },
        ),
        String::new(),
        format!("  {} {}", color("2", "this Mac:"), facts.join(" · ")),
        format!("  {} {} help · {} <command> --help", color("2", "commands:"), program, program),
    ]
}

fn classic_interactive(program: &str, start: Option<&str>) -> Result<i32, CliError> {
    let home = home_directory();
    let folder = std::env::current_dir().ok().and_then(|cwd| interactive::folder_scope(&cwd, &home));
    let mut scope = match start {
        Some("system") => interactive::Scope::System,
        Some("user") => interactive::Scope::User,
        Some("folder") if folder.is_none() => {
            return Err(CliError::new("this is not a folder MacLean works inside: cd into one in your home folder or on an external disk", 2))
        }
        _ => interactive::Scope::starting(folder.as_deref()),
    };
    let mut cursor = 0usize;
    for line in tui::panel(&welcome_lines(program), tui::width().min(76), Tone::Accent) {
        println!("{}", line);
    }
    loop {
        println!();
        let entries = interactive::menu_for(&scope);
        let items: Vec<tui::MenuItem> = entries.iter().map(|(_, item)| item.clone()).collect();
        let picked = tui::choose_cycling("What would you like to do?", "", &items, &scope.label(&home), cursor)
            .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
        let index = match picked {
            tui::Picked::Item(index) => index,
            tui::Picked::Cancel => return Ok(0),
            tui::Picked::Cycle(at) => {
                // Keep the cursor on the same task when the next scope has it.
                let current = entries[at].0;
                scope = scope.next(folder.as_deref());
                cursor = interactive::menu_for(&scope).iter().position(|(action, _)| *action == current).unwrap_or(0);
                // Back over the blank line printed above the menu.
                print!("\u{1b}[1A");
                continue;
            }
        };
        cursor = index;
        let action = entries[index].0;
        if action == interactive::Action::Quit {
            return Ok(0);
        }
        println!("{}", color("2", &format!("> {}", entries[index].1.title)));
        let code = run_menu_action(program, action, &scope)?;
        if code != 0 {
            tui::say(Tone::Danger, &format!("{} exited with status {}", program, code), &[]);
        }
        if !tui::stdin_is_tty() {
            return Ok(code);
        }
    }
}

fn run_menu_action(program: &str, action: interactive::Action, scope: &interactive::Scope) -> Result<i32, CliError> {
    use interactive::{Action, Scope};
    let command = |argv: &[&str]| ParsedArgs::parse(&argv.iter().map(|text| text.to_string()).collect::<Vec<_>>());
    match (scope, action) {
        (Scope::Folder(folder), Action::Purge) => return interactive_purge(Some(vec![folder.clone()])),
        (Scope::Folder(folder), Action::Clean) => return interactive_folder_junk(folder),
        (Scope::Folder(folder), Action::Analyze) => return lens_command(&command(&["lens", &folder.to_string_lossy()])?),
        (Scope::Folder(folder), Action::Installer) => return interactive_installer(Some(vec![folder.clone()])),
        (Scope::Folder(folder), Action::LargeFiles) => return interactive_large_files(folder),
        (Scope::Folder(folder), Action::Duplicates) => {
            return duplicates_command(&command(&["duplicates", "--path", &folder.to_string_lossy()])?)
        }
        (Scope::System, Action::Clean) => return system_clean_command(),
        (Scope::System, Action::Analyze) => return lens_command(&command(&["lens", "/"])?),
        _ => {}
    }
    match action {
        interactive::Action::Help => {
            println!("{}", styled_help(&mole_compat::help(program, VERSION)));
            Ok(0)
        }
        interactive::Action::Completion => {
            tui::say(
                Tone::Accent,
                "Shell completion",
                &[
                    format!("{} shell --completion --apply --yes   {}", program, color("2", "turn it on for your shell")),
                    format!("{} completion <bash|zsh|fish>          {}", program, color("2", "print the script")),
                ],
            );
            Ok(0)
        }
        interactive::Action::Clean => interactive_clean(false),
        interactive::Action::Installer => interactive_installer(None),
        interactive::Action::Purge => interactive_purge(None),
        interactive::Action::Duplicates => duplicates_command(&command(&["duplicates"])?),
        interactive::Action::LargeFiles => interactive_large_files(&home_directory()),
        interactive::Action::Dev => dev_cmd::run(&ParsedArgs::parse(&["dev".to_string()])?),
        interactive::Action::Uninstall => uninstall_interactive(),
        interactive::Action::Optimize => {
            optimize_command(&ParsedArgs::parse(&["optimize".to_string()])?)
        }
        interactive::Action::Analyze => lens_command(&ParsedArgs::parse(&["lens".to_string()])?),
        interactive::Action::Status => status_command(&ParsedArgs::parse(&["status".to_string()])?),
        interactive::Action::History => {
            history_command(&ParsedArgs::parse(&["history".to_string()])?)
        }
        interactive::Action::TouchId => {
            touchid_command(&ParsedArgs::parse(&["touchid".to_string()])?)
        }
        interactive::Action::Quit => Ok(0),
    }
}

/// Help text with its headings and command names in the palette. The text
/// itself is unchanged, so `--json` and pipes get exactly the plain version.
fn styled_help(text: &str) -> String {
    if !tui::color_enabled() {
        return text.to_string();
    }
    let mut section = String::new();
    text.lines()
        .enumerate()
        .map(|(index, line)| {
            let trimmed = line.trim();
            if index == 0 {
                return color("1", line);
            }
            if !line.starts_with(' ') && !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_uppercase() || c == ' ' || c == '-') {
                section = trimmed.to_string();
                return color("1;36", line);
            }
            let body = line.trim_start();
            let indent = &line[..line.len() - body.len()];
            if let Some(rest) = body.strip_prefix("maclean ").or_else(|| body.strip_prefix("mo ")) {
                let program = &body[..body.len() - rest.len() - 1];
                let (command, tail) = rest.split_once(' ').unwrap_or((rest, ""));
                return format!("{}{} {} {}", indent, color("2", program), color("1", command), tail);
            }
            if (section == "COMMANDS" || section == "CATEGORIES") && indent.len() == 2 {
                let (name, tail) = body.split_once(' ').unwrap_or((body, ""));
                return format!("{}{} {}", indent, color("1;36", name), color("2", tail));
            }
            line.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Cleans through the same rules as `clean --apply --yes`: a selection list,
/// an explicit confirmation, and a summary of what happened.
fn interactive_clean(system: bool) -> Result<i32, CliError> {
    let home = home_directory();
    let whitelist = interactive::whitelist(config::Mode::Clean, &home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    let spinner = tui::Spinner::start(if system { "Scanning system caches and logs…" } else { "Scanning for junk…" });
    let scanner = JunkScanner::new(home.clone(), true, 500 * 1024 * 1024);
    let report = scanner.scan_with(ScanOptions {
        categories: None,
        min_bytes: 0,
        // System scope: only the rules that need administrator rights.
        rules: system.then(|| rules::all().into_iter().filter(|rule| rule.requires_root).collect()),
        observer: None,
        is_cancelled: None,
    });
    let took = spinner.elapsed();
    spinner.stop();

    say_time_limits(&report);
    let items = interactive::order_junk(config::filter_items(report.items.clone(), &whitelist));
    if items.is_empty() {
        tui::say(Tone::Success, "Nothing to clean.", &[]);
        return Ok(0);
    }

    let total: i64 = items.iter().map(|item| item.bytes).sum();
    tui::say(
        Tone::Accent,
        &format!("Scanned {} {}", color("1", &human_bytes(total)), color("2", &format!("· {} items · {}", items.len(), tui::elapsed(took)))),
        &[],
    );
    let choices = interactive::junk_choices(&items, &home);
    let picked = match tui::choose_many(
        "Clean",
        "Caches, logs and leftovers, by category. Items marked review are not selected for you.",
        &choices,
    ) {
        Ok(Some(picked)) => picked,
        Ok(None) => {
            tui::say(Tone::Dim, "Cancelled. Nothing was changed.", &[]);
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };

    let selection = interactive::pick_items(&items, &picked);
    if selection.is_empty() {
        tui::say(Tone::Dim, "Nothing selected. Nothing was changed.", &[]);
        return Ok(0);
    }

    let removal = interactive::Removal::preferred();
    let options = CleanOptions {
        apply: false,
        permanent: removal.permanent,
        include_caution: true,
        categories: None,
    };
    let cleaner = Cleaner::new(home.clone(), true);
    let preview = cleaner.clean(&selection, &options);
    let preview_bytes: i64 = preview.planned.iter().map(|item| item.bytes).sum();
    let mut lines = vec![format!("{}, {}.", tui::amount(preview.planned.len(), "item"), human_bytes(preview_bytes))];
    lines.push(removal.promise(preview.planned.len()).to_string());
    lines.extend(preview.planned.iter().take(6).map(|item| color("2", &abbreviated(&item.path, &home))));
    if preview.planned.len() > 6 {
        lines.push(color("2", &format!("… and {} more", preview.planned.len() - 6)));
    }
    let confirmed = tui::confirm(&removal.question("these items"), &lines, removal.answers(preview.planned.len()))
        .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
    if !confirmed {
        return Ok(0);
    }

    let apply_options = CleanOptions {
        apply: true,
        ..options
    };
    let spinner = tui::Spinner::start(removal.doing());
    let result = cleaner.clean(&selection, &apply_options);
    spinner.stop();
    print_clean_applied(&result, removal.permanent, &home);
    record_history("clean", &result);

    Ok(if result.failed.is_empty() { 0 } else { 1 })
}

/// Logs written as root (a sudo run) must stay writable for the person.
fn give_logs_back() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    if let Some(uid) = std::env::var("SUDO_UID").ok().and_then(|uid| uid.parse::<u32>().ok()) {
        let paths = history::LogPaths::from_environment();
        for path in [paths.operations.parent().map(Path::to_path_buf), Some(paths.operations), Some(paths.deletions)].into_iter().flatten() {
            let _ = chown_path(&path, uid);
        }
    }
}

/// A junk item's size, marked as a lower bound when part of it could not be
/// read rather than shown as if it were the whole.
fn junk_size(item: &JunkItem) -> String {
    if item.partial {
        format!("≥ {}", human_bytes(item.bytes))
    } else {
        human_bytes(item.bytes)
    }
}

fn record_history(command: &str, result: &CleanResult) {
    log_run(
        command,
        &result.moved_to_trash.iter().map(|item| (item.path.as_str(), item.bytes)).collect::<Vec<_>>(),
        &result.deleted.iter().map(|item| (item.path.as_str(), item.bytes)).collect::<Vec<_>>(),
        &result.skipped.iter().map(|failure| (failure.path.as_str(), failure.reason.as_str())).collect::<Vec<_>>(),
        &result.failed.iter().map(|failure| (failure.path.as_str(), failure.reason.as_str())).collect::<Vec<_>>(),
    );
}

/// One session in the operations and deletions logs (Mole's format), for
/// any command that removed something.
fn log_run(command: &str, trashed: &[(&str, i64)], deleted: &[(&str, i64)], skipped: &[(&str, &str)], failed: &[(&str, &str)]) {
    if trashed.is_empty() && deleted.is_empty() && failed.is_empty() {
        return;
    }
    let paths = history::LogPaths::from_environment();
    let Ok(mut session) = history::Session::start(&paths, command, false, Date::now()) else {
        return;
    };
    for (path, bytes) in trashed {
        session.log(history::Action::Trashed, path, "", *bytes, Date::now());
        session.log_deletion("trash", "ok", path, *bytes, Date::now());
    }
    for (path, bytes) in deleted {
        session.log(history::Action::Removed, path, "", *bytes, Date::now());
        session.log_deletion("permanent", "ok", path, *bytes, Date::now());
    }
    for (path, reason) in skipped {
        session.log(history::Action::Skipped, path, reason, 0, Date::now());
    }
    for (path, reason) in failed {
        session.log(history::Action::Failed, path, reason, 0, Date::now());
    }
    let _ = session.finish(Date::now());
}

fn interactive_installer(only: Option<Vec<PathBuf>>) -> Result<i32, CliError> {
    let home = home_directory();
    let spinner = tui::Spinner::start("Looking for installer files…");
    let roots = only.unwrap_or_else(|| installer_roots(&home));
    let artifacts = disk_images::scan_extensions(&home, Some(roots), 0, 0, &disk_images::INSTALLER_EXTENSIONS, "Installer file");
    spinner.stop();
    if artifacts.is_empty() {
        tui::say(Tone::Success, "No installer files found.", &[]);
        return Ok(0);
    }
    interactive_artifacts("Installer files", artifacts, &home, false)
}

/// Files of 50 MB or more inside `folder`, biggest first, through the same
/// checks and removal setting as the Analyze browser.
fn interactive_large_files(folder: &Path) -> Result<i32, CliError> {
    use maclean_core::file_finder::{self, Options, Progress, Wanted};
    const MIN_BYTES: i64 = 50 * 1024 * 1024;
    const SHOWN: usize = 200;
    let home = home_directory();
    let spinner = tui::Spinner::start(&format!("Looking for large files in {}…", abbreviated(&folder.to_string_lossy(), &home)));
    let options = Options {
        roots: vec![folder.to_path_buf()],
        skip: HashSet::new(),
        limit: 3_000_000,
        width: maclean_core::walk_pool::Width::for_this_mac(),
    };
    let found = std::sync::Mutex::new(Vec::new());
    file_finder::find(&options, &Wanted::Large { min_bytes: MIN_BYTES }, &Progress::default(), &|file| {
        if let Ok(mut list) = found.lock() {
            list.push(file);
        }
    });
    spinner.stop();
    let mut files = found.into_inner().unwrap_or_default();
    files.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    if files.is_empty() {
        tui::say(Tone::Success, "No files of 50 MB or more here.", &[]);
        return Ok(0);
    }
    let total: i64 = files.iter().map(|file| file.bytes).sum();
    let count = files.len();
    files.truncate(SHOWN);
    let now = Date::now();
    let choices: Vec<tui::Choice> = files
        .iter()
        .map(|file| {
            let name = file.path.rsplit('/').next().unwrap_or(&file.path);
            let mut detail = analyze_view::kind_of(name, file.is_directory).to_string();
            if let Some(modified) = file.modified {
                let days = now.days_since(modified);
                detail.push_str(&match days {
                    d if d < 1 => " · changed today".to_string(),
                    d if d < 60 => format!(" · changed {} days ago", d),
                    d => format!(" · changed {} months ago", d / 30),
                });
            }
            tui::Choice {
                path: interactive::short_path(&file.path, &home),
                bytes: file.bytes,
                preselected: false,
                detail,
                group: None,
            }
        })
        .collect();
    let subtitle = format!(
        "{} · {}{}. Nothing is selected for you.",
        tui::amount(count, "file"),
        human_bytes(total),
        if count > SHOWN { format!(" · the biggest {} shown", SHOWN) } else { String::new() }
    );
    let picked = match tui::choose_many("Large files", &subtitle, &choices) {
        Ok(Some(picked)) if !picked.is_empty() => picked,
        Ok(_) => {
            tui::say(Tone::Dim, "Nothing selected. Nothing was changed.", &[]);
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };
    let chosen: Vec<&file_finder::Found> = picked.iter().map(|index| &files[*index]).collect();
    let paths: Vec<String> = chosen.iter().map(|file| file.path.clone()).collect();
    let known: HashMap<String, i64> = chosen.iter().map(|file| (file.path.clone(), file.bytes)).collect();
    let bytes: i64 = chosen.iter().map(|file| file.bytes).sum();
    let removal = interactive::Removal::preferred();
    let mut lines = vec![format!("{} · {}. {}", tui::amount(chosen.len(), "file"), human_bytes(bytes), removal.promise(chosen.len()))];
    lines.extend(chosen.iter().take(6).map(|file| color("2", &format!("{:>9}  {}", human_bytes(file.bytes), abbreviated(&file.path, &home)))));
    if chosen.len() > 6 {
        lines.push(color("2", &format!("… and {} more", chosen.len() - 6)));
    }
    let confirmed = tui::confirm(&removal.question("these files"), &lines, removal.answers(chosen.len()))
        .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
    if !confirmed {
        return Ok(0);
    }
    let spinner = tui::Spinner::start(removal.doing());
    let result = engine_cmd::trash_files(&paths, &known, true, removal.permanent, &home);
    spinner.stop();
    let failed: HashSet<&str> = result.failures.iter().map(|failure| failure.path.as_str()).collect();
    if let Ok(mut session) = history::Session::start(&history::LogPaths::from_environment(), "large-files", false, Date::now()) {
        for file in chosen.iter().filter(|file| !failed.contains(file.path.as_str())) {
            let (action, mode) = if removal.permanent { (history::Action::Removed, "permanent") } else { (history::Action::Trashed, "trash") };
            session.log(action, &file.path, "", file.bytes, Date::now());
            session.log_deletion(mode, "ok", &file.path, file.bytes, Date::now());
        }
        let _ = session.finish(Date::now());
    }
    let mut lines: Vec<String> = result
        .failures
        .iter()
        .take(6)
        .map(|failure| tui::tone(Tone::Warning, &format!("Not removed: {} · {}", abbreviated(&failure.path, &home), failure.reason)))
        .collect();
    if result.failures.len() > 6 {
        lines.push(color("2", &format!("… {} more could not be removed", result.failures.len() - 6)));
    }
    tui::say(
        if result.failures.is_empty() { Tone::Success } else { Tone::Warning },
        &format!("{} {} {} · {}", removal.done(), result.removed, if result.removed == 1 { "file" } else { "files" }, human_bytes(result.bytes)),
        &lines,
    );
    Ok(if result.failures.is_empty() { 0 } else { 1 })
}

/// Junk inside one folder, with the same picker and confirmation as purge.
fn interactive_folder_junk(folder: &Path) -> Result<i32, CliError> {
    let home = home_directory();
    let spinner = tui::Spinner::start(&format!("Looking for junk in {}…", abbreviated(&folder.to_string_lossy(), &home)));
    let report = folder_junk::scan(folder, project_artifacts::GitProbe::executable().as_deref());
    spinner.stop();
    if report.truncated {
        println!("{}", tui::hint("The folder is very large; only the first 400,000 entries were checked."));
    }
    if report.artifacts.is_empty() {
        tui::say(Tone::Success, "No junk in this folder.", &[]);
        return Ok(0);
    }
    interactive_artifacts("Junk in this folder", report.artifacts, &home, false)
}

/// `clean --system`: the junk only an administrator can remove, with the
/// usual picker. Not as root, it runs itself again through sudo, which asks
/// once and is then remembered for a few minutes, as sudo always does.
fn system_clean_command() -> Result<i32, CliError> {
    if unsafe { libc::geteuid() } == 0 {
        if !tui::stdin_is_tty() || !stdout_is_tty() {
            return Err(CliError::new(
                "clean --system is interactive; for scripts use: sudo maclean clean --category system --include-caution --apply --yes",
                2,
            ));
        }
        let code = interactive_clean(true)?;
        give_logs_back();
        return Ok(code);
    }
    if auth::is_elevated_child() {
        return Err(CliError::new("clean --system needs root and elevation did not take effect", 2));
    }
    if !tui::stdin_is_tty() {
        return Err(CliError::new("clean --system needs administrator rights: run it with sudo on a terminal", 2));
    }
    let executable = std::env::current_exe().map_err(|error| CliError::new(error.to_string(), 1))?;
    println!("{}", tui::hint("System caches and logs belong to root; sudo asks once for your password or Touch ID."));
    let home = home_directory();
    // HOME is passed on so the Trash, the whitelist and the history are yours.
    let status = std::process::Command::new("/usr/bin/sudo")
        .arg("--")
        .arg("/usr/bin/env")
        .arg(format!("HOME={}", home.to_string_lossy()))
        .arg("MACLEAN_ELEVATED=1")
        .arg(format!("MACLEAN_REMOVAL={}", if maclean_core::removal::preferred_permanent() { "delete" } else { "trash" }))
        .arg(&executable)
        .args(["clean", "--system"])
        .status()
        .map_err(|error| CliError::new(format!("could not run sudo: {}", error), 1))?;
    Ok(status.code().unwrap_or(1))
}

fn interactive_purge(only: Option<Vec<PathBuf>>) -> Result<i32, CliError> {
    let home = home_directory();
    let roots = match only {
        Some(roots) => roots,
        None => {
            let paths = config::ConfigPaths::from_environment();
            let purge = config::PurgePaths::load(&paths, &home)
                .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
            purge.roots(&config::default_purge_roots(&home))
        }
    };
    let spinner = tui::Spinner::start("Scanning project folders…");
    let artifacts = project_artifacts::scan(project_artifacts::ProjectScanOptions {
        home: home.clone(),
        roots: Some(roots),
        recent_days: 7,
        min_bytes: 0,
        max_depth: 8,
        git: project_artifacts::GitProbe::executable(),
        include_empty: false,
        progress: None,
        is_cancelled: None,
    });
    spinner.stop();
    if artifacts.is_empty() {
        tui::say(Tone::Success, "No rebuildable project artifacts found.", &[]);
        return Ok(0);
    }
    interactive_artifacts("Project build folders", artifacts, &home, true)
}

fn interactive_artifacts(
    title: &str,
    artifacts: Vec<Artifact>,
    home: &Path,
    by_project: bool,
) -> Result<i32, CliError> {
    let whitelist = interactive::whitelist(config::Mode::Clean, home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    let artifacts = config::filter_artifacts(artifacts, &whitelist);
    let artifacts = if by_project {
        interactive::order_by_project(artifacts)
    } else {
        let mut artifacts = artifacts;
        artifacts.sort_by_key(|artifact| std::cmp::Reverse(artifact.bytes));
        artifacts
    };
    if artifacts.is_empty() {
        tui::say(Tone::Success, "Nothing to remove.", &[]);
        return Ok(0);
    }

    let total: i64 = artifacts.iter().map(|artifact| artifact.bytes).sum();
    let projects: HashSet<String> = artifacts.iter().map(|artifact| interactive::project_of(&artifact.allowed_root)).collect();
    let subtitle = if by_project {
        format!(
            "{} · {} in {}. Folders in use, recently active or not ignored by Git are not selected for you.",
            human_bytes(total),
            tui::amount(artifacts.len(), "folder"),
            tui::amount(projects.len(), "project")
        )
    } else {
        format!("{} · {}", tui::amount(artifacts.len(), "item"), human_bytes(total))
    };
    let choices = interactive::artifact_choices(&artifacts, home, by_project);
    let picked = match tui::choose_many(title, &subtitle, &choices) {
        Ok(Some(picked)) => picked,
        Ok(None) => {
            tui::say(Tone::Dim, "Cancelled. Nothing was changed.", &[]);
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };

    let selection = interactive::pick_artifacts(&artifacts, &picked);
    if selection.is_empty() {
        tui::say(Tone::Dim, "Nothing selected. Nothing was changed.", &[]);
        return Ok(0);
    }

    let cleaner = ArtifactCleaner::new(home.to_path_buf());
    let removal = interactive::Removal::preferred();
    let preview = cleaner.clean(&selection, false, removal.permanent, true);
    let confirmation = interactive::confirmation(title, &preview, removal.permanent);
    let lines: Vec<String> = confirmation
        .lines
        .iter()
        .map(|line| match line.strip_prefix("  ") {
            Some(path) => color("2", &abbreviated(path, home)),
            None => line.clone(),
        })
        .collect();
    let confirmed = tui::confirm(&confirmation.title, &lines, removal.answers(confirmation.count))
        .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
    if !confirmed {
        return Ok(0);
    }

    let spinner = tui::Spinner::start(removal.doing());
    let result = cleaner.clean(&selection, true, removal.permanent, true);
    spinner.stop();
    let mut lines: Vec<String> = interactive::summary(true, &result).into_iter().skip(1).collect();
    lines.extend(failure_lines(&pairs(&result.failed), "31", home));
    let removed = result.moved_to_trash.len() + result.deleted.len();
    tui::say(
        if result.failed.is_empty() { Tone::Success } else { Tone::Danger },
        &color("1", &format!("Removed {}", tui::amount(removed, "item"))),
        &lines,
    );
    for note in &result.notes {
        tui::say(Tone::Info, note, &[]);
    }
    Ok(if result.failed.is_empty() { 0 } else { 1 })
}

/// The uninstall selector: choose an app, then the files to remove with it.
fn uninstall_interactive() -> Result<i32, CliError> {
    let home = home_directory();
    let spinner = tui::Spinner::start("Listing applications…");
    let apps = uninstaller::apps(&home);
    spinner.stop();
    if apps.is_empty() {
        tui::say(Tone::Dim, "No applications found.", &[]);
        return Ok(0);
    }

    let mut sorted = apps;
    sorted.sort_by_key(|app| app.name.to_lowercase());
    let entries: Vec<tui::MenuItem> = sorted
        .iter()
        .map(|app| tui::MenuItem {
            title: app.name.clone(),
            detail: format!(
                "{} · {}",
                human_bytes(app.bytes),
                app.bundle_id.clone().unwrap_or_default()
            ),
        })
        .collect();
    let index = match tui::choose("Uninstall", &format!("{} applications · choose one to remove with its files", sorted.len()), &entries) {
        Ok(Some(index)) => index,
        Ok(None) => {
            tui::say(Tone::Dim, "Cancelled. Nothing was changed.", &[]);
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };

    let app = &sorted[index];
    if let Some(why) = uninstaller::refusal(app) {
        tui::say(Tone::Warning, &why, &[tui::hint("Nothing was removed.")]);
        return Ok(1);
    }
    if let Some(why) = app_open(app) {
        tui::say(Tone::Warning, &why, &[tui::hint("Quit it, then choose it again. Nothing was removed.")]);
        return Ok(1);
    }
    let spinner = tui::Spinner::start(&format!("Collecting files for {}…", app.name));
    let artifacts = uninstaller::plan(app, &home);
    spinner.stop();
    if artifacts.is_empty() {
        tui::say(Tone::Dim, &format!("Nothing found to remove for {}.", app.name), &[]);
        return Ok(0);
    }
    interactive_artifacts(&format!("Uninstall {}", app.name), artifacts, &home, false)
}

fn main() {
    // Rust ignores SIGPIPE, which turns `maclean … | head` into a panic. Unix
    // tools are expected to die quietly when their reader goes away.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    tui::install_interrupt_handler();
    if maclean_core::safety::ensure_home().is_none() {
        eprintln!("Error: HOME is not a folder, and the account's home folder could not be found; refusing to run");
        std::process::exit(1);
    }
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let outcome = run(&raw);
    if maclean_core::interrupt::stop_requested() {
        // Stopped by a signal: what was done is logged; the rest was not reached.
        eprintln!("{}", tui::hint("Stopped. Items not yet reached were left in place."));
        std::process::exit(130);
    }
    match outcome {
        Ok(code) => {
            if code != 0 {
                std::process::exit(code);
            }
        }
        Err(error) => {
            if mole_compat::entered_as_mole() && !raw.iter().any(|argument| argument == "--json") {
                eprintln!("{}", error.message);
                std::process::exit(if error.code == 2 { 1 } else { error.code });
            }
            if raw.iter().any(|argument| argument == "--json") {
                let payload = serde_json::json!({"error": error.message, "code": error.code});
                if let Ok(text) = serde_json::to_string(&payload) {
                    eprintln!("{}", text);
                } else {
                    eprintln!("{}: {}", invoked_name(), error.message);
                }
            } else if std::io::stderr().is_terminal() && tui::color_enabled() {
                eprintln!("{} {}", tui::tone(Tone::Danger, "⏺"), tui::tone(Tone::Danger, &format!("Error: {}", error.message)));
                if !error.message.contains("help") {
                    eprintln!("{}", tui::hint(&format!("{} help lists every command and option", invoked_name())));
                }
            } else {
                eprintln!("{}: {}", invoked_name(), error.message);
            }
            std::process::exit(error.code);
        }
    }
}

#[cfg(test)]
mod status_watch_tests {
    use super::*;

    #[test]
    fn alerts_only_new_heavy_processes() {
        let mut status = status::Status::default();
        status.top_processes = vec![
            status::Process {
                pid: 1,
                cpu: 90.0,
                memory_bytes: 1024,
                name: "hot".into(),
            },
            status::Process {
                pid: 2,
                cpu: 1.0,
                memory_bytes: 3 * 1024 * 1024 * 1024,
                name: "fat".into(),
            },
        ];
        let mut seen = HashSet::new();
        let first = watch_alerts(&status, &mut seen);
        assert_eq!(first.len(), 2);
        assert!(first.iter().any(|alert| alert.kind == "cpu"));
        assert!(first.iter().any(|alert| alert.kind == "memory"));
        assert!(watch_alerts(&status, &mut seen).is_empty());
        status.top_processes.push(status::Process {
            pid: 3,
            cpu: 70.0,
            memory_bytes: 0,
            name: "new".into(),
        });
        let third = watch_alerts(&status, &mut seen);
        assert_eq!(third.len(), 1);
        assert_eq!(third[0].pid, 3);
    }
}

#[cfg(test)]
mod size_unit_tests {
    use super::*;

    /// Memory counts in 1024s and disk space in 1000s, as macOS shows each.
    #[test]
    fn memory_and_disk_use_the_units_macos_shows() {
        let ram = 24 * 1024 * 1024 * 1024i64;
        assert_eq!(human_memory(ram), "24 GB");
        assert_eq!(human_bytes(ram), "25.77 GB");
        assert_eq!(human_memory(512 * 1024 * 1024), "512 MB");
        assert_eq!(human_bytes(494_384_795_648), "494.38 GB");
        assert_eq!(human_memory(0), "0 bytes");
    }
}
