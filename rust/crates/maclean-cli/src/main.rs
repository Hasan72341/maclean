mod auth;
mod brew_cmd;
mod pkg_cmd;
mod app_updates_cmd;
mod completion;
mod config;
mod engine_cmd;
mod history;
mod interactive;
mod lens_hybrid_cmd;
mod mole_compat;
mod status;
mod tui;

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
use maclean_core::{app_catalog, cloud, disk_images, uninstaller, updates};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const VERSION: &str = env!("CARGO_PKG_VERSION");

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

#[derive(Default)]
struct ParsedArgs {
    command: Option<String>,
    flags: HashSet<String>,
    values: HashMap<String, Vec<String>>,
    positionals: Vec<String>,
}

const VALUE_FLAGS: [&str; 57] = [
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

fn color(code: &str, text: &str) -> String {
    if !stdout_is_tty() {
        return text.to_string();
    }
    format!("\u{1b}[{}m{}\u{1b}[0m", code, text)
}

fn human_bytes(bytes: i64) -> String {
    if bytes == 0 {
        return "0 bytes".to_string();
    }
    let negative = bytes < 0;
    let mut value = (bytes as f64).abs();
    let units = ["bytes", "KB", "MB", "GB", "TB", "PB", "EB"];
    let decimals = [0usize, 0, 1, 2, 2, 2, 2];
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < units.len() {
        value /= 1000.0;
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
        if rounded >= 1000.0 && unit + 1 < units.len() {
            value /= 1000.0;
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
        #[serde(default)]
        permanent: bool,
    },
    Artifact {
        items: Vec<Artifact>,
        #[serde(default)]
        permanent: bool,
    },
    /// Files the user picked from a list (duplicates, large files, disk
    /// images), moved to the Trash. `bytes` gives sizes already known.
    Files {
        paths: Vec<String>,
        #[serde(default)]
        bytes: HashMap<String, i64>,
    },
    /// Everything in the user's Trash, deleted.
    Trash,
    /// Launch agents and daemons the user picked, each removed from the
    /// folder it sits in.
    Startup {
        paths: Vec<String>,
        #[serde(default)]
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
    result: ArtifactCleanResult,
}

fn run_artifacts(
    artifacts: &[Artifact],
    args: &ParsedArgs,
    home: &Path,
) -> Result<ArtifactRun, CliError> {
    let apply = args.has("--apply");
    let confirmed = args.has("--yes");
    let permanent = args.has("--permanent");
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
    Ok(ArtifactRun {
        apply,
        include_caution,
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
                human_bytes(item.bytes),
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

    if args.has("--json") {
        print_json(&ScanPayload {
            total_bytes: report.total_bytes(),
            total_files: report.total_files(),
            items: report.items.clone(),
        })?;
    } else {
        print_scan_report(&report, &home);
    }
    Ok(0)
}

fn clean_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let apply = args.has("--apply");
    let confirmed = args.has("--yes");
    let permanent = args.has("--permanent");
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
            println!("Nothing selected.");
            if !include_caution {
                println!(
                    "{}",
                    color(
                        "2",
                        "Some items need review; pass --include-caution to include them."
                    )
                );
            }
        }
        return Ok(0);
    }

    let cleaner = Cleaner::new(home.clone(), true);
    let result = cleaner.clean(&selection, &options);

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
    } else if apply {
        print_clean_applied(&result, permanent, &home);
    } else {
        print_clean_dry_run(&result, &home);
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
            payload.restored.push(item.to.clone());
            continue;
        }
        match removal::restore(&item, &home) {
            Ok(()) => payload.restored.push(item.to),
            Err(error) => payload.failures.push(FailurePayload { path: item.to, reason: error.to_string() }),
        }
    }
    if args.has("--json") {
        print_json(&payload)?;
    } else {
        println!("Restored {} item(s)", payload.restored.len());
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
        RemoveItemsRequest::Files { paths, bytes } => engine_cmd::trash_files(&paths, &bytes, apply, &home),
        RemoveItemsRequest::Trash => engine_cmd::empty_trash(apply, &home),
    };

    if args.has("--json") {
        print_json(&payload)?;
    } else {
        println!(
            "{} {} items, {}",
            if apply { "Removed" } else { "Planned" },
            payload.removed,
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
    if args.has("--apply") && !args.has("--force") {
        let processes = maclean_core::process_runner::run(
            "/bin/ps",
            &["-axo".to_string(), "comm=".to_string()],
            std::time::Duration::from_secs(10),
        );
        if processes
            .stdout
            .to_lowercase()
            .contains(&app.path.to_lowercase())
        {
            return Err(CliError::new(
                format!(
                    "{} is running. Quit it before uninstalling, or pass --force.",
                    app.name
                ),
                2,
            ));
        }
    }
    let artifacts = uninstaller::plan(app, &home);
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

    if args.has("--json") {
        print_json(&artifact_payload("Project build files", &artifacts, &run))?;
    } else {
        print_artifact_run("Project build files", &artifacts, &run, &home);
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
        let permanent = args.has("--permanent");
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
            args.has("--permanent"),
            true,
        );
        let run = ArtifactRun {
            apply: true,
            include_caution: true,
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
        if !args.has("--yes") {
            return Err(CliError::new("--flush-dns requires --yes", 2));
        }
        let output = performance::flush_dns();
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
        if args.has("--json") {
            print_json(&serde_json::json!({ "output": output }))?;
        } else {
            println!("{}", output);
        }
        return Ok(0);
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
        println!("  Total: {}", human_bytes(memory.total_bytes as i64));
        println!("  Available: {}", human_bytes(memory.free_bytes as i64));
        println!("  Wired: {}", human_bytes(memory.wired_bytes as i64));
        println!("  Compressed: {}", human_bytes(memory.compressed_bytes as i64));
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

    let artifacts = artifacts_for_removing_copies(
        groups.iter().map(|group| group.paths.clone()).collect(),
        &roots,
        "Duplicate",
        true,
    );
    let run = run_artifacts(&artifacts, args, &home)?;
    println!();
    if run.apply {
        println!(
            "{}",
            color(
                "1",
                &format!(
                    "Cleaned {} duplicate files",
                    run.result.moved_to_trash.len() + run.result.deleted.len()
                )
            )
        );
        println!(
            "  Reclaimed: {}",
            human_bytes(run.result.reclaimed_bytes() + run.result.trashed_bytes())
        );
    } else {
        let bytes: i64 = run.result.planned.iter().map(|artifact| artifact.bytes).sum();
        println!(
            "{} {} duplicate files, {}. Nothing was changed.",
            color("1", "Dry run:"),
            run.result.planned.len(),
            human_bytes(bytes)
        );
        println!(
            "{}",
            color(
                "2",
                "Re-run with --apply --yes to move all but the first copy of each group to the Trash."
            )
        );
    }
    Ok(if run.result.failed.is_empty() { 0 } else { 1 })
}

fn render_lens(
    node: &maclean_core::lens::LensNode,
    top: usize,
    remaining: i64,
    indent: usize,
) {
    if remaining <= 0 {
        return;
    }
    for child in node.children.iter().take(top) {
        let prefix = "  ".repeat(indent);
        let suffix = if child.is_directory { "/" } else { "" };
        println!(
            "{}{}  {}{}",
            prefix,
            padded(&human_bytes(child.bytes), 10),
            child.name,
            suffix
        );
        if child.is_directory && !child.children.is_empty() {
            render_lens(child, top, remaining - 1, indent + 1);
        }
    }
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
            args.has("--permanent"),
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

fn system_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let report = protected_stores::scan(&protected_stores::ProtectedStoreScanOptions {
        home: home.clone(),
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
        "  Deleted users: {} items, {}",
        report.deleted_users.len(),
        human_bytes(report.deleted_users.iter().map(|item| item.bytes).sum())
    );
    for item in report.deleted_users.iter().take(10) {
        println!("    {}  {}", padded(&human_bytes(item.bytes), 10), item.path);
    }
    println!(
        "  Document versions: {} items, {}",
        report.document_versions.len(),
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
        "  System caches/logs: {} items, {}",
        report.system_caches.len(),
        human_bytes(report.system_caches.iter().map(|item| item.bytes).sum())
    );
    for item in report.system_caches.iter().take(10) {
        println!("    {}  {}", padded(&human_bytes(item.bytes), 10), item.path);
    }
    println!(
        "  Universal binaries: {} items, {} total, ~{} estimated savings",
        report.universal_binaries.len(),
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
        println!("Nothing to clean.");
        return;
    }

    for category in JunkCategory::ALL {
        let items = report.items_in(category);
        if items.is_empty() {
            continue;
        }
        let bytes: i64 = items.iter().map(|item| item.bytes).sum();
        println!();
        let summary = format!("— {}, {} items", human_bytes(bytes), items.len());
        println!(
            "{} {}",
            color("1;36", category.title()),
            color("2", &summary)
        );

        let visible = items.len().min(20);
        for item in items.iter().take(visible) {
            let marker = if item.autoselect {
                color("32", "●")
            } else {
                color("33", "○")
            };
            let size = padded(&human_bytes(item.bytes), 10);
            let note = if item.autoselect {
                String::new()
            } else {
                color("33", "  review")
            };
            println!(
                "  {} {}  {}{}",
                marker,
                size,
                abbreviated(&item.path, home),
                note
            );
            println!("      {}", color("2", &item.rule_title));
        }
        if items.len() > visible {
            let more = format!(
                "… and {} more (use --json for the full list)",
                items.len() - visible
            );
            println!("  {}", color("2", &more));
        }
    }

    println!();
    println!(
        "{} {} across {} items",
        color("1", "Total:"),
        human_bytes(report.total_bytes()),
        report.items.len()
    );
    if !report.autoselected_items().is_empty() {
        println!(
            "{} {} across {} items",
            color("1", "Auto-selected:"),
            human_bytes(report.autoselected_bytes()),
            report.autoselected_items().len()
        );
    }
    println!(
        "{}",
        color(
            "2",
            "Run `maclean clean --apply --yes` to move auto-selected items to the Trash."
        )
    );
}

fn print_clean_applied(result: &CleanResult, permanent: bool, home: &Path) {
    let targets = result.moved_to_trash.len() + result.deleted.len();
    println!("{}", color("1", &format!("Cleaned {} items", targets)));
    if permanent || !result.deleted.is_empty() {
        println!("  Reclaimed: {}", human_bytes(result.reclaimed_bytes()));
    }
    if !result.moved_to_trash.is_empty() {
        println!("  Moved to Trash: {}", human_bytes(result.trashed_bytes()));
        println!("{}", color("2", "  Empty the Trash to reclaim that space."));
    }
    if !result.skipped.is_empty() {
        println!("  Skipped: {}", result.skipped.len());
        for failure in result.skipped.iter().take(10) {
            println!(
                "    {} — {}",
                color("33", &abbreviated(&failure.path, home)),
                failure.reason
            );
        }
    }
    if !result.failed.is_empty() {
        println!("  Failed: {}", result.failed.len());
        for failure in result.failed.iter().take(10) {
            println!(
                "    {} — {}",
                color("31", &abbreviated(&failure.path, home)),
                failure.reason
            );
        }
    }
}

fn print_clean_dry_run(result: &CleanResult, home: &Path) {
    let mut bytes: i64 = 0;
    for item in &result.planned {
        bytes += item.bytes;
        println!(
            "  {}  {}",
            padded(&human_bytes(item.bytes), 10),
            abbreviated(&item.path, home)
        );
    }
    println!();
    println!(
        "{} {} items, {}. Nothing was changed.",
        color("1", "Dry run:"),
        result.planned.len(),
        human_bytes(bytes)
    );
    println!(
        "{}",
        color(
            "2",
            "Re-run with --apply --yes to move them to the Trash (or add --permanent to delete)."
        )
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
        println!("{}: nothing found.", title);
        return;
    }

    let mut sorted = artifacts.to_vec();
    sorted.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    let total: i64 = sorted.iter().map(|artifact| artifact.bytes).sum();
    let selected: Vec<&Artifact> = sorted
        .iter()
        .filter(|artifact| artifact.autoselect || include_caution)
        .collect();
    let selected_bytes: i64 = selected.iter().map(|artifact| artifact.bytes).sum();

    println!(
        "{} {}",
        color("1;36", title),
        color(
            "2",
            &format!("— {}, {} items", human_bytes(total), sorted.len())
        )
    );

    for artifact in sorted.iter().take(limit) {
        let marker = if artifact.autoselect {
            color("32", "●")
        } else {
            color("33", "○")
        };
        let detail = if artifact.detail.is_empty() {
            artifact.group.clone()
        } else {
            format!("{} · {}", artifact.group, artifact.detail)
        };
        println!(
            "  {} {}  {}",
            marker,
            padded(&human_bytes(artifact.bytes), 10),
            abbreviated(&artifact.path, home)
        );
        println!("      {}", color("2", &detail));
    }
    if sorted.len() > limit {
        println!(
            "  {}",
            color(
                "2",
                &format!(
                    "… and {} more (use --json for the full list)",
                    sorted.len() - limit
                )
            )
        );
    }

    println!();
    println!(
        "{} {} across {} items",
        color("1", "Selected:"),
        human_bytes(selected_bytes),
        selected.len()
    );
    if selected.len() < sorted.len() && !include_caution {
        println!(
            "{}",
            color(
                "2",
                &format!(
                    "{} items need --include-caution.",
                    sorted.len() - selected.len()
                )
            )
        );
    }
}

fn print_artifact_run(title: &str, artifacts: &[Artifact], run: &ArtifactRun, home: &Path) {
    if run.apply {
        let targets = run.result.moved_to_trash.len() + run.result.deleted.len();
        if targets == 0 {
            println!("Nothing selected.");
            if !run.include_caution && artifacts.iter().any(|artifact| !artifact.autoselect) {
                println!(
                    "{}",
                    color("2", "Pass --include-caution to include review items.")
                );
            }
            for failure in run.result.skipped.iter().take(10) {
                println!(
                    "  {} — {}",
                    color("33", &abbreviated(&failure.path, home)),
                    failure.reason
                );
            }
            return;
        }
        println!("{}", color("1", &format!("Cleaned {} items", targets)));
        if run.result.reclaimed_bytes() > 0 {
            println!("  Reclaimed: {}", human_bytes(run.result.reclaimed_bytes()));
        }
        if !run.result.moved_to_trash.is_empty() {
            println!(
                "  Moved to Trash: {}",
                human_bytes(run.result.trashed_bytes())
            );
            println!("{}", color("2", "  Empty the Trash to reclaim that space."));
        }
        if !run.result.skipped.is_empty() {
            println!("  Skipped: {}", run.result.skipped.len());
            for failure in run.result.skipped.iter().take(10) {
                println!(
                    "    {} — {}",
                    color("33", &abbreviated(&failure.path, home)),
                    failure.reason
                );
            }
        }
        if !run.result.failed.is_empty() {
            println!("  Failed: {}", run.result.failed.len());
            for failure in run.result.failed.iter().take(10) {
                println!(
                    "    {} — {}",
                    color("31", &abbreviated(&failure.path, home)),
                    failure.reason
                );
            }
        }
    } else {
        print_artifacts(artifacts, title, home, run.include_caution, 50);
        println!();
        let planned_bytes: i64 = run
            .result
            .planned
            .iter()
            .map(|artifact| artifact.bytes)
            .sum();
        println!(
            "{} {} items, {}. Nothing was changed.",
            color("1", "Dry run:"),
            run.result.planned.len(),
            human_bytes(planned_bytes)
        );
        println!(
            "{}",
            color(
                "2",
                "Re-run with --apply --yes to move them to the Trash (or add --permanent to delete)."
            )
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

    let file = match mode {
        config::Mode::Clean => paths.whitelist(),
        config::Mode::Optimize => paths.optimize_whitelist(),
    };
    println!(
        "{} {}",
        color("1;36", &format!("Whitelist ({})", mode.name())),
        color("2", &file.to_string_lossy())
    );
    if whitelist.patterns.is_empty() {
        println!("  {}", color("2", "empty — nothing is protected"));
    }
    for pattern in &whitelist.patterns {
        println!("  {}", pattern);
    }
    for warning in &whitelist.warnings {
        println!("  {}", color("33", &format!("skipped {}", warning)));
    }
    Ok(None)
}

fn status_command(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--watch") {
        return status_watch(args);
    }
    let report = status::collect();
    if args.has("--json") {
        print_json(&report)?;
        return Ok(0);
    }
    print_status_report(&report);
    Ok(0)
}

fn status_watch(args: &ParsedArgs) -> Result<i32, CliError> {
    let interval = match args.last_value("--interval") {
        Some(raw) => match raw.parse::<f64>() {
            Ok(value) if value.is_finite() && value >= 0.05 && value <= 86_400.0 => value,
            _ => {
                return Err(CliError::new(
                    "--interval expects seconds between 0.05 and 86400",
                    2,
                ))
            }
        },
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
    let json = args.has("--json");
    let mut seen: HashSet<i32> = HashSet::new();
    let mut emitted = 0usize;
    loop {
        let report = status::collect();
        let alerts = watch_alerts(&report, &mut seen);
        if json {
            let mut value = serde_json::to_value(&report)
                .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
            if !alerts.is_empty() {
                value["alerts"] = serde_json::to_value(&alerts)
                    .map_err(|error| CliError::new(format!("could not encode JSON: {}", error), 1))?;
            }
            print_json_line(&value)?;
        } else {
            print_status_report(&report);
            for alert in &alerts {
                println!(
                    "  {} pid {} {} · {:.0}% CPU · {}",
                    color("1;33", "ALERT"),
                    alert.pid,
                    alert.name,
                    alert.cpu,
                    human_bytes(alert.memory_bytes as i64)
                );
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

    println!(
        "{} {}",
        color("1;36", &format!("{} · {}", report.hostname, report.platform)),
        color(
            "2",
            &format!(
                "· up {} · {} processes",
                duration(report.uptime_seconds),
                report.processes
            )
        )
    );
    let health = report.health_score;
    let tone = if health >= 80 {
        "1;32"
    } else if health >= 60 {
        "33"
    } else {
        "1;31"
    };
    println!(
        "{} {}",
        color(tone, &format!("Health {}/100", health)),
        color("2", &report.health_message)
    );
    println!();

    println!(
        "  {}  {:5.1}% used  (user {:.0}%, system {:.0}%)  {} cores",
        color("1", "CPU   "),
        report.cpu.usage_percent,
        report.cpu.user_percent,
        report.cpu.system_percent,
        report.cpu.cores
    );
    println!(
        "  {}  {:.2} {:.2} {:.2}",
        color("1", "Load  "),
        report.cpu.load_average[0],
        report.cpu.load_average[1],
        report.cpu.load_average[2]
    );
    println!(
        "  {}  {} of {} used ({:.0}%) · {} free · {} wired · {} compressed",
        color("1", "Memory"),
        human_bytes(report.memory.used_bytes as i64),
        human_bytes(report.memory.total_bytes as i64),
        report.memory.used_percent,
        human_bytes(report.memory.free_bytes as i64),
        human_bytes(report.memory.wired_bytes as i64),
        human_bytes(report.memory.compressed_bytes as i64)
    );
    println!(
        "  {}  {}",
        color("1", "Pres. "),
        report.memory.pressure
    );
    if report.memory.swap_total_bytes > 0 {
        println!(
            "  {}  {} of {} used",
            color("1", "Swap  "),
            human_bytes(report.memory.swap_used_bytes as i64),
            human_bytes(report.memory.swap_total_bytes as i64)
        );
    }
    for disk in &report.disks {
        println!(
            "  {}  {} of {} used ({:.0}%) · {} available on {}",
            color("1", "Disk  "),
            human_bytes(disk.used_bytes as i64),
            human_bytes(disk.total_bytes as i64),
            disk.used_percent,
            human_bytes(disk.available_bytes as i64),
            disk.mount
        );
    }
    println!(
        "  {}  {} received, {} sent · {}",
        color("1", "Net   "),
        human_bytes(report.network.received_bytes as i64),
        human_bytes(report.network.sent_bytes as i64),
        if report.network.interfaces.is_empty() {
            "no interfaces".to_string()
        } else {
            report.network.interfaces.join(", ")
        }
    );
    if let Some(battery) = &report.battery {
        let state = if battery.charging {
            "charging"
        } else if battery.on_ac {
            "on power"
        } else {
            "on battery"
        };
        let condition = battery
            .condition
            .as_deref()
            .map(|value| format!(" · {}", value))
            .unwrap_or_default();
        println!(
            "  {}  {}% · {}{}",
            color("1", "Batt. "),
            battery.percent,
            state,
            condition
        );
    }

    if !report.top_processes.is_empty() {
        println!();
        println!("{}", color("1;36", "Top processes"));
        for process in &report.top_processes {
            println!(
                "  {:>5}  {:>5.1}%  {:>10}  {}",
                process.pid,
                process.cpu,
                human_bytes(process.memory_bytes as i64),
                process.name
            );
        }
    }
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
    let report = history::History::read(&paths, limit);

    if args.has("--json") {
        print_json(&report)?;
        return Ok(0);
    }

    println!(
        "{} {}",
        color("1;36", "History"),
        color("2", &format!("— {} sessions", report.sessions.len()))
    );
    if report.sessions.is_empty() {
        println!("  {}", color("2", "nothing recorded yet"));
    }
    for session in &report.sessions {
        let actions = session_actions(session);
        println!(
            "  {}  {}  {}  {}",
            session.started_at,
            color("1", &pad_right(&session.command, 18)),
            color("2", &format!("{:>10}", session.size)),
            if actions.is_empty() {
                color("2", "no file actions")
            } else {
                actions
            }
        );
        if !session.ended_at.is_empty() && session.ended_at != session.started_at {
            println!(
                "      {}",
                color(
                    "2",
                    &format!(
                        "ended {} · {} items · {} operations",
                        session.ended_at, session.items, session.operation_count
                    )
                )
            );
        }
    }
    if !report.deletions.is_empty() {
        println!();
        println!("{}", color("1;36", "Deletions"));
        for deletion in &report.deletions {
            println!(
                "  {}  {}  {}  {:>8}  {}",
                deletion.timestamp,
                pad_right(&deletion.mode, 8),
                pad_right(&deletion.status, 16),
                deletion
                    .size_kb
                    .map(|kb| human_bytes(kb * 1024))
                    .unwrap_or_else(|| "unknown".to_string()),
                deletion.path
            );
        }
    }
    println!();
    println!(
        "{}",
        color("2", &format!("operations: {}", report.logs.operations))
    );
    println!(
        "{}",
        color("2", &format!("deletions:  {}", report.logs.deletions))
    );
    Ok(0)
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
        None => {
            println!("usage: maclean completion <bash|zsh|fish> [--json]");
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
    println!("{}", color("1;36", "Touch ID for sudo"));
    let (mark, tone, text) = if !status.supported {
        ("○", "33", "this Mac does not report a Touch ID sensor".to_string())
    } else if status.enabled_in_sudo_local {
        (
            "●",
            "1;32",
            format!(
                "enabled in {}",
                "/etc/pam.d/sudo_local"
            ),
        )
    } else if status.enabled_in_sudo {
        (
            "●",
            "1;32",
            "enabled in /etc/pam.d/sudo (legacy location)".to_string(),
        )
    } else {
        ("○", "33", "not configured".to_string())
    };
    println!("  {} {}", color(tone, mark), text);
    println!(
        "  {} {}",
        color("2", "sudo_local:"),
        if status.sudo_local_exists {
            "present"
        } else {
            "absent"
        }
    );
    println!(
        "  {}",
        color(
            "2",
            "Read-only. `maclean touchid enable|disable` changes /etc/pam.d/sudo_local only."
        )
    );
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
    ]
    .into_iter()
    .map(|(id, title, detail)| OptimizeTask {
        id: id.to_string(),
        title: title.to_string(),
        detail: detail.to_string(),
        available: true,
    })
    .collect()
}

fn optimize_command(args: &ParsedArgs) -> Result<i32, CliError> {
    let home = home_directory();
    let Some(whitelist) = whitelist_for(args, config::Mode::Optimize, &home)? else {
        return Ok(0);
    };

    if args.has("--flush-dns") {
        if !args.has("--yes") {
            return Err(CliError::new("--flush-dns requires --yes", 2));
        }
        let output = performance::flush_dns();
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
        if args.has("--json") {
            print_json(&serde_json::json!({ "output": output }))?;
        } else {
            println!("{}", output);
        }
        return Ok(0);
    }

    let tasks = optimize_tasks();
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
        }))?;
        return Ok(0);
    }

    println!(
        "{} {}",
        color("1;36", "Optimize"),
        color(
            "2",
            if args.has("--apply") {
                "— maintenance tasks"
            } else {
                "— preview (nothing is changed without --apply --yes)"
            }
        )
    );
    for task in &tasks {
        println!("  {} {}", color("32", "●"), pad_right(&task.title, 24));
        println!("      {}", color("2", &task.detail));
    }

    println!();
    println!(
        "{} {}",
        color("1;36", "Login items"),
        color("2", &format!("— {} broken of {}", broken.len(), startup.len()))
    );
    if broken.is_empty() {
        println!("  {}", color("2", "none"));
    }
    for item in broken.iter().take(20) {
        println!("  {} {}", color("33", "!"), item.label);
        println!("      {}", color("2", &item.path));
    }

    println!();
    println!(
        "{} {}",
        color("1;36", "Local snapshots"),
        color("2", &format!("— {}", snapshots.len()))
    );
    if snapshots.is_empty() {
        println!("  {}", color("2", "none"));
    }
    for snapshot in snapshots.iter().take(10) {
        println!("  {}", snapshot);
    }

    if let Some(memory) = &memory {
        println!();
        println!(
            "{} {} total · {} free · {} wired · {} compressed",
            color("1;36", "Memory"),
            human_bytes(memory.total_bytes as i64),
            human_bytes(memory.free_bytes as i64),
            human_bytes(memory.wired_bytes as i64),
            human_bytes(memory.compressed_bytes as i64)
        );
    }

    println!();
    println!(
        "{}",
        color(
            "2",
            "Flush DNS with: maclean optimize --flush-dns --yes"
        )
    );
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
    let artifacts = config::filter_artifacts(
        disk_images::scan_extensions(
            &home,
            Some(installer_roots(&home)),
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
        println!(
            "{}",
            color(
                "2",
                "Dry run: nothing was changed. Re-run with --apply --yes to thin them."
            )
        );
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
    let purge = config::PurgePaths::load(&paths, &home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    let defaults = config::default_purge_roots(&home);
    let roots = purge.roots(&defaults);

    if args.has("--json") {
        print_json(&serde_json::json!({
            "config": paths.purge_paths(),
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
    Ok(0)
}

fn help_text() -> String {
    format!(
        "maclean {} — a safe, open-source macOS cleaner

USAGE
  maclean scan  [--category <list>] [--min-size <MB>] [--json] [--verbose | --trace]
  maclean leftovers [--json]
  maclean clean [--apply --yes] [--permanent] [--include-caution]
                [--category <list>] [--min-size <MB>] [--json]
  maclean uninstall <app> [--apply --yes] [--permanent] [--include-caution] [--force] [--json]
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
  maclean system [--json]
  maclean system --apply --yes --permanent [--include <kind>]... [--json]
  maclean system --thin <arch> [--no-resign] [--apply --yes] [--json]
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
  maclean status [--json] [--watch [--interval <seconds>] [--count <n>]]
  maclean history [--json] [--limit <n>]
  maclean purge [--paths] [--include-empty] [--dry-run] [--yes] [--json]
  maclean installer [--dry-run] [--apply --yes] [--json]
  maclean slim [--dry-run] [--apply --yes] [--no-resign] [--json]
  maclean touchid [status|enable|disable] [--dry-run] [--yes] [--json]
  maclean completion bash|zsh|fish [--json]
  maclean uninstall --list [--json]

  Running `maclean` with no arguments on a terminal opens the interactive
  menu. Colour is off for pipes and when NO_COLOR is set. --dry-run always
  wins over --apply. The whitelist, whitelist_optimize and purge_paths files
  under ~/.config/mole are read in Mole's format.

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
  Items are moved to the Trash by default; --permanent deletes immediately.
  Trash contents are always deleted permanently.
  Symbolic links, protected system paths and unknown rules are refused.

EXAMPLES
  maclean scan
  maclean scan --category dev --min-size 50
  maclean clean
  maclean clean --apply --yes
  maclean clean --category system --apply --yes --permanent
  maclean purge --path ~/Projects
  maclean scan --json | jq '.items[0]'",
        VERSION
    )
}

fn print_help() {
    println!("{}", help_text());
}

fn home_directory() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn run(raw: &[String]) -> Result<i32, CliError> {
    let program = invoked_name();
    let mole_entry = mole_compat::is_mole_entry(Path::new(&program));
    let (arguments, forced_dry_run) = mole_compat::apply_dry_run_precedence(raw);
    let args = ParsedArgs::parse(&arguments)?;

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

    if args.has("--help") || args.command.as_deref() == Some("help") {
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
    if args.command.is_none() && args.flags.is_empty() && args.values.is_empty() {
        if tui::stdin_is_tty() && tui::stdout_is_tty() {
            return interactive(&program);
        }
        if mole_entry {
            println!("{}", mole_compat::help(&program, VERSION));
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
    Ok(code)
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
    )
}

fn interactive(program: &str) -> Result<i32, CliError> {
    classic_interactive(program)
}

fn classic_interactive(program: &str) -> Result<i32, CliError> {
    let entries = interactive::menu();
    let items: Vec<tui::MenuItem> = entries.iter().map(|(_, item)| item.clone()).collect();
    loop {
        let selection = match tui::choose(program, "a safe macOS cleaner", &items) {
            Ok(selection) => selection,
            Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
        };
        let Some(index) = selection else {
            return Ok(0);
        };
        let action = entries[index].0;
        if action == interactive::Action::Quit {
            return Ok(0);
        }
        let code = run_menu_action(program, action)?;
        if code != 0 {
            eprintln!("{} exited with status {}", program, code);
        }
        if !tui::stdin_is_tty() {
            return Ok(code);
        }
        print!(
            "{}",
            tui::paint(
                tui::color_enabled(),
                tui::Tone::Dim,
                "\nPress Enter to return to the menu. "
            )
        );
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}

fn run_menu_action(program: &str, action: interactive::Action) -> Result<i32, CliError> {
    match action {
        interactive::Action::Help => {
            println!("{}", mole_compat::help(program, VERSION));
            Ok(0)
        }
        interactive::Action::Completion => {
            println!("usage: {} completion <bash|zsh|fish>", program);
            Ok(0)
        }
        interactive::Action::Clean => interactive_clean(),
        interactive::Action::Installer => interactive_installer(),
        interactive::Action::Purge => interactive_purge(),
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

/// Cleans through the same rules as `clean --apply --yes`: a selection list,
/// an explicit confirmation, and a summary of what happened.
fn interactive_clean() -> Result<i32, CliError> {
    let home = home_directory();
    let whitelist = interactive::whitelist(config::Mode::Clean, &home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    let spinner = tui::Spinner::start("Scanning for junk…");
    let scanner = JunkScanner::new(home.clone(), true, 500 * 1024 * 1024);
    let report = scanner.scan_with(ScanOptions {
        categories: None,
        min_bytes: 0,
        rules: None,
        observer: None,
        is_cancelled: None,
    });
    spinner.stop();

    let mut items = report.items.clone();
    items.sort_by_key(|item| std::cmp::Reverse(item.bytes));
    let items = config::filter_items(items, &whitelist);
    if items.is_empty() {
        println!("Nothing to clean.");
        return Ok(0);
    }

    let total: i64 = items.iter().map(|item| item.bytes).sum();
    let choices = interactive::junk_choices(&items);
    let picked = match tui::choose_many(
        "Clean",
        &format!("{} items · {}", items.len(), human_bytes(total)),
        &choices,
    ) {
        Ok(Some(picked)) => picked,
        Ok(None) => {
            println!("Cancelled. Nothing was changed.");
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };

    let selection = interactive::pick_items(&items, &picked);
    if selection.is_empty() {
        println!("Nothing selected. Nothing was changed.");
        return Ok(0);
    }

    let options = CleanOptions {
        apply: false,
        permanent: false,
        include_caution: true,
        categories: None,
    };
    let cleaner = Cleaner::new(home.clone(), true);
    let preview = cleaner.clean(&selection, &options);
    let preview_bytes: i64 = preview.planned.iter().map(|item| item.bytes).sum();
    println!();
    println!(
        "{} {} across {} item(s)",
        color("1", "Selected:"),
        human_bytes(preview_bytes),
        preview.planned.len()
    );

    let mut lines: Vec<String> = preview
        .planned
        .iter()
        .take(8)
        .map(|item| abbreviated(&item.path, &home))
        .collect();
    if preview.planned.len() > 8 {
        lines.push(format!("… and {} more", preview.planned.len() - 8));
    }
    lines.push("They will be moved to the Trash, so they can be recovered.".to_string());
    let confirmed = tui::confirm("Move these items to the Trash?", &lines)
        .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
    if !confirmed {
        return Ok(0);
    }

    let apply_options = CleanOptions {
        apply: true,
        ..options
    };
    let result = cleaner.clean(&selection, &apply_options);
    println!();
    println!(
        "{}",
        color(
            "1",
            &format!(
                "Cleaned {} item(s)",
                result.moved_to_trash.len() + result.deleted.len()
            )
        )
    );
    if !result.moved_to_trash.is_empty() {
        println!(
            "  Moved to Trash: {}",
            human_bytes(result.trashed_bytes())
        );
        println!("{}", color("2", "  Empty the Trash to reclaim that space."));
    }
    if !result.deleted.is_empty() {
        println!("  Deleted: {}", human_bytes(result.reclaimed_bytes()));
    }
    if !result.skipped.is_empty() {
        println!("  Skipped: {}", result.skipped.len());
    }
    if !result.failed.is_empty() {
        println!("  Failed: {}", result.failed.len());
        for failure in result.failed.iter().take(10) {
            println!(
                "    {} — {}",
                abbreviated(&failure.path, &home),
                failure.reason
            );
        }
    }

    record_history("clean", &result);

    Ok(if result.failed.is_empty() { 0 } else { 1 })
}

fn record_history(command: &str, result: &CleanResult) {
    let paths = history::LogPaths::from_environment();
    let Ok(mut session) = history::Session::start(&paths, command, false, Date::now()) else {
        return;
    };
    for item in &result.moved_to_trash {
        session.log(
            history::Action::Trashed,
            &item.path,
            "",
            item.bytes,
            Date::now(),
        );
        session.log_deletion("trash", "ok", &item.path, item.bytes, Date::now());
    }
    for item in &result.deleted {
        session.log(
            history::Action::Removed,
            &item.path,
            "",
            item.bytes,
            Date::now(),
        );
        session.log_deletion("permanent", "ok", &item.path, item.bytes, Date::now());
    }
    for failure in &result.skipped {
        session.log(history::Action::Skipped, &failure.path, &failure.reason, 0, Date::now());
    }
    for failure in &result.failed {
        session.log(history::Action::Failed, &failure.path, &failure.reason, 0, Date::now());
    }
    let _ = session.finish(Date::now());
}

fn interactive_installer() -> Result<i32, CliError> {
    let home = home_directory();
    let spinner = tui::Spinner::start("Looking for installer files…");
    let artifacts = disk_images::scan(&home, Some(installer_roots(&home)), 0, 0);
    spinner.stop();
    if artifacts.is_empty() {
        println!("No installer files found.");
        return Ok(0);
    }
    interactive_artifacts("Installer files", artifacts, &home)
}

fn interactive_purge() -> Result<i32, CliError> {
    let home = home_directory();
    let paths = config::ConfigPaths::from_environment();
    let purge = config::PurgePaths::load(&paths, &home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    let roots = purge.roots(&config::default_purge_roots(&home));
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
        println!("No rebuildable project artifacts found.");
        return Ok(0);
    }
    interactive_artifacts("Project build files", artifacts, &home)
}

fn interactive_artifacts(
    title: &str,
    artifacts: Vec<Artifact>,
    home: &Path,
) -> Result<i32, CliError> {
    let whitelist = interactive::whitelist(config::Mode::Clean, home)
        .map_err(|error| CliError::new(format!("{}; refusing to continue", error), 2))?;
    let mut artifacts = artifacts;
    artifacts.sort_by_key(|artifact| std::cmp::Reverse(artifact.bytes));
    let artifacts = config::filter_artifacts(artifacts, &whitelist);
    if artifacts.is_empty() {
        println!("Nothing to remove.");
        return Ok(0);
    }

    let total: i64 = artifacts.iter().map(|artifact| artifact.bytes).sum();
    let choices = interactive::artifact_choices(&artifacts);
    let picked = match tui::choose_many(
        title,
        &format!("{} items · {}", artifacts.len(), human_bytes(total)),
        &choices,
    ) {
        Ok(Some(picked)) => picked,
        Ok(None) => {
            println!("Cancelled. Nothing was changed.");
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };

    let selection = interactive::pick_artifacts(&artifacts, &picked);
    if selection.is_empty() {
        println!("Nothing selected. Nothing was changed.");
        return Ok(0);
    }

    let cleaner = ArtifactCleaner::new(home.to_path_buf());
    let preview = cleaner.clean(&selection, false, false, true);
    let confirmation = interactive::confirmation(title, &preview, false);
    let confirmed = tui::confirm(&confirmation.title, &confirmation.lines)
        .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?;
    if !confirmed {
        return Ok(0);
    }

    let result = cleaner.clean(&selection, true, false, true);
    println!();
    for line in interactive::summary(true, &result) {
        println!("  {}", line);
    }
    for failure in result.failed.iter().take(10) {
        println!(
            "  {} — {}",
            color("31", &abbreviated(&failure.path, home)),
            failure.reason
        );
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
        println!("No applications found.");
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
    let index = match tui::choose("Uninstall", "choose an application", &entries) {
        Ok(Some(index)) => index,
        Ok(None) => {
            println!("Cancelled. Nothing was changed.");
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };

    let app = &sorted[index];
    let spinner = tui::Spinner::start(&format!("Collecting files for {}…", app.name));
    let artifacts = uninstaller::plan(app, &home);
    spinner.stop();
    if artifacts.is_empty() {
        println!("Nothing found to remove for {}.", app.name);
        return Ok(0);
    }
    interactive_artifacts(&format!("Uninstall {}", app.name), artifacts, &home)
}

fn main() {
    // Rust ignores SIGPIPE, which turns `maclean … | head` into a panic. Unix
    // tools are expected to die quietly when their reader goes away.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match run(&raw) {
        Ok(code) => {
            if code != 0 {
                std::process::exit(code);
            }
        }
        Err(error) => {
            if raw.iter().any(|argument| argument == "--json") {
                let payload = serde_json::json!({"error": error.message, "code": error.code});
                if let Ok(text) = serde_json::to_string(&payload) {
                    eprintln!("{}", text);
                } else {
                    eprintln!("{}: {}", invoked_name(), error.message);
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
