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

fn read_stdin() -> Result<String, CliError> {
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
struct LocationWire {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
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
        },
        Location::Absolute(path) => LocationWire {
            kind: "absolute",
            path: Some(path.clone()),
        },
        Location::VolumeTrashes => LocationWire {
            kind: "volumeTrashes",
            path: None,
        },
        Location::ContainerCaches => LocationWire {
            kind: "containerCaches",
            path: None,
        },
        Location::ContainerSubpath(path) => LocationWire {
            kind: "containerSubpath",
            path: Some(path.clone()),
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

// MARK: - Removing files

/// Whether a file the user picked may be moved to the Trash: inside the home
/// folder, /Applications, a mounted volume or /Users/Shared, and not one of
/// the folders a home is made of.
pub fn may_trash(resolved: &str, home: &str) -> bool {
    let allowed = resolved.starts_with(&format!("{}/", home))
        || resolved.starts_with("/Applications/")
        || resolved.starts_with("/Volumes/")
        || resolved.starts_with("/Users/Shared/");
    let forbidden = ["", "/Library", "/Desktop", "/Documents", "/Downloads"]
        .iter()
        .any(|tail| resolved == format!("{}{}", home, tail));
    allowed && !forbidden
}

/// Moves files the user picked to the Trash. Each path is resolved first, so
/// a link cannot lead the removal somewhere else.
pub fn trash_files(
    paths: &[String],
    known: &HashMap<String, i64>,
    apply: bool,
    home: &std::path::Path,
) -> RemoveItemsPayload {
    // Resolved like the paths it is compared with: a home folder reached
    // through a link is still the home folder.
    let home_text = maclean_core::safety::resolve(&home.to_string_lossy());
    let mut payload = RemoveItemsPayload {
        apply,
        removed: 0,
        bytes: 0,
        failures: Vec::new(),
    };
    for path in paths {
        let resolved = maclean_core::safety::resolve(path);
        if !may_trash(&resolved, &home_text) {
            payload.failures.push(FailurePayload {
                path: path.clone(),
                reason: "outside the locations MacLean may remove".to_string(),
            });
            continue;
        }
        let target = std::path::Path::new(&resolved);
        let size = match known.get(path) {
            Some(bytes) => *bytes,
            None => maclean_core::file_sizer::measure(target).bytes,
        };
        if apply {
            if let Err(error) = maclean_core::removal::remove(target, false, home) {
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
    };
    let Ok(entries) = std::fs::read_dir(&trash) else {
        return payload;
    };
    for entry in entries.flatten() {
        let path = entry.path();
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
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn only_files_in_the_users_places_may_be_trashed() {
        let home = "/Users/example";
        assert!(may_trash("/Users/example/Downloads/big.iso", home));
        assert!(may_trash("/Applications/Old.app", home));
        assert!(may_trash("/Volumes/Data/film.mov", home));
        assert!(may_trash("/Users/Shared/thing", home));
        for path in [
            "/Users/example",
            "/Users/example/Library",
            "/Users/example/Desktop",
            "/Users/example/Documents",
            "/Users/example/Downloads",
            "/System/Library/x",
            "/usr/bin/true",
            "/Users/other/file",
            "/Users/examplefoo/file",
            "/Applications",
        ] {
            assert!(!may_trash(path, home), "{} may not be trashed", path);
        }
    }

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
        let planned = trash_files(&paths, &HashMap::new(), false, &home);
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
            let planned = trash_files(&[path.clone()], &HashMap::new(), false, &home);
            assert_eq!(planned.removed, 1, "{} is in the home folder", path);
        }
        let whole = trash_files(&[home.to_string_lossy().into_owned()], &HashMap::new(), false, &home);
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
