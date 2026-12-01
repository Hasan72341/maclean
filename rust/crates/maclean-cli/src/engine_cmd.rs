//! Commands the app drives the engine with: a scan that reports what it is
//! doing as it goes, and the rule book, read and edited.
//!
//! Everything here is JSON in and JSON out. The app never scans or changes a
//! rule itself; it starts this binary and shows what comes back.

use super::{
    home_directory, parse_categories, parse_min_bytes, print_json, CliError, FailurePayload,
    ParsedArgs, RemoveItemsPayload,
};
use maclean_core::models::{JunkCategory, JunkItem, Risk};
use maclean_core::rule_book::{CustomRule, RuleBook, RuleOverride};
use maclean_core::rules::{self, JunkRule, Location, RuleMode, RuleOrigin, RuleRoots};
use maclean_core::scanner::{JunkScanner, ScanEvent, ScanOptions, SkipReason};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

// MARK: - Scan events

/// One line of a scan's event stream.
#[derive(Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum EventLine<'a> {
    #[serde(rename_all = "camelCase")]
    RuleStarted {
        #[serde(rename = "ruleID")]
        rule_id: &'a str,
        title: &'a str,
        category: JunkCategory,
        roots: usize,
    },
    #[serde(rename_all = "camelCase")]
    RuleSkipped {
        #[serde(rename = "ruleID")]
        rule_id: &'a str,
        title: &'a str,
        reason: &'a str,
    },
    #[serde(rename_all = "camelCase")]
    RootMissing {
        #[serde(rename = "ruleID")]
        rule_id: &'a str,
        path: &'a str,
    },
    #[serde(rename_all = "camelCase")]
    RootEntered {
        #[serde(rename = "ruleID")]
        rule_id: &'a str,
        path: &'a str,
        entries: usize,
    },
    #[serde(rename_all = "camelCase")]
    Measuring {
        #[serde(rename = "ruleID")]
        rule_id: &'a str,
        path: &'a str,
    },
    #[serde(rename_all = "camelCase")]
    EntrySkipped {
        #[serde(rename = "ruleID")]
        rule_id: &'a str,
        path: &'a str,
        reason: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        minimum: Option<i64>,
    },
    ItemFound {
        item: &'a JunkItem,
    },
    #[serde(rename_all = "camelCase")]
    RuleFinished {
        #[serde(rename = "ruleID")]
        rule_id: &'a str,
        title: &'a str,
        items: i64,
        files: i64,
        bytes: i64,
        examined: i64,
        seconds: f64,
    },
    Cancelled,
    /// The last line: everything found, as the scan reports it.
    #[serde(rename_all = "camelCase")]
    Report {
        items: &'a [JunkItem],
        total_bytes: i64,
        total_files: i64,
    },
}

fn event_line(event: &ScanEvent) -> EventLine<'_> {
    match event {
        ScanEvent::RuleStarted {
            rule_id,
            title,
            category,
            roots,
        } => EventLine::RuleStarted {
            rule_id,
            title,
            category: *category,
            roots: *roots,
        },
        ScanEvent::RuleSkipped {
            rule_id,
            title,
            reason,
        } => EventLine::RuleSkipped {
            rule_id,
            title,
            reason,
        },
        ScanEvent::RootMissing { rule_id, path } => EventLine::RootMissing { rule_id, path },
        ScanEvent::RootEntered {
            rule_id,
            path,
            entries,
        } => EventLine::RootEntered {
            rule_id,
            path,
            entries: *entries,
        },
        ScanEvent::Measuring { rule_id, path } => EventLine::Measuring { rule_id, path },
        ScanEvent::EntrySkipped {
            rule_id,
            path,
            reason,
        } => {
            let (reason, minimum) = match reason {
                SkipReason::Excluded => ("excluded", None),
                SkipReason::Claimed => ("claimed", None),
                SkipReason::SymbolicLink => ("symbolicLink", None),
                SkipReason::Empty => ("empty", None),
                SkipReason::BelowMinimum(bytes) => ("belowMinimum", Some(*bytes)),
                SkipReason::TimeLimit => ("timeLimit", None),
                SkipReason::Unreadable => ("unreadable", None),
                SkipReason::TooRecent => ("tooRecent", None),
            };
            EventLine::EntrySkipped {
                rule_id,
                path,
                reason,
                minimum,
            }
        }
        ScanEvent::ItemFound(item) => EventLine::ItemFound { item },
        ScanEvent::RuleFinished {
            rule_id,
            title,
            items,
            files,
            bytes,
            examined,
            seconds,
        } => EventLine::RuleFinished {
            rule_id,
            title,
            items: *items,
            files: *files,
            bytes: *bytes,
            examined: *examined,
            seconds: *seconds,
        },
        ScanEvent::Cancelled => EventLine::Cancelled,
    }
}

/// A rule to scan with that is not in the rule book as it stands: a custom
/// rule being written, or a built-in rule with edits not saved yet. With only
/// an id, the rule as the book has it, switched off or not.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Draft {
    #[serde(default)]
    custom: Option<CustomRule>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default, rename = "override")]
    override_value: Option<RuleOverride>,
}

pub(crate) fn read_stdin() -> Result<String, CliError> {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| CliError::new(format!("could not read standard input: {}", error), 2))?;
    Ok(input)
}

fn draft_rule(input: &str) -> Result<JunkRule, CliError> {
    let draft: Draft = serde_json::from_str(input)
        .map_err(|error| CliError::new(format!("invalid rule draft: {}", error), 2))?;
    let home = home_directory();
    if let Some(mut custom) = draft.custom {
        custom.relative_path = RuleBook::validate(&custom, &home)
            .map_err(|error| CliError::new(error.to_string(), 2))?;
        if custom.title.is_empty() {
            custom.title = "Draft rule".to_string();
        }
        return Ok(custom.junk_rule());
    }
    let Some(id) = draft.id else {
        return Err(CliError::new("a rule draft needs a custom rule or an id", 2));
    };
    match draft.override_value {
        Some(edits) => {
            let Some(base) = RuleBook::shared().bundled(&id) else {
                return Err(CliError::new(format!("No rule with id {}.", id), 2));
            };
            Ok(RuleBook::apply(Some(&edits), &base))
        }
        None => rules::resolved()
            .into_iter()
            .find(|rule| rule.id == id)
            .ok_or_else(|| CliError::new(format!("No rule with id {}.", id), 2)),
    }
}

fn parse_bytes(args: &ParsedArgs, flag: &str) -> Result<Option<i64>, CliError> {
    match args.last_value(flag) {
        None => Ok(None),
        Some(raw) => match raw.parse::<i64>() {
            Ok(bytes) if bytes >= 0 => Ok(Some(bytes)),
            _ => Err(CliError::new(
                format!("{} expects a non-negative number of bytes", flag),
                2,
            )),
        },
    }
}

