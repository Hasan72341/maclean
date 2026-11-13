use maclean_core::artifact::{Artifact, ArtifactCleanResult, ArtifactCleaner};
use maclean_core::cleaner::{CleanOptions, CleanResult, Cleaner};
use maclean_core::date::Date;
use maclean_core::json;
use maclean_core::leftovers;
use maclean_core::models::{JunkCategory, JunkItem, Risk, ScanReport};
use maclean_core::rule_book::RuleBook;
use maclean_core::rules::{self, RuleOrigin};
use maclean_core::scanner::{JunkScanner, ScanEvent, ScanOptions};
use maclean_core::system_registry::SystemRegistry;
use maclean_core::{app_catalog, cloud, disk_images, project_artifacts, uninstaller, updates};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::io::Write;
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

const VALUE_FLAGS: [&str; 25] = [
    "--category",
    "--categories",
    "--min-size",
    "--remove",
    "--path",
    "--depth",
    "--top",
    "--older-than",
    "--max-distance",
    "--profile",
    "--yara-rules",
    "--clamav-db",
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

fn apps_command(args: &ParsedArgs) -> Result<i32, CliError> {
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
    let artifacts = project_artifacts::scan(project_artifacts::ProjectScanOptions {
        home: home.clone(),
        roots,
        recent_days,
        min_bytes,
        max_depth: 8,
        git: project_artifacts::GitProbe::executable(),
        progress: None,
        is_cancelled: None,
    });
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

fn print_help() {
    println!(
        "maclean {} — a safe, open-source macOS cleaner

USAGE
  maclean scan  [--category <list>] [--min-size <MB>] [--json] [--verbose | --trace]
  maclean leftovers [--json]
  maclean clean [--apply --yes] [--permanent] [--include-caution]
                [--category <list>] [--min-size <MB>] [--json]
  maclean uninstall <app> [--apply --yes] [--permanent] [--include-caution] [--force] [--json]
  maclean diskimages [--min-size <MB>] [--older-than <days>]
                     [--apply --yes] [--permanent] [--include-caution] [--json]
  maclean purge [--path <dir>]... [--recent-days <n>] [--min-size <MB>]
                [--apply --yes] [--permanent] [--include-caution] [--json]
  maclean cloud [--min-size <MB>] [--json]
  maclean updates [--json]
  maclean apps  [--unused-days <n>] [--json]
  maclean rules [--json]
  maclean help
  maclean version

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
    );
}

fn home_directory() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn run(raw: &[String]) -> Result<i32, CliError> {
    let args = ParsedArgs::parse(raw)?;

    if args.has("--help") || args.command.as_deref() == Some("help") || args.command.is_none() {
        print_help();
        return Ok(0);
    }

    let code = match args.command.as_deref() {
        Some("version") | Some("--version") => {
            println!("maclean {}", VERSION);
            0
        }
        Some("scan") => scan_command(&args)?,
        Some("clean") => clean_command(&args)?,
        Some("apps") => apps_command(&args)?,
        Some("rules") => rules_command(&args)?,
        Some("leftovers") => leftovers_command(&args)?,
        Some("uninstall") => uninstall_command(&args)?,
        Some("diskimages") => disk_images_command(&args)?,
        Some("purge") => purge_command(&args)?,
        Some("cloud") => cloud_command(&args)?,
        Some("updates") => updates_command(&args)?,
        Some(command) => {
            return Err(CliError::new(
                format!("unknown command '{}'. Try `maclean help`.", command),
                2,
            ))
        }
        None => 0,
    };
    Ok(code)
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    match run(&raw) {
        Ok(code) => {
            if code != 0 {
                std::process::exit(code);
            }
        }
        Err(error) => {
            eprintln!("maclean: {}", error.message);
            std::process::exit(error.code);
        }
    }
}
