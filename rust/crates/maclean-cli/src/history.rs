//! Operation history: writes the same log format Mole uses and renders
//! `history --json` with the same top-level shape, so tools that parse
//! `mo history --json` keep working.
//!
//! `maclean` writes to `~/Library/Logs/maclean`; a run started as `mo` or
//! `mole` writes to Mole's `~/Library/Logs/mole`, so Mole's own history sees
//! it. `history` reads both. Mole's `OPERATIONS_LOG_FILE`, `MOLE_DELETE_LOG`
//! and `MO_NO_OPLOG=1` are honoured. The directory is injected so tests stay
//! inside a temp directory.

use maclean_core::date::Date;
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_LIMIT: usize = 20;
pub const MAX_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogPaths {
    pub operations: PathBuf,
    pub deletions: PathBuf,
}

impl LogPaths {
    pub fn from_environment() -> LogPaths {
        let directory = if crate::mole_compat::entered_as_mole() { "mole" } else { "maclean" };
        let mut paths = LogPaths::in_directory(logs_directory().join(directory));
        if let Some(file) = env_path("OPERATIONS_LOG_FILE") {
            paths.operations = file;
        }
        if let Some(file) = env_path("MOLE_DELETE_LOG") {
            paths.deletions = file;
        }
        paths
    }

    /// The other tool's logs, when `history` should show both: MacLean's
    /// beside Mole's and the other way round. None when a log file was set.
    pub fn counterpart() -> Option<LogPaths> {
        if env_path("OPERATIONS_LOG_FILE").is_some() || env_path("MOLE_DELETE_LOG").is_some() {
            return None;
        }
        let directory = if crate::mole_compat::entered_as_mole() { "maclean" } else { "mole" };
        Some(LogPaths::in_directory(logs_directory().join(directory)))
    }

    pub fn in_directory(directory: impl Into<PathBuf>) -> LogPaths {
        let directory = directory.into();
        LogPaths {
            operations: directory.join("operations.log"),
            deletions: directory.join("deletions.log"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Removed,
    Trashed,
    Skipped,
    Failed,
    Rebuilt,
}

impl Action {
    pub fn token(self) -> &'static str {
        match self {
            Action::Removed => "REMOVED",
            Action::Trashed => "TRASHED",
            Action::Skipped => "SKIPPED",
            Action::Failed => "FAILED",
            Action::Rebuilt => "REBUILT",
        }
    }
}

/// A single session writer: opens with a start marker, appends one line per
/// action, and closes with an end marker carrying the totals.
pub struct Session {
    paths: LogPaths,
    command: String,
    run_id: String,
    items: i64,
    bytes: i64,
}

pub fn timestamp(date: Date) -> String {
    // Mole writes local time (`date '+%Y-%m-%d %H:%M:%S'`); this is the same
    // value without spawning a process.
    let mut parts = Tm::default();
    let seconds = date.secs as libc::time_t;
    let formatted = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&seconds, &mut tm).is_null() {
            false
        } else {
            parts.year = tm.tm_year + 1900;
            parts.month = (tm.tm_mon + 1) as u32;
            parts.day = tm.tm_mday as u32;
            parts.hour = tm.tm_hour as u32;
            parts.minute = tm.tm_min as u32;
            parts.second = tm.tm_sec as u32;
            true
        }
    };
    if !formatted {
        return date.iso8601().replace('T', " ").trim_end_matches('Z').to_string();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        parts.year, parts.month, parts.day, parts.hour, parts.minute, parts.second
    )
}

#[derive(Default)]
struct Tm {
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

impl Session {
    /// `dry_run` names the session `<command>-dry-run`, so a preview never
    /// reads as a real run in `history`.
    pub fn start(
        paths: &LogPaths,
        command: &str,
        dry_run: bool,
        date: Date,
    ) -> Result<Session, String> {
        let stamp = timestamp(date);
        let run_id = run_id(date);
        let label = if dry_run {
            format!("{}-dry-run", command)
        } else {
            command.to_string()
        };
        let session = Session {
            paths: paths.clone(),
            command: label.clone(),
            run_id,
            items: 0,
            bytes: 0,
        };
        session.append(&format!(
            "\n# ========== {} run={} session started at {} ==========\n",
            label, session.run_id, stamp
        ))?;
        Ok(session)
    }

    fn identity(&self) -> String {
        format!("{} run={}", self.command, self.run_id)
    }