/// `scan --events`: the scan, one JSON line per event as it happens, then the
/// report. Whoever reads the stream can stop the scan by ending this process;
/// what was found until then has already been sent.
pub fn scan_events(args: &ParsedArgs) -> Result<i32, CliError> {
    let categories = parse_categories(args)?;
    let min_bytes = match parse_bytes(args, "--min-bytes")? {
        Some(bytes) => bytes,
        None => parse_min_bytes(args)?,
    };
    let threshold = parse_bytes(args, "--large-bytes")?.unwrap_or(500 * 1024 * 1024);
    let draft = if args.has("--rule-draft") {
        Some(vec![draft_rule(&read_stdin()?)?])
    } else {
        None
    };

    let scanner = JunkScanner::new(home_directory(), true, threshold.max(1));
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, stdout.lock());
    let mut flushed = Instant::now();
    let report = {
        let mut observer = |event: &ScanEvent| {
            if serde_json::to_writer(&mut out, &event_line(event)).is_ok() {
                let _ = out.write_all(b"\n");
            }
            // Often enough for a live display, seldom enough to cost nothing.
            let boundary = matches!(
                event,
                ScanEvent::RuleStarted { .. } | ScanEvent::RuleFinished { .. } | ScanEvent::ItemFound(_)
            );
            if boundary || flushed.elapsed() >= Duration::from_millis(100) {
                let _ = out.flush();
                flushed = Instant::now();
            }
        };
        scanner.scan_with(ScanOptions {
            categories: categories.as_ref(),
            min_bytes,
            rules: draft,
            observer: Some(&mut observer),
            is_cancelled: None,
        })
    };
    let line = EventLine::Report {
        items: &report.items,
        total_bytes: report.total_bytes(),
        total_files: report.total_files(),
    };
    serde_json::to_writer(&mut out, &line)
        .map_err(|error| CliError::new(format!("could not encode the report: {}", error), 1))?;
    let _ = out.write_all(b"\n");
    let _ = out.flush();
    Ok(0)
}

// MARK: - Rule book

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
struct LocationWire {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    /// For "homeEach": every place under the home folder.
    #[serde(skip_serializing_if = "Option::is_none")]
    paths: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ModeWire {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    older_than_days: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleWire {
    id: String,
    title: String,
    category: JunkCategory,
    location: LocationWire,
    mode: ModeWire,
    excludes: Vec<String>,
    risk: Risk,
    autoselect: bool,
    requires_root: bool,
    scan_only: bool,
    origin: &'static str,
    enabled: bool,
}

/// One folder a rule looks in on this Mac, and what is there now.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RootWire {
    path: String,
    exists: bool,
    readable: bool,
    entries: usize,
}

/// The rule book as the app shows it: every rule, switched off or not, with
/// the edits and custom rules behind them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    book_path: String,
    rules: Vec<RuleWire>,
    /// The built-in rules as shipped, which an editor shows edits against.
    bundled: Vec<RuleWire>,
    overrides: HashMap<String, RuleOverride>,
    custom: Vec<CustomRule>,
}

fn rule_wire(rule: &JunkRule, book: &RuleBook) -> RuleWire {
    let location = match &rule.location {
        Location::Home(path) => LocationWire {
            kind: "home",
            path: Some(path.clone()),
            ..LocationWire::default()
        },
        Location::HomeEach(paths) => LocationWire {
            kind: "homeEach",
            paths: Some(paths.clone()),
            ..LocationWire::default()
        },
        Location::Absolute(path) => LocationWire {
            kind: "absolute",
            path: Some(path.clone()),
            ..LocationWire::default()
        },
        Location::VolumeTrashes => LocationWire {
            kind: "volumeTrashes",
            path: None,
            ..LocationWire::default()
        },
        Location::ContainerCaches => LocationWire {
            kind: "containerCaches",
            path: None,
            ..LocationWire::default()
        },
        Location::ContainerSubpath(path) => LocationWire {
            kind: "containerSubpath",
            path: Some(path.clone()),
            ..LocationWire::default()
        },
        Location::Tool(id) => LocationWire {
            kind: "tool",
            path: Some(id.clone()),
            ..LocationWire::default()
        },
    };
    let mode = match &rule.mode {
        RuleMode::Contents => ModeWire {
            kind: "contents",
            older_than_days: None,
        },
        RuleMode::Whole => ModeWire {
            kind: "whole",
            older_than_days: None,
        },
        RuleMode::LargeFiles(days) => ModeWire {
            kind: "largeFiles",
            older_than_days: *days,
        },
    };
    RuleWire {
        id: rule.id.clone(),
        title: rule.title.clone(),
        category: rule.category,
        location,
        mode,
        excludes: rule.excludes.clone(),
        risk: rule.risk,
        autoselect: rule.autoselect,
        requires_root: rule.requires_root,
        scan_only: rule.scan_only,
        origin: match rule.origin {
            RuleOrigin::Bundled => "bundled",
            RuleOrigin::Edited => "edited",
            RuleOrigin::Custom => "custom",
        },
        enabled: book.is_enabled(&rule.id),
    }
}

/// Where each of the named rules looks, by rule id.
fn rule_roots(ids: &str) -> HashMap<String, Vec<RootWire>> {
    let roots = RuleRoots::new(home_directory(), true);
    let resolved = rules::resolved();
    let mut out = HashMap::new();
    for id in ids.split(',').map(str::trim).filter(|id| !id.is_empty()) {
        let Some(rule) = resolved.iter().find(|rule| rule.id == id) else {
            continue;
        };
        let folders = roots
            .roots(rule)
            .into_iter()
            .map(|path| {
                let listing = std::fs::read_dir(&path);
                RootWire {
                    exists: path.exists(),
                    readable: listing.is_ok(),
                    entries: listing.map(|entries| entries.count()).unwrap_or(0),
                    path: path.to_string_lossy().into_owned(),
                }
            })
            .collect();
        out.insert(id.to_string(), folders);
    }
    out
}

fn catalog() -> Catalog {
    let book = RuleBook::shared();
    let file = book.snapshot();
    Catalog {
        book_path: book.url.to_string_lossy().into_owned(),
        rules: rules::resolved()
            .iter()
            .map(|rule| rule_wire(rule, book))
            .collect(),
        bundled: rules::bundled()
            .iter()
            .map(|rule| rule_wire(rule, book))
            .collect(),
        overrides: file.overrides,
        custom: file.custom,
    }
}

fn book_error(error: maclean_core::rule_book::RuleBookError) -> CliError {
    CliError::new(error.to_string(), 2)
}

fn parse<T: serde::de::DeserializeOwned>(input: &str, what: &str) -> Result<T, CliError> {
    serde_json::from_str(input).map_err(|error| CliError::new(format!("invalid {}: {}", what, error), 2))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Validated {
    relative_path: String,
}

/// The rule book for the app. `None` when the arguments ask for none of it.
///
/// A command that changes the book answers with the book as it then is, so
/// one call both makes the change and shows it.
pub fn rules(args: &ParsedArgs) -> Result<Option<i32>, CliError> {
    let book = RuleBook::shared();
    let home = home_directory();
    if args.has("--rule-validate") {
        let rule: CustomRule = parse(&read_stdin()?, "rule")?;
        let relative_path = RuleBook::validate(&rule, &home).map_err(book_error)?;
        print_json(&Validated { relative_path })?;
        return Ok(Some(0));
    }
    if let Some(ids) = args.last_value("--rule-roots") {
        print_json(&rule_roots(ids))?;
        return Ok(Some(0));
    }
    if args.has("--rule-export") {
        let text = book.export_data().map_err(book_error)?;
        println!("{}", text);
        return Ok(Some(0));
    }

    let mut changed = true;
    if let Some(id) = args.last_value("--rule-override") {
        let input = read_stdin()?;
        let edits: Option<RuleOverride> = if input.trim().is_empty() {
            None
        } else {
            parse(&input, "rule edits")?
        };
        book.set_override(edits, id).map_err(book_error)?;
    } else if let Some(id) = args.last_value("--rule-enable") {
        book.set_enabled(true, id).map_err(book_error)?;
    } else if let Some(id) = args.last_value("--rule-disable") {
        book.set_enabled(false, id).map_err(book_error)?;
    } else if let Some(id) = args.last_value("--rule-delete") {
        book.delete_custom(id).map_err(book_error)?;
    } else if args.has("--rule-upsert") {
        let rule: CustomRule = parse(&read_stdin()?, "rule")?;
        book.upsert(&rule, &home).map_err(book_error)?;
    } else if args.has("--rule-reset-edits") {
        book.reset_overrides().map_err(book_error)?;
    } else if args.has("--rule-reset-all") {
        book.reset_all().map_err(book_error)?;
    } else if args.has("--rule-import") {
        book.import_data(&read_stdin()?, &home).map_err(book_error)?;
    } else {
        changed = false;
    }
    if changed || (args.has("--json") && args.has("--detail")) {
        print_json(&catalog())?;
        return Ok(Some(0));
    }
    Ok(None)
}

// MARK: - Measuring

/// What one path holds.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SizeWire {
    path: String,
    exists: bool,
    bytes: i64,
    files: i64,
    is_directory: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    modified: Option<maclean_core::date::Date>,
    is_symbolic_link: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    device: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inode: Option<u64>,
}

/// A folder's entries, each measured.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderWire {
    path: String,
    readable: bool,
    /// How many entries the folder has; `entries` may hold fewer.
    count: usize,
    entries: Vec<SizeWire>,
}

fn size_wire(path: &std::path::Path) -> SizeWire {
    let size = maclean_core::file_sizer::measure(path);
    SizeWire {
        path: path.to_string_lossy().into_owned(),
        exists: std::fs::symlink_metadata(path).is_ok(),
        bytes: size.bytes,
        files: size.files,
        is_directory: size.is_directory,
        modified: size.modified,
        is_symbolic_link: size.is_symbolic_link,
        device: size.device,
        inode: size.inode,
    }
}

/// `measure`: the size of each path named in the JSON array on standard
/// input, in the order given. With `--entries` each path is a folder and the
/// answer is its entries, each measured (at most `--top` of them).
pub fn measure(args: &ParsedArgs) -> Result<i32, CliError> {
    let input = read_stdin()?;
    let mut paths: Vec<String> = if input.trim().is_empty() {
        Vec::new()
    } else {
        parse(&input, "path list")?
    };
    paths.extend(args.positionals.iter().cloned());
    if !args.has("--entries") {
        let sizes: Vec<SizeWire> = paths
            .iter()
            .map(|path| size_wire(std::path::Path::new(path)))
            .collect();
        print_json(&sizes)?;
        return Ok(0);
    }
    let limit = match args.last_value("--top") {
        None => usize::MAX,
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| CliError::new("--top expects a number", 2))?,
    };
    let folders: Vec<FolderWire> = paths
        .iter()
        .map(|path| {
            let listing = std::fs::read_dir(path);
            let readable = listing.is_ok();
            let mut names: Vec<std::path::PathBuf> = listing
                .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
                .unwrap_or_default();
            names.sort();
            let count = names.len();
            FolderWire {
                path: path.clone(),
                readable,
                count,
                entries: names.iter().take(limit).map(|name| size_wire(name)).collect(),
            }
        })
        .collect();
    print_json(&folders)?;
    Ok(0)
}

// MARK: - Protection

/// One bundled YARA rule file and the rules it defines.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleFileWire {
    name: String,
    path: String,
    bytes: i64,
    /// The room the file takes on disk.
    allocated: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    modified: Option<maclean_core::date::Date>,
    rules: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleFilesWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    directory: Option<String>,
    /// The folder the bundled rules, tools and licences sit in.
    #[serde(skip_serializing_if = "Option::is_none")]
    resources: Option<String>,
    files: Vec<RuleFileWire>,
    /// The tools bundled beside the rules.
    binaries: Vec<BinaryWire>,
}

#[derive(Serialize)]
struct BinaryWire {
    name: String,
    bytes: i64,
}

/// The names of the rules a YARA source defines: `rule name`, after any
/// `private` or `global`, at the start of a line.
pub fn yara_rule_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim_start();
        loop {
            let stripped = ["private", "global"].iter().find_map(|word| {
                rest.strip_prefix(word)
                    .filter(|tail| tail.starts_with(char::is_whitespace))
            });
            match stripped {
                Some(tail) => rest = tail.trim_start(),
                None => break,
            }
        }
        let Some(tail) = rest.strip_prefix("rule") else {
            continue;
        };
        if !tail.starts_with(char::is_whitespace) {
            continue;
        }
        let name: String = tail
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !name.is_empty() {
            names.push(name);
        }
    }
    names
}

fn rule_files() -> RuleFilesWire {
    let Some(directory) = maclean_core::bundled_rules::rules_directory() else {
        return RuleFilesWire {
            directory: None,
            resources: None,
            files: Vec::new(),
            binaries: Vec::new(),
        };
    };
    let directory = std::path::PathBuf::from(maclean_core::safety::standardized(
        &directory.to_string_lossy(),
    ));
    let files = maclean_core::yara::rule_files(&directory)
        .into_iter()
        .map(|path| {
            let text = std::fs::read(&path)
                .map(|data| String::from_utf8_lossy(&data).into_owned())
                .unwrap_or_default();
            let size = maclean_core::file_sizer::measure(&path);
            RuleFileWire {
                name: path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                path: path.to_string_lossy().into_owned(),
                bytes: std::fs::metadata(&path)
                    .map(|meta| meta.len() as i64)
                    .unwrap_or(size.bytes),
                allocated: size.bytes,
                modified: size.modified,
                rules: yara_rule_names(&text),
            }
        })
        .collect();
    let resources = directory.parent().and_then(|parent| parent.parent());
    let mut binaries: Vec<BinaryWire> = resources
        .map(|resources| resources.join("bin"))
        .and_then(|bin| std::fs::read_dir(bin).ok())
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| BinaryWire {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    bytes: maclean_core::file_sizer::measure(&entry.path()).bytes,
                })
                .collect()
        })
        .unwrap_or_default();
    binaries.sort_by(|a, b| a.name.cmp(&b.name));
    RuleFilesWire {
        resources: resources.map(|path| path.to_string_lossy().into_owned()),
        directory: Some(directory.to_string_lossy().into_owned()),
        files,
        binaries,
    }
}