    pub fn log(&mut self, action: Action, path: &str, detail: &str, size_bytes: i64, date: Date) {
        if path.is_empty() {
            return;
        }
        let mut line = format!(
            "[{}] [{}] {} {}",
            timestamp(date),
            self.identity(),
            action.token(),
            sanitize(path)
        );
        if !detail.is_empty() {
            line.push_str(&format!(" ({})", human_size(size_bytes)));
            if detail != "size" {
                line.push_str(&format!(" {}", sanitize(detail)));
            }
        }
        let _ = self.append(&format!("{}\n", line));
        if matches!(action, Action::Removed | Action::Trashed) {
            self.items += 1;
            self.bytes += size_bytes;
        }
    }

    /// Records a Trash move or a permanent delete in `deletions.log`, in
    /// Mole's tab-separated `timestamp mode size_kb status path` format.
    pub fn log_deletion(&self, mode: &str, status: &str, path: &str, size_bytes: i64, date: Date) {
        let size_kb = if size_bytes > 0 {
            (size_bytes / 1024).to_string()
        } else {
            "0".to_string()
        };
        let line = format!(
            "{}\t{}\t{}\t{}\t{}\n",
            timestamp(date),
            mode,
            size_kb,
            status,
            sanitize(path)
        );
        let _ = append(&self.paths.deletions, &line);
    }

    pub fn finish(&mut self, date: Date) -> Result<(), String> {
        let label = self.command.clone();
        let run_id = self.run_id.clone();
        let human = human_size(self.bytes);
        let line = format!(
            "# ========== {} run={} session ended at {}, {} items, {} ==========\n",
            label,
            run_id,
            timestamp(date),
            self.items,
            human
        );
        self.append(&line)
    }

    fn append(&self, line: &str) -> Result<(), String> {
        append(&self.paths.operations, line)
    }
}

fn run_id(date: Date) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.subsec_nanos())
        .unwrap_or(0);
    format!(
        "{}-{}-{}",
        date.secs,
        std::process::id(),
        nanos % 100_000
    )
}

/// One log record per line: control characters in a file name (a newline,
/// an escape) become spaces, so a name cannot forge or hide a record.
fn sanitize(text: &str) -> String {
    text.chars().map(|character| if character.is_control() { ' ' } else { character }).collect()
}

fn logs_directory() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Logs")
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

/// Mole's switch for turning the operation log off.
pub fn logging_disabled() -> bool {
    std::env::var("MO_NO_OPLOG").map_or(false, |value| value.trim() == "1")
}