/// What is known about a malware corpus: where it comes from, whether a copy
/// is on disk, and what that copy holds.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CorpusStatusWire {
    source: String,
    remote: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_path: Option<String>,
    cached: bool,
    cache_bytes: i64,
    /// Seconds a downloaded copy counts as fresh.
    cache_lifetime: i64,
    /// What the download recorded beside the copy, as it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    meta: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    info: Option<maclean_core::panther_corpus::CorpusInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    info_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fetch_error: Option<String>,
}

fn corpus_status(source: &str, refresh: bool) -> CorpusStatusWire {
    use maclean_core::corpus_fetcher;
    let remote = corpus_fetcher::is_remote(source);
    let fetch_error = if refresh {
        corpus_fetcher::resolve(source, None, true)
            .err()
            .map(|error| error.to_string())
    } else {
        None
    };
    let cache = if remote {
        corpus_fetcher::cache_location(source, None)
    } else {
        Some(std::path::PathBuf::from(rules::expand_tilde(source)))
    };
    let meta = cache
        .as_ref()
        .filter(|_| remote)
        .and_then(|path| std::fs::read(path.with_extension("json")).ok())
        .and_then(|data| serde_json::from_slice(&data).ok());
    let cached = cache.as_ref().is_some_and(|path| path.is_file());
    let mut status = CorpusStatusWire {
        source: source.to_string(),
        remote,
        cache_path: cache
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
        cached,
        cache_bytes: 0,
        cache_lifetime: corpus_fetcher::CACHE_LIFETIME,
        meta,
        info: None,
        info_error: None,
        fetch_error,
    };
    if let (true, Some(path)) = (cached, cache.as_ref()) {
        status.cache_bytes = std::fs::metadata(path).map(|meta| meta.len() as i64).unwrap_or(0);
        match maclean_core::panther_corpus::PantherCorpus::load(
            &path.to_string_lossy(),
            &home_directory(),
            false,
        ) {
            Ok(corpus) => status.info = Some(corpus.info),
            Err(error) => status.info_error = Some(error.to_string()),
        }
    }
    status
}

/// The profiles a protection scan can run with, as the app names them.
pub const PROFILES: [&str; 7] = [
    "fast",
    "default",
    "smart",
    "protected",
    "protected-dirs",
    "paranoid",
    "paranoid-dirs",
];

/// What a scan with this profile and these extra folders runs with.
pub fn profile_configuration(
    profile: &str,
    extra: &[String],
) -> Option<maclean_core::protection_config::ScanConfiguration> {
    use maclean_core::protection_config::{ScanConfiguration, ScanOption};
    let mut configuration = match profile {
        "fast" => ScanConfiguration::fast(),
        "default" | "standard" => ScanConfiguration::standard(),
        "smart" => ScanConfiguration::smart(),
        "protected" => ScanConfiguration::protected_scan(),
        "protected-dirs" => ScanConfiguration::protected_with_directories(extra),
        "paranoid" => ScanConfiguration::paranoid(),
        "paranoid-dirs" => ScanConfiguration::paranoid_with_directories(extra),
        _ => return None,
    };
    if !extra.is_empty() {
        configuration.scan_option.insert(ScanOption::DISK_URLS);
        configuration.disk_scan_urls = extra.to_vec();
    }
    Some(configuration)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesWire {
    /// Every detector the engine has, by name.
    detectors: Vec<&'static str>,
    profiles: std::collections::BTreeMap<&'static str, maclean_core::protection_config::ScanConfiguration>,
}

/// What the app asks about protection besides the scan itself. `None` when
/// the arguments ask for none of it.
pub fn protection(args: &ParsedArgs) -> Result<Option<i32>, CliError> {
    if args.has("--configurations") {
        let extra: Vec<String> = args
            .values
            .get("--path")
            .map(|values| values.iter().map(|value| rules::expand_tilde(value)).collect())
            .unwrap_or_default();
        print_json(&ProfilesWire {
            detectors: maclean_core::protection_config::ScanOption::ALL.names(),
            profiles: PROFILES
                .iter()
                .filter_map(|name| Some((*name, profile_configuration(name, &extra)?)))
                .collect(),
        })?;
        return Ok(Some(0));
    }
    if args.has("--rule-files") {
        print_json(&rule_files())?;
        return Ok(Some(0));
    }
    if let Some(source) = args.last_value("--corpus-status") {
        print_json(&corpus_status(source, args.has("--corpus-refresh")))?;
        return Ok(Some(0));
    }
    Ok(None)
}

#[derive(Serialize)]
struct QuarantineWire {
    root: String,
    entries: Vec<maclean_core::quarantine::QuarantineEntry>,
}

/// The quarantine, listed and undone. `None` when the arguments name a path
/// to quarantine instead.
pub fn quarantine(args: &ParsedArgs) -> Result<Option<i32>, CliError> {
    use maclean_core::quarantine;
    if args.has("--list") {
        print_json(&QuarantineWire {
            root: quarantine::root().to_string_lossy().into_owned(),
            entries: quarantine::entries(None),
        })?;
        return Ok(Some(0));
    }
    if let Some(id) = args.last_value("--restore-id") {
        let record = quarantine::restore(id, &home_directory(), None)
            .map_err(|reason| CliError::new(reason, 1))?;
        print_json(&record)?;
        return Ok(Some(0));
    }
    if let Some(ids) = args.last_value("--delete-ids") {
        let mut payload = RemoveItemsPayload {
            apply: true,
            removed: 0,
            bytes: 0,
            failures: Vec::new(),
            trash_moves: Vec::new(),
            log: Vec::new(),
            notes: Vec::new(),
        };
        for id in ids.split(',').map(str::trim).filter(|id| !id.is_empty()) {
            match quarantine::delete(id, None) {
                Ok(bytes) => {
                    payload.removed += 1;
                    payload.bytes += bytes;
                    payload.log.push((format!("quarantine item {}", id), bytes, true));
                }
                Err(reason) => payload.failures.push(FailurePayload {
                    path: id.to_string(),
                    reason,
                }),
            }
        }
        payload.record("quarantine");
        print_json(&payload)?;
        return Ok(Some(0));
    }
    Ok(None)
}

// MARK: - Deep cleaning

/// What the user picked on a deep-clean screen, as the scan reported it.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum DeepCleanRequest {
    MailTrash {
        report: maclean_core::mail_trash::MailTrashReport,
        #[serde(default)]
        permanent: bool,
    },
    Photos {
        report: maclean_core::photos::PhotosDuplicateReport,
        #[serde(default)]
        permanent: bool,
    },
    DocumentVersions {
        report: maclean_core::document_versions::DocumentVersionsReport,
    },
    /// Universal apps to cut down to one architecture.
    Thin {
        items: Vec<maclean_core::protected_stores::UniversalBinaryItem>,
        architecture: String,
        #[serde(default = "yes")]
        resign: bool,
    },
}