fn append(path: &Path, line: &str) -> Result<(), String> {
    if logging_disabled() {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {}", parent.to_string_lossy(), error))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|error| format!("could not write {}: {}", path.to_string_lossy(), error))?;
    file.write_all(line.as_bytes())
        .map_err(|error| format!("could not write {}: {}", path.to_string_lossy(), error))
}

pub fn human_size(bytes: i64) -> String {
    if bytes <= 0 {
        return "0B".to_string();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{}{}", bytes, units[0]);
    }
    let text = format!("{:.1}", value);
    let text = text.trim_end_matches(".0");
    format!("{}{}", text, units[unit])
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct Actions {
    pub removed: i64,
    pub trashed: i64,
    pub skipped: i64,
    pub failed: i64,
    pub rebuilt: i64,
    pub other: i64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct LogRefs {
    pub operations: String,
    pub deletions: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SessionEntry {
    pub command: String,
    pub run_id: String,
    pub attribution: String,
    pub started_at: String,
    pub ended_at: String,
    pub items: i64,
    pub size: String,
    pub operation_count: i64,
    pub failed_tasks: i64,
    pub actions: Actions,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct DeletionEntry {
    pub timestamp: String,
    pub mode: String,
    pub status: String,
    pub size_kb: Option<i64>,
    pub path: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct History {
    pub logs: LogRefs,
    pub limit: i64,
    pub sessions: Vec<SessionEntry>,
    pub deletions: Vec<DeletionEntry>,
}

impl History {
    #[cfg(test)]
    pub fn read(paths: &LogPaths, limit: usize) -> History {
        History::read_with(paths, None, limit)
    }

    /// [`History::read`] of `paths` with `other`'s entries merged in by time.
    pub fn read_with(paths: &LogPaths, other: Option<&LogPaths>, limit: usize) -> History {
        let limit = normalize_limit(limit);
        let mut sessions = parse_operations(&read_text(&paths.operations));
        let mut deletions = parse_deletions(&read_text(&paths.deletions));
        if let Some(other) = other.filter(|other| *other != paths) {
            sessions.extend(parse_operations(&read_text(&other.operations)));
            deletions.extend(parse_deletions(&read_text(&other.deletions)));
            sessions.sort_by(|a, b| a.started_at.cmp(&b.started_at));
            deletions.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
        }
        History {
            logs: LogRefs {
                operations: paths.operations.to_string_lossy().into_owned(),
                deletions: paths.deletions.to_string_lossy().into_owned(),
            },
            limit: limit as i64,
            sessions: tail(sessions, limit),
            deletions: tail(deletions, limit),
        }
    }
}

fn tail<T: Clone>(items: Vec<T>, limit: usize) -> Vec<T> {
    if items.len() <= limit {
        return items;
    }
    items[items.len() - limit..].to_vec()
}

pub fn normalize_limit(limit: usize) -> usize {
    if limit == 0 {
        return DEFAULT_LIMIT;
    }
    limit.min(MAX_LIMIT)
}

fn read_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn split_identity(field: &str) -> Option<(String, String)> {
    let field = field.trim();
    if field.is_empty() {
        return None;
    }
    match field.split_once(" run=") {
        Some((command, run_id)) => {
            if command.is_empty()
                || run_id.is_empty()
                || !run_id
                    .chars()
                    .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
            {
                return None;
            }
            Some((command.to_string(), run_id.to_string()))
        }
        None => Some((field.to_string(), String::new())),
    }
}

fn start_marker(line: &str) -> Option<(String, String, String)> {
    let inner = line.strip_prefix("# ========== ")?;
    let inner = inner.strip_suffix(" ==========")?;
    let (field, rest) = inner.split_once(" session started at ")?;
    let (command, run_id) = split_identity(field)?;
    Some((command, run_id, rest.to_string()))
}

fn end_marker(line: &str) -> Option<(String, String, String, i64, String)> {
    let inner = line.strip_prefix("# ========== ")?;
    let inner = inner.strip_suffix(" ==========")?;
    let (field, rest) = inner.split_once(" session ended at ")?;
    let (command, run_id) = split_identity(field)?;
    let mut ended_at = rest.to_string();
    let mut items = 0;
    let mut size = String::new();
    if let Some((time, tail)) = rest.split_once(", ") {
        ended_at = time.to_string();
        if let Some((count, size_text)) = tail.split_once(" items, ") {
            items = count.trim().parse().unwrap_or(0);
            size = size_text.to_string();
        }
    }
    Some((command, run_id, ended_at, items, size))
}

fn operation(line: &str) -> Option<(String, String, String, String)> {
    let rest = line.strip_prefix('[')?;
    let (stamp, rest) = rest.split_once("] [")?;
    let (field, rest) = rest.split_once(']')?;
    let (command, run_id) = split_identity(field)?;
    let action = rest.trim_start().split(' ').next()?.to_string();
    Some((stamp.to_string(), command, run_id, action))
}

pub fn parse_operations(text: &str) -> Vec<SessionEntry> {
    let mut sessions: Vec<SessionEntry> = Vec::new();
    let mut open: Option<usize> = None;

    let close = |sessions: &mut Vec<SessionEntry>, index: usize, fallback: &str| {
        if let Some(session) = sessions.get_mut(index) {
            if session.ended_at.is_empty() {
                session.ended_at = fallback.to_string();
            }
        }
    };

    for line in text.lines() {
        if let Some((command, run_id, started_at)) = start_marker(line) {
            if let Some(index) = open.take() {
                close(&mut sessions, index, &started_at);
            }
            sessions.push(SessionEntry {
                command,
                run_id,
                attribution: String::new(),
                started_at,
                ended_at: String::new(),
                items: 0,
                size: "0B".to_string(),
                operation_count: 0,
                failed_tasks: 0,
                actions: Actions::default(),
            });
            open = Some(sessions.len() - 1);
            continue;
        }

        if let Some((command, run_id, ended_at, items, size)) = end_marker(line) {
            let index = open.take().or_else(|| {
                sessions.push(SessionEntry {
                    command: command.clone(),
                    run_id: run_id.clone(),
                    attribution: String::new(),
                    started_at: ended_at.clone(),
                    ended_at: String::new(),
                    items: 0,
                    size: "0B".to_string(),
                    operation_count: 0,
                    failed_tasks: 0,
                    actions: Actions::default(),
                });
                Some(sessions.len() - 1)
            });
            if let Some(index) = index {
                if let Some(session) = sessions.get_mut(index) {
                    session.ended_at = ended_at;
                    session.items = items;
                    if !size.is_empty() {
                        session.size = size;
                    }
                }
            }
            continue;
        }

        let Some((stamp, command, run_id, action)) = operation(line) else {
            continue;
        };
        // A legacy log line can appear without a start marker; it opens its own
        // session so those records are still counted.
        let index = match open {
            Some(index) => index,
            None => {
                sessions.push(SessionEntry {
                    command,
                    run_id,
                    attribution: String::new(),
                    started_at: stamp.clone(),
                    ended_at: String::new(),
                    items: 0,
                    size: "0B".to_string(),
                    operation_count: 0,
                    failed_tasks: 0,
                    actions: Actions::default(),
                });
                let index = sessions.len() - 1;
                open = Some(index);
                index
            }
        };
        let Some(session) = sessions.get_mut(index) else {
            continue;
        };
        if session.started_at.is_empty() {
            session.started_at = stamp;
        }
        session.operation_count += 1;
        match action.as_str() {
            "REMOVED" => session.actions.removed += 1,
            "TRASHED" => session.actions.trashed += 1,
            "SKIPPED" => session.actions.skipped += 1,
            "FAILED" => session.actions.failed += 1,
            "TASK_FAILED" => session.failed_tasks += 1,
            "REBUILT" => session.actions.rebuilt += 1,
            _ => session.actions.other += 1,
        }
    }

    if let Some(index) = open {
        let fallback = sessions
            .get(index)
            .map(|session| session.started_at.clone())
            .unwrap_or_default();
        close(&mut sessions, index, &fallback);
    }

    for session in sessions.iter_mut() {
        session.attribution = if !session.run_id.is_empty() {
            "run".to_string()
        } else {
            "command".to_string()
        };
    }
    sessions
}

pub fn parse_deletions(text: &str) -> Vec<DeletionEntry> {
    text.lines()
        .filter_map(|line| {
            if line.trim().is_empty() {
                return None;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() < 4 {
                return None;
            }
            Some(DeletionEntry {
                timestamp: parts[0].to_string(),
                mode: parts[1].to_string(),
                size_kb: parts[2].parse().ok(),
                status: parts[3].to_string(),
                path: parts.get(4).map(|value| value.to_string()).unwrap_or_default(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {

    #[test]
    fn control_characters_cannot_forge_a_record() {
        assert_eq!(sanitize("a\n[2026-01-01] [clean] REMOVED /x\u{1b}[2J"), "a [2026-01-01] [clean] REMOVED /x [2J");
    }
    use super::*;

    fn sample_log() -> String {
        [
            "",
            "# ========== clean run=1700000000-1-2 session started at 2023-11-14 22:13:20 ==========",
            "[2023-11-14 22:13:21] [clean run=1700000000-1-2] REMOVED /Users/me/Library/Caches/a (1.5MB)",
            "[2023-11-14 22:13:22] [clean run=1700000000-1-2] TRASHED /Users/me/Library/Logs/b (2KB)",
            "[2023-11-14 22:13:23] [clean run=1700000000-1-2] SKIPPED /Users/me/keep (whitelist)",
            "# ========== clean run=1700000000-1-2 session ended at 2023-11-14 22:13:24, 2 items, 1.5MB ==========",
            "",
        ]
        .join("\n")
    }

    #[test]
    fn parses_a_complete_session() {
        let sessions = parse_operations(&sample_log());
        assert_eq!(sessions.len(), 1);
        let session = &sessions[0];
        assert_eq!(session.command, "clean");
        assert_eq!(session.run_id, "1700000000-1-2");
        assert_eq!(session.attribution, "run");
        assert_eq!(session.started_at, "2023-11-14 22:13:20");
        assert_eq!(session.ended_at, "2023-11-14 22:13:24");
        assert_eq!(session.items, 2);
        assert_eq!(session.size, "1.5MB");
        assert_eq!(session.operation_count, 3);
        assert_eq!(session.actions.removed, 1);
        assert_eq!(session.actions.trashed, 1);
        assert_eq!(session.actions.skipped, 1);
    }

    #[test]
    fn parses_legacy_sessions_without_a_run_id() {
        let text = [
            "[2023-11-14 22:13:21] [installer] REMOVED /tmp/a (1KB)",
            "[2023-11-14 22:13:22] [installer] REBUILT /tmp/b",
        ]
        .join("\n");
        let sessions = parse_operations(&text);
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].attribution, "command");
        assert_eq!(sessions[0].actions.rebuilt, 1);
        assert_eq!(sessions[0].started_at, "2023-11-14 22:13:21");
    }

    #[test]
    fn ignores_lines_that_are_not_history() {
        let text = "garbage\n[not a record]\n# a comment\n";
        assert!(parse_operations(text).is_empty());
    }

    #[test]
    fn dry_runs_have_their_own_command_name() {
        let directory = tempfile::tempdir().unwrap();
        let paths = LogPaths::in_directory(directory.path());
        let mut session = Session::start(&paths, "clean", true, Date::now()).unwrap();
        session.log(Action::Removed, "/tmp/x", "", 100, Date::now());
        session.finish(Date::now()).unwrap();
        let text = fs::read_to_string(&paths.operations).unwrap();
        assert!(text.contains("clean-dry-run run="));
        let history = History::read(&paths, 20);
        assert_eq!(history.sessions[0].command, "clean-dry-run");
        assert_eq!(history.sessions[0].items, 1);
    }

    #[test]
    fn writes_and_reads_deletions() {
        let directory = tempfile::tempdir().unwrap();
        let paths = LogPaths::in_directory(directory.path());
        let session = Session::start(&paths, "uninstall", false, Date::now()).unwrap();
        session.log_deletion("trash", "ok", "/Applications/Acme.app", 2_048, Date::now());
        drop(session);
        let history = History::read(&paths, 20);
        assert_eq!(history.deletions.len(), 1);
        assert_eq!(history.deletions[0].mode, "trash");
        assert_eq!(history.deletions[0].size_kb, Some(2));
        assert_eq!(history.deletions[0].path, "/Applications/Acme.app");
    }

    #[test]
    fn limit_keeps_the_newest_entries() {
        let mut lines: Vec<String> = Vec::new();
        for index in 0..5 {
            lines.push(format!(
                "# ========== clean run=1-{}-0 session started at 2023-11-14 22:13:2{} ==========",
                index, index
            ));
            lines.push(format!(
                "# ========== clean run=1-{}-0 session ended at 2023-11-14 22:13:2{}, 0 items, 0B ==========",
                index, index
            ));
        }
        let sessions = parse_operations(&lines.join("\n"));
        assert_eq!(sessions.len(), 5);
        assert_eq!(tail(sessions, 2).len(), 2);
    }

    #[test]
    fn normalizes_limits() {
        assert_eq!(normalize_limit(0), DEFAULT_LIMIT);
        assert_eq!(normalize_limit(5), 5);
        assert_eq!(normalize_limit(5_000), MAX_LIMIT);
    }

    #[test]
    fn json_has_moles_top_level_shape() {
        let directory = tempfile::tempdir().unwrap();
        let paths = LogPaths::in_directory(directory.path());
        let history = History::read(&paths, 20);
        let text = serde_json::to_string(&history).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        for key in ["logs", "limit", "sessions", "deletions"] {
            assert!(value.get(key).is_some(), "missing {}", key);
        }
        assert!(value["logs"]["operations"].is_string());
        assert!(value["logs"]["deletions"].is_string());
    }

    #[test]
    fn session_fields_match_moles_json() {
        let directory = tempfile::tempdir().unwrap();
        let paths = LogPaths::in_directory(directory.path());
        let mut session = Session::start(&paths, "clean", false, Date::now()).unwrap();
        session.log(Action::Trashed, "/tmp/a", "", 4_096, Date::now());
        session.finish(Date::now()).unwrap();

        let history = History::read(&paths, 20);
        let value = serde_json::to_value(&history).unwrap();
        let entry = &value["sessions"][0];
        for key in [
            "command",
            "run_id",
            "attribution",
            "started_at",
            "ended_at",
            "items",
            "size",
            "operation_count",
            "failed_tasks",
            "actions",
        ] {
            assert!(entry.get(key).is_some(), "missing {}", key);
        }
        assert_eq!(entry["actions"]["trashed"], 1);
        assert_eq!(entry["actions"]["removed"], 0);
    }

    #[test]
    fn human_sizes_read_like_mole() {
        assert_eq!(human_size(0), "0B");
        assert_eq!(human_size(512), "512B");
        assert_eq!(human_size(2_048), "2KB");
        assert_eq!(human_size(1_572_864), "1.5MB");
    }
}