fn yes() -> bool {
    true
}

/// Whether a folder is inside one of the places Mail keeps its mailboxes.
pub fn is_mailbox(path: &str, home: &std::path::Path) -> bool {
    let resolved = maclean_core::safety::resolve(path);
    let home = maclean_core::safety::resolve(&home.to_string_lossy());
    [
        "Library/Mail/",
        "Library/Containers/com.apple.mail/Data/Library/Mail/",
    ]
    .iter()
    .any(|root| {
        resolved
            .strip_prefix(&format!("{}/{}", home, root))
            .is_some_and(|rest| !rest.is_empty())
    })
}

/// Cleans what a deep scan found and the user picked (stdin). Without
/// `--apply --yes` it only says what it would remove.
pub fn deep_clean(args: &ParsedArgs) -> Result<i32, CliError> {
    let apply = args.has("--apply");
    if apply && !args.has("--yes") {
        return Err(CliError::new("--apply requires --yes", 2));
    }
    let input = read_stdin()?;
    let request: DeepCleanRequest = serde_json::from_str(&input)
        .map_err(|error| CliError::new(format!("invalid selection: {}", error), 2))?;
    let home = home_directory();
    let result = match request {
        DeepCleanRequest::Thin {
            items,
            architecture,
            resign,
        } => {
            let report = maclean_core::protected_stores::ProtectedStoreReport {
                universal_binaries: items,
                ..Default::default()
            };
            print_json(&maclean_core::universal_thinner::thin(
                &report,
                &architecture,
                apply,
                resign,
                &maclean_core::universal_thinner::default_backup_root(),
            ))?;
            return Ok(0);
        }
        DeepCleanRequest::MailTrash {
            mut report,
            permanent,
        } => {
            // Only mailboxes Mail keeps: the list comes from outside.
            let (kept, refused): (Vec<_>, Vec<_>) = std::mem::take(&mut report.mailboxes)
                .into_iter()
                .partition(|mailbox| is_mailbox(&mailbox.path, &home));
            report.mailboxes = kept;
            let mut result =
                maclean_core::deep_cleaner::clean_mail_trash(&report, apply, permanent, &home);
            result.failed.extend(refused.into_iter().map(|mailbox| {
                maclean_core::deep_cleaner::DeepCleanFailure {
                    path: mailbox.path,
                    reason: "not one of Mail's mailboxes".to_string(),
                }
            }));
            result
        }
        DeepCleanRequest::Photos { report, permanent } => {
            maclean_core::deep_cleaner::clean_photos_duplicates(&report, apply, permanent, &home)
        }
        DeepCleanRequest::DocumentVersions { report } => {
            maclean_core::document_versions::clean(&report, apply)
        }
    };
    print_json(&result)?;
    Ok(0)
}

// MARK: - Apps, memory and permissions

/// Fills in when each app was last opened. Spotlight is asked about one app
/// at a time, so a few are asked at once.
fn with_last_used(apps: &mut [maclean_core::app_catalog::InstalledApp]) {
    let workers = apps.len().clamp(1, 6);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let found: std::sync::Mutex<Vec<(usize, maclean_core::date::Date)>> = std::sync::Mutex::new(Vec::new());
    let paths: Vec<&str> = apps.iter().map(|app| app.path.as_str()).collect();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(path) = paths.get(index) else {
                    break;
                };
                if let Some(date) = maclean_core::app_catalog::last_used(std::path::Path::new(path)) {
                    if let Ok(mut found) = found.lock() {
                        found.push((index, date));
                    }
                }
            });
        }
    });
    for (index, date) in found.into_inner().unwrap_or_default() {
        apps[index].last_used = Some(date);
    }
}

/// What the app asks about installed apps beyond the plain list. `None` when
/// the arguments ask for the plain list.
pub fn apps(args: &ParsedArgs) -> Result<Option<i32>, CliError> {
    use maclean_core::app_catalog;
    let mut apps = if let Some(path) = args.last_value("--app") {
        let path = std::path::PathBuf::from(rules::expand_tilde(path));
        let parent = path.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
        app_catalog::list(&[parent])
            .into_iter()
            .filter(|app| std::path::Path::new(&app.path) == path)
            .collect::<Vec<_>>()
    } else if args.has("--last-used") {
        app_catalog::installed(&home_directory())
    } else {
        return Ok(None);
    };
    with_last_used(&mut apps);
    print_json(&super::AppsPayload {
        total_bytes: apps.iter().map(|app| app.bytes).sum(),
        apps,
    })?;
    Ok(Some(0))
}

/// `performance --memory`: how memory is used now, and nothing else.
pub fn performance(args: &ParsedArgs) -> Result<Option<i32>, CliError> {
    if !args.has("--memory") {
        return Ok(None);
    }
    print_json(&serde_json::json!({ "memory": maclean_core::performance::memory() }))?;
    Ok(Some(0))
}

// MARK: - Removing what a removal left behind

#[derive(Deserialize)]
struct RescueFailure {
    path: String,
    #[serde(default)]
    reason: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RescueItem {
    path: String,
    reason: String,
    /// `elevate`: a retry as administrator may work. `refused`: MacLean will
    /// not remove it. `gone` and `notAPath`: nothing to do.
    verdict: &'static str,
    /// Why it is refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
    /// What a person could type in Terminal to remove it themselves.
    command: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RescueResult {
    path: String,
    ok: bool,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hint: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RescueOutcome {
    results: Vec<RescueResult>,
    cancelled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

fn rescue_item(path: String, reason: String, home: &str, permanent: bool) -> RescueItem {
    use maclean_core::admin_removal::{self, Verdict};
    let (verdict, why) = match admin_removal::verdict(&path, &reason, home, permanent) {
        Verdict::Elevate => ("elevate", None),
        Verdict::Refused(why) => ("refused", Some(why)),
        Verdict::Gone => ("gone", None),
        Verdict::NotAPath => ("notAPath", None),
    };
    RescueItem {
        hint: admin_removal::hint(&reason, &path),
        command: admin_removal::terminal_commands(std::slice::from_ref(&path)),
        path,
        reason,
        verdict,
        why,
    }
}

/// `rescue --assess` says, for each thing a removal could not remove (stdin),
/// whether a retry as administrator is worth offering. `rescue --run` makes
/// that retry for the paths on stdin, asking for the administrator password
/// unless `--no-prompt`; it takes only the paths it would itself offer.
pub fn rescue(args: &ParsedArgs) -> Result<i32, CliError> {
    use maclean_core::admin_removal::{self, Verdict};
    // As paths are compared once resolved, so is the home folder. When the app
    // runs this engine as root it passes the invoking user's home and owner, so
    // the Trash and the returned ownership stay theirs.
    let home = args
        .last_value("--home")
        .map(|value| value.to_string())
        .unwrap_or_else(|| home_directory().to_string_lossy().into_owned());
    let home = maclean_core::safety::resolve(&home);
    let owner = args
        .last_value("--owner")
        .map(|value| value.to_string())
        .unwrap_or_else(|| {
            format!(
                "{}:{}",
                unsafe { libc::getuid() },
                unsafe { libc::getgid() }
            )
        });
    if args.has("--assess") {
        let failures: Vec<RescueFailure> = serde_json::from_str(&read_stdin()?)
            .map_err(|error| CliError::new(format!("invalid list: {}", error), 2))?;
        let items: Vec<RescueItem> = failures
            .into_iter()
            .map(|failure| rescue_item(failure.path, failure.reason, &home, super::removal_permanent(args)))
            .collect();
        print_json(&items)?;
        return Ok(0);
    }
    if args.has("--run") {
        let paths: Vec<String> = serde_json::from_str(&read_stdin()?)
            .map_err(|error| CliError::new(format!("invalid list: {}", error), 2))?;
        let mut results: Vec<RescueResult> = Vec::new();
        let mut allowed: Vec<String> = Vec::new();
        let permanent = super::removal_permanent(args);
        for path in paths {
            match admin_removal::verdict(&path, "", &home, permanent) {
                Verdict::Elevate => allowed.push(path),
                Verdict::Gone => results.push(RescueResult {
                    path,
                    ok: true,
                    message: "already gone".to_string(),
                    hint: None,
                }),
                Verdict::Refused(why) => results.push(RescueResult {
                    path,
                    ok: false,
                    message: format!("refused: {}", why),
                    hint: None,
                }),
                Verdict::NotAPath => results.push(RescueResult {
                    path,
                    ok: false,
                    message: "not a file path".to_string(),
                    hint: None,
                }),
            }
        }
        let mut outcome = RescueOutcome {
            results,
            cancelled: false,
            error: None,
        };
        if !allowed.is_empty() {
            let elevated = !args.has("--no-prompt") && unsafe { libc::geteuid() } != 0;
            let run = admin_removal::run(&allowed, elevated, &home, &owner, permanent);
            outcome.cancelled = run.cancelled;
            outcome.error = run.error;
            outcome.results.extend(run.results.into_iter().map(|result| RescueResult {
                hint: if result.ok {
                    None
                } else {
                    admin_removal::hint(&result.message, &result.path)
                },
                path: result.path,
                ok: result.ok,
                message: result.message,
            }));
        }
        print_json(&outcome)?;
        return Ok(0);
    }
    Err(CliError::new("usage: maclean rescue --assess | --run [--no-prompt]", 2))
}

// MARK: - Finding files

#[derive(Serialize)]
#[serde(tag = "event", rename_all = "camelCase")]
enum FindLine<'a> {
    Progress {
        scanned: u64,
        matched: u64,
        current: &'a str,
    },
    Found {
        file: &'a maclean_core::file_finder::Found,
    },
    Kinds {
        report: &'a maclean_core::file_finder::KindReport,
    },
    Done {
        scanned: u64,
        matched: u64,
        limited: bool,
    },
}

fn find_line(line: &FindLine) {
    if let Ok(text) = serde_json::to_string(line) {
        println!("{}", text);
    }
}

/// How the app sorts files into kinds (stdin, for `--mode kinds`).
#[derive(Deserialize)]
struct KindsInput {
    kinds: HashMap<String, Vec<String>>,
    #[serde(default = "other_kind")]
    other: String,
}

fn other_kind() -> String {
    "other".to_string()
}

/// `find <folder>… --mode large|extensions|empty|kinds`: one walk that says
/// what it finds while it goes, a line of JSON at a time.
pub fn find(args: &ParsedArgs) -> Result<i32, CliError> {
    use maclean_core::file_finder::{self, Kinds, Options, Progress, Wanted};
    let home = home_directory();
    let number = |flag: &str, fallback: i64| -> Result<i64, CliError> {
        Ok(parse_bytes(args, flag)?.unwrap_or(fallback))
    };
    let wanted = match args.last_value("--mode").unwrap_or("large") {
        "large" => Wanted::Large {
            min_bytes: number("--min-bytes", 50 * 1_048_576)?,
        },
        "extensions" => {
            let extensions: std::collections::HashSet<String> = args
                .last_value("--ext")
                .unwrap_or("")
                .split(',')
                .map(|extension| extension.trim().trim_start_matches('.').to_lowercase())
                .filter(|extension| !extension.is_empty())
                .collect();
            if extensions.is_empty() {
                return Err(CliError::new("--mode extensions needs --ext zip,dmg,…", 2));
            }
            Wanted::Extensions(extensions)
        }
        "empty" => Wanted::Empty {
            home: maclean_core::safety::resolve(&home.to_string_lossy()),
        },
        "kinds" => {
            let input: KindsInput = serde_json::from_str(&read_stdin()?)
                .map_err(|error| CliError::new(format!("invalid kinds: {}", error), 2))?;
            let mut of_extension = HashMap::new();
            for (kind, extensions) in input.kinds {
                for extension in extensions {
                    of_extension.insert(extension.to_lowercase(), kind.clone());
                }
            }
            Wanted::Kinds(Kinds {
                of_extension,
                other: input.other,
                keep_bytes: number("--keep-bytes", 256 * 1024)?,
                keep: number("--keep", 3_000)?.max(0) as usize,
            })
        }
        other => {
            return Err(CliError::new(
                format!("unknown mode '{}'. Use large, extensions, empty or kinds.", other),
                2,
            ))
        }
    };
    let roots: Vec<std::path::PathBuf> = if args.positionals.is_empty() {
        vec![home.clone()]
    } else {
        args.positionals
            .iter()
            .map(|root| std::path::PathBuf::from(rules::expand_tilde(root)))
            .collect()
    };
    let mut skip: std::collections::HashSet<std::path::PathBuf> = [home.join(".Trash")].into_iter().collect();
    if !args.has("--include-library") {
        skip.insert(home.join("Library"));
    }
    let options = Options {
        roots,
        skip,
        limit: number("--limit", 3_000_000)?.max(0) as u64,
        width: maclean_core::walk_pool::Width::for_this_mac(),
    };

    let progress = Progress::default();
    let finished = std::sync::atomic::AtomicBool::new(false);
    let report = std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut last = (u64::MAX, u64::MAX);
            while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(50));
                let now = (progress.scanned(), progress.matched());
                if now == last {
                    continue;
                }
                last = now;
                find_line(&FindLine::Progress {
                    scanned: now.0,
                    matched: now.1,
                    current: &progress.current(),
                });
                // Often enough to watch, seldom enough to cost nothing.
                for _ in 0..3 {
                    if finished.load(std::sync::atomic::Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        });
        let report = file_finder::find(&options, &wanted, &progress, &|found| {
            find_line(&FindLine::Found { file: &found })
        });
        finished.store(true, std::sync::atomic::Ordering::Relaxed);
        report
    });
    if let Some(report) = &report {
        find_line(&FindLine::Kinds { report });
    }
    find_line(&FindLine::Done {
        scanned: progress.scanned(),
        matched: progress.matched(),
        limited: progress.limited(),
    });
    Ok(0)
}

// MARK: - Removing files

/// Remove only copies that still match the scan and still have an unselected,
/// unchanged counterpart. A scan can be minutes old when the person confirms.
pub fn trash_duplicates(
    paths: &[String],
    groups: &[maclean_core::duplicates::DuplicateGroup],
    apply: bool,
    permanent: bool,
    home: &std::path::Path,
) -> RemoveItemsPayload {
    use maclean_core::duplicates::{copy_unchanged, verified_copy};
    let selected: std::collections::HashSet<&str> = paths.iter().map(String::as_str).collect();
    let mut seen = std::collections::HashSet::new();
    let mut result = RemoveItemsPayload {
        apply, removed: 0, bytes: 0, failures: Vec::new(), trash_moves: Vec::new(),
        log: Vec::new(), notes: Vec::new(),
    };
    let in_use = if apply { Some(maclean_core::in_use::InUse::now()) } else { None };
    for path in paths {
        if !seen.insert(path.as_str()) { continue; }
        if let Some(check) = &in_use {
            let reason = match check {
                Some(check) => check.reason(path, home),
                None => Some("could not check whether it is in use".to_string()),
            };
            if let Some(reason) = reason {
                result.failures.push(FailurePayload { path: path.clone(), reason });
                continue;
            }
        }
        let group = groups.iter().find(|group| group.paths.iter().any(|entry| entry == path));
        let verified = group.and_then(|group| {
            let target = std::path::Path::new(path);
            let target_state = verified_copy(target, &group.hash, group.size)?;
            let (keeper, keeper_state) = group.paths.iter()
                .filter(|candidate| !selected.contains(candidate.as_str())
                    && maclean_core::safety::resolve(candidate) != maclean_core::safety::resolve(path))
                .find_map(|candidate| {
                    let keeper = std::path::Path::new(candidate);
                    verified_copy(keeper, &group.hash, group.size).map(|state| (keeper, state))
                })?;
            (copy_unchanged(target, &target_state) && copy_unchanged(keeper, &keeper_state))
                .then_some((group.size, target_state, keeper.to_path_buf(), keeper_state))
        });
        let Some((size, target_state, keeper, keeper_state)) = verified else {
            result.failures.push(FailurePayload {
                path: path.clone(),
                reason: "the file or its remaining duplicate changed or is missing; scan again".to_string(),
            });
            continue;
        };
        let known = std::collections::HashMap::from([(path.clone(), size)]);
        let one = trash_files_checked(std::slice::from_ref(path), &known, apply, permanent, home,
            Some((&target_state, &keeper, &keeper_state)));
        result.removed += one.removed;
        result.bytes += one.bytes;
        result.failures.extend(one.failures);
        result.trash_moves.extend(one.trash_moves);
        result.log.extend(one.log);
        result.notes.extend(one.notes);
    }
    result
}

/// Removes files the user picked: deleted when `permanent`, otherwise moved
/// to the Trash. The resolved location is checked, and symbolic-link entries
/// are refused rather than removing their targets.
pub fn trash_files(
    paths: &[String],
    known: &HashMap<String, i64>,
    apply: bool,
    permanent: bool,
    home: &std::path::Path,
) -> RemoveItemsPayload {
    trash_files_checked(paths, known, apply, permanent, home, None)
}

fn trash_files_checked(
    paths: &[String],
    known: &HashMap<String, i64>,
    apply: bool,
    permanent: bool,
    home: &std::path::Path,
    duplicate: Option<(&std::fs::Metadata, &std::path::Path, &std::fs::Metadata)>,
) -> RemoveItemsPayload {
    // Resolved like the paths it is compared with: a home folder reached
    // through a link is still the home folder.
    let home_text = maclean_core::safety::resolve(&home.to_string_lossy());
    let mut payload = RemoveItemsPayload {
        apply,
        removed: 0,
        bytes: 0,
        failures: Vec::new(),
        trash_moves: Vec::new(),
        log: Vec::new(),
        notes: Vec::new(),
    };
    let _removing = apply.then(maclean_core::interrupt::Removing::start);
    for path in paths {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                payload.failures.push(FailurePayload { path: path.clone(), reason: "refused: it is a symbolic link".to_string() });
                continue;
            }
            Err(error) => {
                payload.failures.push(FailurePayload { path: path.clone(), reason: error.to_string() });
                continue;
            }
            _ => {}
        }
        let resolved = maclean_core::safety::resolve(path);
        if let Some(reason) = maclean_core::safety::removal_refusal(&resolved, &home_text) {
            payload.failures.push(FailurePayload {
                path: path.clone(),
                reason: format!("refused: {}", reason),
            });
            continue;
        }
        if apply && maclean_core::interrupt::stop_requested() {
            payload.failures.push(FailurePayload { path: path.clone(), reason: maclean_core::interrupt::NOT_REACHED.to_string() });
            continue;
        }
        // Resolve for the boundary check, but remove the selected directory
        // entry. A link substituted after the check cannot redirect removal
        // to its target.
        let target = std::path::Path::new(path);
        let size = match known.get(path) {
            Some(bytes) => *bytes,
            None => maclean_core::file_sizer::measure(target).bytes,
        };
        if apply {
            if let Some((target_state, keeper, keeper_state)) = duplicate {
                if !maclean_core::duplicates::copy_unchanged(target, target_state)
                    || !maclean_core::duplicates::copy_unchanged(keeper, keeper_state) {
                    payload.failures.push(FailurePayload {
                        path: path.clone(),
                        reason: "the file or its remaining duplicate changed; scan again".to_string(),
                    });
                    continue;
                }
            }
            if let Err(error) = maclean_core::removal::remove(target, permanent, home) {
                payload.failures.push(FailurePayload {
                    path: path.clone(),
                    reason: error.to_string(),
                });
                continue;
            }
        } else if std::fs::symlink_metadata(target).is_err() {
            payload.failures.push(FailurePayload {
                path: path.clone(),
                reason: "no longer there".to_string(),
            });
            continue;
        }
        payload.removed += 1;
        payload.bytes += size;
        payload.log.push((resolved, size, permanent));
    }
    payload
}

/// Deletes what is in the user's Trash.
pub fn empty_trash(apply: bool, home: &std::path::Path) -> RemoveItemsPayload {
    let trash = home.join(".Trash");
    let mut payload = RemoveItemsPayload {
        apply,
        removed: 0,
        bytes: 0,
        failures: Vec::new(),
        trash_moves: Vec::new(),
        log: Vec::new(),
        notes: Vec::new(),
    };
    let Ok(entries) = std::fs::read_dir(&trash) else {
        return payload;
    };
    let _removing = apply.then(maclean_core::interrupt::Removing::start);
    for entry in entries.flatten() {
        let path = entry.path();
        if apply && maclean_core::interrupt::stop_requested() {
            payload.failures.push(FailurePayload { path: path.to_string_lossy().into_owned(), reason: maclean_core::interrupt::NOT_REACHED.to_string() });
            continue;
        }
        let size = maclean_core::file_sizer::measure(&path).bytes;
        if apply {
            if let Err(error) = maclean_core::removal::remove(&path, true, home) {
                payload.failures.push(FailurePayload {
                    path: path.to_string_lossy().into_owned(),
                    reason: error.to_string(),
                });
                continue;
            }
        }
        payload.removed += 1;
        payload.bytes += size;
        payload.log.push((path.to_string_lossy().into_owned(), size, true));
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_dry_run_removes_nothing_and_a_link_out_of_the_home_is_refused() {
        let root = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(root.path()).unwrap().join("home");
        let outside = fs::canonicalize(root.path()).unwrap().join("outside");
        fs::create_dir_all(home.join("Downloads")).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(home.join("Downloads/a.bin"), vec![1u8; 5000]).unwrap();
        fs::write(outside.join("secret"), b"x").unwrap();
        std::os::unix::fs::symlink(&outside, home.join("Downloads/link")).unwrap();

        let file = home.join("Downloads/a.bin").to_string_lossy().into_owned();
        let through_link = home.join("Downloads/link/secret").to_string_lossy().into_owned();
        let whole_home = home.to_string_lossy().into_owned();
        let paths = vec![file.clone(), through_link.clone(), whole_home.clone()];
        let planned = trash_files(&paths, &HashMap::new(), false, false, &home);
        assert_eq!(planned.removed, 1);
        assert!(planned.bytes >= 5000);
        let refused: Vec<&str> = planned.failures.iter().map(|failure| failure.path.as_str()).collect();
        assert_eq!(refused, vec![through_link.as_str(), whole_home.as_str()]);
        assert!(home.join("Downloads/a.bin").exists());
        assert!(outside.join("secret").exists());
    }

    #[test]
    fn a_home_folder_reached_through_a_link_is_still_the_home_folder() {
        let root = tempfile::tempdir().unwrap();
        let real = fs::canonicalize(root.path()).unwrap();
        fs::create_dir_all(real.join("disk/home/Downloads")).unwrap();
        fs::write(real.join("disk/home/Downloads/a.bin"), vec![1u8; 4000]).unwrap();
        std::os::unix::fs::symlink(real.join("disk/home"), real.join("home")).unwrap();
        let home = real.join("home");

        let through_link = home.join("Downloads/a.bin").to_string_lossy().into_owned();
        let direct = real.join("disk/home/Downloads/a.bin").to_string_lossy().into_owned();
        for path in [through_link, direct] {
            let planned = trash_files(&[path.clone()], &HashMap::new(), false, false, &home);
            assert_eq!(planned.removed, 1, "{} is in the home folder", path);
        }
        let whole = trash_files(&[home.to_string_lossy().into_owned()], &HashMap::new(), false, false, &home);
        assert_eq!(whole.removed, 0, "the home folder itself is never removed");
    }

    #[test]
    fn emptying_the_trash_deletes_what_is_in_it_and_only_that() {
        let root = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(root.path()).unwrap();
        fs::create_dir_all(home.join(".Trash/folder")).unwrap();
        fs::write(home.join(".Trash/folder/a"), vec![1u8; 3000]).unwrap();
        fs::write(home.join(".Trash/b"), vec![1u8; 2000]).unwrap();
        fs::write(home.join("keep"), b"x").unwrap();

        let planned = empty_trash(false, &home);
        assert_eq!(planned.removed, 2);
        assert!(home.join(".Trash/b").exists());

        let done = empty_trash(true, &home);
        assert_eq!(done.removed, 2);
        assert!(done.bytes >= 5000);
        assert!(done.failures.is_empty());
        assert!(home.join(".Trash").exists());
        assert_eq!(fs::read_dir(home.join(".Trash")).unwrap().count(), 0);
        assert!(home.join("keep").exists());
    }

    #[test]
    fn only_folders_inside_mail_count_as_mailboxes() {
        let home = std::path::Path::new("/Users/someone");
        assert!(is_mailbox("/Users/someone/Library/Mail/V10/A/Trash.mbox", home));
        assert!(is_mailbox(
            "/Users/someone/Library/Containers/com.apple.mail/Data/Library/Mail/V2/x.mbox",
            home
        ));
        assert!(!is_mailbox("/Users/someone/Library/Mail", home));
        assert!(!is_mailbox("/Users/someone/Library/Mail/", home));
        assert!(!is_mailbox("/Users/someone/Library/Mail/../../Documents", home));
        assert!(!is_mailbox("/Users/someone/Documents", home));
        assert!(!is_mailbox("/Users/other/Library/Mail/V10/A/Trash.mbox", home));
    }

    #[test]
    fn yara_rule_names_are_read_from_the_source() {
        let text = "import \"pe\"\nrule First {\n  condition: true\n}\n  private rule Second_2: tag { }\nglobal private rule Third\n{\n}\n// rule Commented\nrules_are_fun\nrule\tTabbed {}\nruleX {}\n";
        assert_eq!(yara_rule_names(text), vec!["First", "Second_2", "Third", "Tabbed"]);
    }

    #[test]
    fn every_scan_event_has_its_line() {
        let line = |event: &ScanEvent| serde_json::to_string(&event_line(event)).unwrap();
        assert_eq!(
            line(&ScanEvent::RootEntered {
                rule_id: "r".into(),
                path: "/p".into(),
                entries: 3
            }),
            r#"{"event":"rootEntered","ruleID":"r","path":"/p","entries":3}"#
        );
        assert_eq!(
            line(&ScanEvent::EntrySkipped {
                rule_id: "r".into(),
                path: "/p".into(),
                reason: SkipReason::BelowMinimum(42)
            }),
            r#"{"event":"entrySkipped","ruleID":"r","path":"/p","reason":"belowMinimum","minimum":42}"#
        );
        assert_eq!(
            line(&ScanEvent::EntrySkipped {
                rule_id: "r".into(),
                path: "/p".into(),
                reason: SkipReason::Claimed
            }),
            r#"{"event":"entrySkipped","ruleID":"r","path":"/p","reason":"claimed"}"#
        );
        assert_eq!(line(&ScanEvent::Cancelled), r#"{"event":"cancelled"}"#);
    }
}
