//! How `maclean analyze` (lens) shows a disk map: a tree in the transcript
//! style when printed, and a folder browser on a terminal, drawn in place
//! like the other pickers. Both read the map the scan already holds, so
//! opening a folder is instant and nothing is measured twice.
use crate::tui::{self, Key, Tone};
use maclean_core::date::Date;
use maclean_core::lens::LensNode;
use maclean_core::lens_tree::LensItem;
use std::collections::HashMap;
use std::io;
use std::path::Path;

/// What the views need of a map entry; the exact walk and the Spotlight
/// preview produce different types.
pub trait Entry: Sized {
    fn label(&self) -> String;
    fn path(&self) -> &str;
    fn bytes(&self) -> i64;
    fn files(&self) -> i64;
    fn is_dir(&self) -> bool;
    /// The "N smaller items" row standing for what is too small to list.
    fn is_aggregate(&self) -> bool;
    fn entries(&self) -> &[Self];
}

impl Entry for LensItem {
    fn label(&self) -> String {
        if self.is_aggregate {
            format!("{} smaller items", self.aggregate_count)
        } else {
            self.name.clone()
        }
    }
    fn path(&self) -> &str {
        &self.path
    }
    fn bytes(&self) -> i64 {
        self.bytes
    }
    fn files(&self) -> i64 {
        self.files
    }
    fn is_dir(&self) -> bool {
        self.is_directory
    }
    fn is_aggregate(&self) -> bool {
        self.is_aggregate
    }
    fn entries(&self) -> &[Self] {
        &self.children
    }
}

impl Entry for LensNode {
    fn label(&self) -> String {
        self.name.clone()
    }
    fn path(&self) -> &str {
        &self.path
    }
    fn bytes(&self) -> i64 {
        self.bytes
    }
    fn files(&self) -> i64 {
        self.files
    }
    fn is_dir(&self) -> bool {
        self.is_directory
    }
    fn is_aggregate(&self) -> bool {
        self.name.ends_with(" smaller items") && !self.is_directory
    }
    fn entries(&self) -> &[Self] {
        &self.children
    }
}

/// Whether a folder can be opened in the browser: it has something listed.
fn openable<E: Entry>(entry: &E) -> bool {
    entry.is_dir() && !entry.is_aggregate() && !entry.entries().is_empty()
}

pub fn count(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();
    for (index, character) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(character);
    }
    if value < 0 {
        format!("-{}", out)
    } else {
        out
    }
}

fn short(path: &str, home: &Path) -> String {
    let home = home.to_string_lossy();
    match path.strip_prefix(home.as_ref()) {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{}", rest),
        _ => path.to_string(),
    }
}

fn bar(fraction: f64, cells: usize) -> String {
    tui::bar(fraction, cells, Tone::Accent)
}

fn percent(part: i64, whole: i64) -> String {
    if whole <= 0 {
        return "   ".to_string();
    }
    let value = part as f64 * 100.0 / whole as f64;
    if value > 0.0 && value < 1.0 {
        "<1%".to_string()
    } else {
        format!("{:>3}", format!("{:.0}%", value))
    }
}

fn styled_name<E: Entry>(entry: &E, name: &str) -> String {
    if entry.is_aggregate() {
        tui::tone(Tone::Dim, name)
    } else if entry.is_dir() {
        tui::tone(Tone::Info, name)
    } else {
        name.to_string()
    }
}

/// What an entry is, in a word or two: from the folder name for the folders
/// tools make, from the extension for files.
pub fn kind_of(name: &str, is_dir: bool) -> &'static str {
    let lower = name.to_ascii_lowercase();
    let extension = lower.rsplit_once('.').map(|(stem, ext)| if stem.is_empty() { "" } else { ext }).unwrap_or("");
    if is_dir {
        return match (lower.as_str(), extension) {
            (_, "app") => "App",
            (_, "photoslibrary") => "Photos library",
            (_, "musiclibrary") | (_, "tvlibrary") => "Media library",
            (_, "xcarchive") => "Xcode archive",
            (_, "bundle") | (_, "framework") | (_, "plugin") => "Bundle",
            ("node_modules", _) | ("target", _) | (".build", _) | ("build", _) | ("deriveddata", _) | ("pods", _)
            | ("dist", _) | (".gradle", _) | ("__pycache__", _) | (".next", _) | (".nuxt", _) | (".dart_tool", _)
            | (".venv", _) | ("venv", _) | (".tox", _) | ("vendor", _) => "Build output",
            (".git", _) | (".hg", _) | (".svn", _) => "Version control",
            ("caches", _) | ("cache", _) | (".cache", _) => "Cache",
            ("logs", _) => "Logs",
            _ => "Folder",
        };
    }
    match extension {
        "dmg" | "iso" | "sparseimage" | "sparsebundle" | "img" | "toast" => "Disk image",
        "pkg" | "mpkg" | "xip" => "Installer",
        "zip" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "tar" | "zst" | "lz4" => "Archive",
        "mp4" | "mov" | "mkv" | "avi" | "m4v" | "webm" | "wmv" | "flv" | "mts" => "Video",
        "mp3" | "m4a" | "wav" | "aiff" | "aif" | "flac" | "aac" | "ogg" | "opus" => "Audio",
        "jpg" | "jpeg" | "png" | "heic" | "heif" | "gif" | "tiff" | "tif" | "webp" | "raw" | "cr2" | "cr3" | "nef"
        | "arw" | "dng" | "psd" | "svg" | "bmp" => "Image",
        "pdf" | "doc" | "docx" | "pages" | "rtf" | "txt" | "md" | "odt" | "epub" | "tex" => "Document",
        "xls" | "xlsx" | "numbers" | "csv" | "tsv" => "Spreadsheet",
        "ppt" | "pptx" | "key" => "Presentation",
        "sqlite" | "sqlite3" | "db" | "realm" | "parquet" | "arrow" | "h5" | "npy" | "npz" => "Data",
        "safetensors" | "gguf" | "ckpt" | "pt" | "pth" | "onnx" | "mlmodel" | "bin" => "Model or binary",
        "rs" | "swift" | "py" | "js" | "ts" | "tsx" | "jsx" | "java" | "kt" | "c" | "h" | "cpp" | "hpp" | "m" | "go"
        | "rb" | "php" | "cs" | "sh" | "json" | "yaml" | "yml" | "toml" | "html" | "css" | "sql" => "Code",
        "log" => "Log",
        "apk" | "aab" | "ipa" | "exe" | "msi" | "deb" | "rpm" | "appimage" => "App package",
        "vmdk" | "vdi" | "qcow2" | "hdd" | "utm" | "pvm" => "Virtual machine",
        "ttf" | "otf" | "woff" | "woff2" => "Font",
        _ if lower == ".ds_store" => "Finder data",
        _ => "File",
    }
}

fn entry_kind<E: Entry>(entry: &E) -> &'static str {
    if entry.is_aggregate() {
        ""
    } else {
        kind_of(&entry.label(), entry.is_dir())
    }
}

/// The kinds that take the most of a folder, from what it lists directly:
/// `Video 12 GB · Disk image 3 GB`.
fn mostly<'a, E: Entry>(entries: impl Iterator<Item = (&'a E, i64)>) -> Option<String>
where
    E: 'a,
{
    let mut by_kind: HashMap<&'static str, i64> = HashMap::new();
    for (entry, bytes) in entries {
        let kind = entry_kind(entry);
        if !kind.is_empty() && kind != "Folder" {
            *by_kind.entry(kind).or_default() += bytes;
        }
    }
    let mut kinds: Vec<(&str, i64)> = by_kind.into_iter().filter(|(_, bytes)| *bytes > 0).collect();
    kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    if kinds.is_empty() {
        return None;
    }
    Some(
        kinds
            .iter()
            .take(3)
            .map(|(kind, bytes)| format!("{} {}", kind, tui::human_bytes(*bytes)))
            .collect::<Vec<_>>()
            .join(" · "),
    )
}

fn display_name<E: Entry>(entry: &E) -> String {
    let label = entry.label();
    if entry.is_dir() && !entry.is_aggregate() {
        format!("{}/", label)
    } else {
        label
    }
}

// MARK: - Printed tree

/// Room for the kind column; "Version control" is the longest kind.
const KIND_WIDTH: usize = 15;

/// Prints the map under a result line: the first level with bars, deeper
/// levels as a tree, every size with its share of the whole.
pub fn print_tree<E: Entry>(root: &E, home: &Path, top: usize, depth: i64, notes: &[String]) {
    tui::say(
        Tone::Accent,
        &format!("{} · {}", short(root.path(), home), tui::tone(Tone::Bold, &tui::human_bytes(root.bytes()))),
        notes,
    );
    if root.entries().is_empty() || depth <= 0 {
        return;
    }
    println!();
    let width = if tui::stdout_is_tty() { tui::width() } else { 100 };
    for child in root.entries().iter().take(top) {
        let size = format!("{:>9}", tui::human_bytes(child.bytes()));
        let line = format!(
            "  {}  {}  {}  {}  {}",
            tui::tone(Tone::Bold, &size),
            bar(child.bytes() as f64 / root.bytes().max(1) as f64, 10),
            tui::tone(Tone::Dim, &percent(child.bytes(), root.bytes())),
            tui::tone(Tone::Dim, &tui::pad(entry_kind(child), KIND_WIDTH)),
            styled_name(child, &tui::truncate_middle(&display_name(child), width.saturating_sub(33 + KIND_WIDTH + 2).max(16)))
        );
        println!("{}", line);
        if child.is_dir() && depth > 1 {
            print_branch(child, root.bytes(), top, depth - 1, "", width);
        }
    }
    if root.entries().len() > top {
        println!("{}", tui::hint(&format!("… {} more at this level (--top to show more)", root.entries().len() - top)));
    }
}

fn print_branch<E: Entry>(node: &E, total: i64, top: usize, remaining: i64, prefix: &str, width: usize) {
    if remaining <= 0 {
        return;
    }
    let shown: Vec<&E> = node.entries().iter().take(top).collect();
    for (index, child) in shown.iter().enumerate() {
        let last = index + 1 == shown.len();
        let branch = if last { "└─ " } else { "├─ " };
        let size = format!("{:>9}", tui::human_bytes(child.bytes()));
        let room = width.saturating_sub(33 + KIND_WIDTH + 2 + prefix.chars().count() + 3).max(12);
        println!(
            "  {}  {}  {}  {}  {}{}",
            size,
            " ".repeat(10),
            tui::tone(Tone::Dim, &percent(child.bytes(), total)),
            tui::tone(Tone::Dim, &tui::pad(entry_kind(*child), KIND_WIDTH)),
            tui::tone(Tone::Dim, &format!("{}{}", prefix, branch)),
            styled_name(*child, &tui::truncate_middle(&display_name(*child), room))
        );
        if child.is_dir() {
            let next = format!("{}{}", prefix, if last { "   " } else { "│  " });
            print_branch(*child, total, top, remaining - 1, &next, width);
        }
    }
}

// MARK: - Browser

/// What was removed while browsing: path to bytes. The map is not scanned
/// again; sizes above a removed item are shown without it.
#[derive(Default)]
struct Removed {
    paths: HashMap<String, i64>,
}

impl Removed {
    fn contains(&self, path: &str) -> bool {
        self.paths.contains_key(path)
    }

    /// Bytes removed at or under `path`.
    fn under(&self, path: &str) -> i64 {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        self.paths
            .iter()
            .filter(|(removed, _)| removed.as_str() == path || removed.starts_with(&prefix))
            .map(|(_, bytes)| *bytes)
            .sum()
    }

    fn size<E: Entry>(&self, entry: &E) -> i64 {
        if self.paths.is_empty() {
            entry.bytes()
        } else {
            (entry.bytes() - self.under(entry.path())).max(0)
        }
    }
}

/// Browses the map on a terminal: ↑↓ to move, → or enter to open a folder,
/// ← to go up, space to mark, d to move the marked items (or the one under
/// the cursor) to the Trash after a confirmation, o to show it in Finder,
/// q to finish. The transcript keeps one line for what was analyzed and one
/// for what was removed.
pub fn browse<E: Entry>(
    first: &E,
    home: &Path,
    summary: &str,
    rescan: &mut dyn FnMut() -> Option<(E, String)>,
) -> io::Result<()> {
    let mut live = tui::Live::enter()?;
    // After r, the fresh map replaces the one the scan handed over.
    let mut fresh: Option<E> = None;
    let mut summary = summary.to_string();
    // The folders opened, as indexes from the root, with the cursor and
    // scroll each had, so going back lands where you left.
    let mut trail: Vec<(usize, usize, usize)> = Vec::new();
    let mut cursor = 0usize;
    let mut offset = 0usize;
    let mut notice: Option<(Tone, String)> = None;
    let mut marked: Vec<String> = Vec::new();
    let mut removed = Removed::default();
    let mut session: Option<crate::history::Session> = None;
    let mut moved = (0usize, 0i64);
    let removal = crate::interactive::Removal::preferred();
    loop {
        let root: &E = fresh.as_ref().unwrap_or(first);
        let mut want_rescan = false;
        let mut here = root;
        for (index, _, _) in &trail {
            here = &here.entries()[*index];
        }
        // Removed items drop out of the list; the cursor moves over them.
        let visible: Vec<&E> = here.entries().iter().filter(|entry| !removed.contains(entry.path())).collect();
        cursor = cursor.min(visible.len().saturating_sub(1));
        let rows = tui::height().saturating_sub(10).clamp(1, 40);
        offset = tui::scroll(cursor, offset, rows);
        let view = View { root, here, visible: &visible, home, cursor, offset, rows, level: trail.len(), marked: &marked, removed: &removed, removal };
        live.draw(&frame(&view, notice.take()))?;

        match tui::read_key()? {
            Key::Up => cursor = cursor.saturating_sub(1),
            Key::Down => {
                if cursor + 1 < visible.len() {
                    cursor += 1;
                }
            }
            Key::PageUp => cursor = cursor.saturating_sub(rows),
            Key::PageDown => cursor = (cursor + rows).min(visible.len().saturating_sub(1)),
            Key::Enter | Key::Right | Key::Char('l') => {
                if let Some(entry) = visible.get(cursor) {
                    if openable(*entry) {
                        // Index in the full list, which the trail walks.
                        let index = here.entries().iter().position(|item| item.path() == entry.path()).unwrap_or(0);
                        trail.push((index, cursor, offset));
                        cursor = 0;
                        offset = 0;
                    } else if entry.is_aggregate() {
                        notice = Some((Tone::Dim, "Too small to list one by one".to_string()));
                    }
                }
            }
            Key::Left | Key::Backspace | Key::Char('h') => {
                if let Some((_, previous, scrolled)) = trail.pop() {
                    cursor = previous;
                    offset = scrolled;
                }
            }
            Key::Escape => {
                if !marked.is_empty() {
                    marked.clear();
                    notice = Some((Tone::Dim, "Marks cleared".to_string()));
                } else {
                    match trail.pop() {
                        Some((_, previous, scrolled)) => {
                            cursor = previous;
                            offset = scrolled;
                        }
                        None => break,
                    }
                }
            }
            Key::Toggle => {
                if let Some(entry) = visible.get(cursor).filter(|entry| !entry.is_aggregate()) {
                    let path = entry.path().to_string();
                    match marked.iter().position(|item| *item == path) {
                        Some(at) => {
                            marked.remove(at);
                        }
                        None => marked.push(path),
                    }
                    if cursor + 1 < visible.len() {
                        cursor += 1;
                    }
                }
            }
            Key::Char('d') | Key::Char('D') | Key::Char('x') => {
                let targets: Vec<(String, i64, bool)> = if marked.is_empty() {
                    visible
                        .get(cursor)
                        .filter(|entry| !entry.is_aggregate())
                        .map(|entry| vec![(entry.path().to_string(), removed.size(*entry), entry.is_dir())])
                        .unwrap_or_default()
                } else {
                    marked.iter().filter_map(|path| find(root, path).map(|entry| (path.clone(), removed.size(entry), entry.is_dir()))).collect()
                };
                if targets.is_empty() {
                    notice = Some((Tone::Dim, "Nothing to remove here".to_string()));
                    continue;
                }
                live.leave();
                let outcome = remove(&targets, home, removal)?;
                live = tui::Live::enter()?;
                let Some(outcome) = outcome else {
                    notice = Some((Tone::Dim, "Nothing was removed".to_string()));
                    continue;
                };
                if session.is_none() {
                    session = crate::history::Session::start(&crate::history::LogPaths::from_environment(), "analyze", false, Date::now()).ok();
                }
                for (path, bytes) in &outcome.trashed {
                    removed.paths.insert(path.clone(), *bytes);
                    if let Some(session) = session.as_mut() {
                        if removal.permanent {
                            session.log(crate::history::Action::Removed, path, "", *bytes, Date::now());
                            session.log_deletion("permanent", "ok", path, *bytes, Date::now());
                        } else {
                            session.log(crate::history::Action::Trashed, path, "", *bytes, Date::now());
                            session.log_deletion("trash", "ok", path, *bytes, Date::now());
                        }
                    }
                }
                marked.retain(|path| !removed.contains(path));
                let bytes: i64 = outcome.trashed.iter().map(|(_, bytes)| *bytes).sum();
                moved.0 += outcome.trashed.len();
                moved.1 += bytes;
                notice = Some(match (outcome.trashed.len(), outcome.failed.first()) {
                    (0, Some((path, reason))) => (Tone::Danger, format!("Not removed: {} · {}", name_of(path), reason)),
                    (count, None) => (Tone::Success, format!("{} {} · {}", removal.done(), items(count), tui::human_bytes(bytes))),
                    (count, Some(_)) => (
                        Tone::Warning,
                        format!("{} {} · {}; {} could not be removed", removal.done(), items(count), tui::human_bytes(bytes), outcome.failed.len()),
                    ),
                });
            }
            Key::Char('r') | Key::Char('R') => want_rescan = true,
            Key::Char('o') | Key::Char('O') => {
                let target = visible.get(cursor).filter(|entry| !entry.is_aggregate()).map(|entry| entry.path().to_string());
                let target = target.unwrap_or_else(|| here.path().to_string());
                let shown = std::process::Command::new("/usr/bin/open")
                    .args(["-R", &target])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success());
                notice = Some(if shown { (Tone::Success, "Shown in Finder".to_string()) } else { (Tone::Danger, "Could not show it in Finder".to_string()) });
            }
            Key::Quit => break,
            _ => {}
        }
        if want_rescan {
            // Back to the same folder in the new map, as far as it still exists.
            let at = here.path().to_string();
            live.leave();
            let result = rescan();
            live = tui::Live::enter()?;
            match result {
                Some((tree, text)) => {
                    fresh = Some(tree);
                    summary = text;
                    removed = Removed::default();
                    marked.clear();
                    trail = trail_to(fresh.as_ref().unwrap_or(first), &at);
                    cursor = 0;
                    offset = 0;
                    notice = Some((Tone::Success, "Mapped again".to_string()));
                }
                None => notice = Some((Tone::Danger, "Could not map it again".to_string())),
            }
        }
    }
    live.leave();
    let root: &E = fresh.as_ref().unwrap_or(first);
    if let Some(mut session) = session {
        let _ = session.finish(Date::now());
    }
    let total = removed.size(root);
    let mut lines = vec![summary];
    if moved.0 > 0 {
        lines.push(tui::tone(Tone::Success, &format!("{} {} · {}", removal.done(), items(moved.0), tui::human_bytes(moved.1))));
    }
    tui::say(Tone::Accent, &format!("Analyzed {} · {}", short(root.path(), home), tui::human_bytes(total)), &lines);
    Ok(())
}

fn items(count: usize) -> String {
    tui::amount(count, "item")
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The indexes that lead from `root` to `path`, or as near as the map goes.
fn trail_to<E: Entry>(root: &E, path: &str) -> Vec<(usize, usize, usize)> {
    let mut trail = Vec::new();
    let mut here = root;
    while here.path() != path {
        let next = here.entries().iter().enumerate().find(|(_, entry)| {
            openable(*entry) && (entry.path() == path || path.starts_with(&format!("{}/", entry.path().trim_end_matches('/'))))
        });
        let Some((index, entry)) = next else { break };
        trail.push((index, 0, 0));
        here = entry;
    }
    trail
}

/// The entry at `path`, walking down from `root` by prefix.
fn find<'a, E: Entry>(root: &'a E, path: &str) -> Option<&'a E> {
    let mut here = root;
    loop {
        if here.path() == path {
            return Some(here);
        }
        here = here.entries().iter().find(|entry| {
            !entry.is_aggregate() && (entry.path() == path || path.starts_with(&format!("{}/", entry.path().trim_end_matches('/'))))
        })?;
    }
}

struct Outcome {
    trashed: Vec<(String, i64)>,
    failed: Vec<(String, String)>,
}

/// Asks, then deletes `targets` (or moves them to the Trash, per the
/// setting) through the same checks as the
/// app's file lists: home folders, the folders it is made of and anything
/// outside the home, /Applications, /Users/Shared and other disks are refused.
/// None when the answer was no or nothing could go.
fn remove(targets: &[(String, i64, bool)], home: &Path, removal: crate::interactive::Removal) -> io::Result<Option<Outcome>> {
    let known: HashMap<String, i64> = targets.iter().map(|(path, bytes, _)| (path.clone(), *bytes)).collect();
    let paths: Vec<String> = targets.iter().map(|(path, _, _)| path.clone()).collect();
    let check = crate::engine_cmd::trash_files(&paths, &known, false, removal.permanent, home);
    let refused: HashMap<String, String> = check.failures.iter().map(|failure| (failure.path.clone(), failure.reason.clone())).collect();
    let allowed: Vec<&(String, i64, bool)> = targets.iter().filter(|(path, _, _)| !refused.contains_key(path)).collect();
    if allowed.is_empty() {
        return Ok(Some(Outcome { trashed: Vec::new(), failed: check.failures.into_iter().map(|failure| (failure.path, failure.reason)).collect() }));
    }
    let bytes: i64 = allowed.iter().map(|(_, bytes, _)| *bytes).sum();
    let mut lines = vec![format!("{} · {}. {}", tui::amount(allowed.len(), "item"), tui::human_bytes(bytes), removal.promise(allowed.len()))];
    for (path, size, is_dir) in allowed.iter().take(6) {
        lines.push(tui::tone(
            Tone::Dim,
            &format!("{:>9}  {}{}", tui::human_bytes(*size), short(path, home), if *is_dir { "/" } else { "" }),
        ));
    }
    if allowed.len() > 6 {
        lines.push(tui::tone(Tone::Dim, &format!("… and {} more", allowed.len() - 6)));
    }
    for (path, reason) in refused.iter().take(3) {
        lines.push(tui::tone(Tone::Warning, &format!("Left alone: {} ({})", short(path, home), reason.trim_start_matches("refused: "))));
    }
    let title = if allowed.len() == 1 {
        removal.question(name_of(&allowed[0].0))
    } else {
        removal.question(&format!("these {} items", allowed.len()))
    };
    if !tui::confirm(&title, &lines, removal.answers(allowed.len()))? {
        return Ok(None);
    }
    let chosen: Vec<String> = allowed.iter().map(|(path, _, _)| path.clone()).collect();
    let spinner = tui::Spinner::start(removal.doing());
    let result = crate::engine_cmd::trash_files(&chosen, &known, true, removal.permanent, home);
    spinner.stop();
    let failed: HashMap<String, String> = result.failures.iter().map(|failure| (failure.path.clone(), failure.reason.clone())).collect();
    let mut outcome = Outcome {
        trashed: allowed
            .iter()
            .filter(|(path, _, _)| !failed.contains_key(path))
            .map(|(path, bytes, _)| (path.clone(), *bytes))
            .collect(),
        failed: refused.into_iter().collect(),
    };
    outcome.failed.extend(failed);
    Ok(Some(outcome))
}

struct View<'a, E: Entry> {
    root: &'a E,
    here: &'a E,
    visible: &'a [&'a E],
    home: &'a Path,
    cursor: usize,
    offset: usize,
    rows: usize,
    level: usize,
    marked: &'a [String],
    removed: &'a Removed,
    removal: crate::interactive::Removal,
}

fn frame<E: Entry>(view: &View<'_, E>, notice: Option<(Tone, String)>) -> Vec<String> {
    let View { root, here, visible, home, cursor, offset, rows, level, marked, removed, removal } = *view;
    let width = tui::width();
    let inner = width.saturating_sub(4).max(10);
    let here_bytes = removed.size(here);
    let mut body = vec![format!(
        "{}  {}",
        tui::tone(Tone::Bold, "Analyze"),
        tui::tone(Tone::Dim, &tui::truncate_middle(&short(here.path(), home), inner.saturating_sub(10)))
    )];
    let mut facts = format!("{} · {} files", tui::human_bytes(here_bytes), count(here.files()));
    if level > 0 {
        facts.push_str(&format!(" · {} of {}", percent(here_bytes, removed.size(root)).trim(), short(root.path(), home)));
    }
    body.push(match notice {
        Some((tone, text)) => tui::tone(tone, &text),
        None => tui::tone(Tone::Dim, &facts),
    });
    body.push(match mostly(visible.iter().map(|entry| (*entry, removed.size(*entry)))) {
        Some(kinds) => tui::tone(Tone::Dim, &tui::truncate_middle(&format!("Mostly {}", kinds), inner)),
        None => String::new(),
    });
    body.push(String::new());
    if visible.is_empty() {
        body.push(tui::tone(Tone::Dim, "  Empty, or nothing here could be read."));
    }
    // Name room: cursor, mark, size, bar, share, kind and the gaps.
    let kind_width = if inner >= 70 { KIND_WIDTH } else { 0 };
    let room = inner.saturating_sub(2 + 2 + 9 + 2 + 10 + 2 + 3 + 2 + kind_width + 2 + 2).max(8);
    for (position, entry) in visible.iter().enumerate().skip(offset).take(rows) {
        let active = position == cursor;
        let picked = marked.iter().any(|path| path == entry.path());
        let bytes = removed.size(*entry);
        let name = tui::truncate_middle(&display_name(*entry), room);
        let more = if openable(*entry) { tui::tone(Tone::Dim, " ›") } else { String::new() };
        let size = format!("{:>9}", tui::human_bytes(bytes));
        let mark = if picked {
            tui::tone(Tone::Accent, "●")
        } else if marked.is_empty() {
            " ".to_string()
        } else {
            tui::tone(Tone::Dim, "○")
        };
        let kind = if kind_width > 0 { format!("{}  ", tui::tone(Tone::Dim, &tui::pad(entry_kind(*entry), kind_width))) } else { String::new() };
        let line = format!(
            "{} {} {}  {}  {}  {}{}{}",
            if active { tui::tone(Tone::Accent, "❯") } else { " ".to_string() },
            mark,
            if active { tui::tone(Tone::AccentBold, &size) } else { tui::tone(Tone::Bold, &size) },
            bar(bytes as f64 / here_bytes.max(1) as f64, 10),
            tui::tone(Tone::Dim, &percent(bytes, here_bytes)),
            kind,
            if active { tui::tone(Tone::AccentBold, &name) } else { styled_name(*entry, &name) },
            more
        );
        body.push(line);
    }
    if visible.len() > rows {
        body.push(tui::tone(Tone::Dim, &format!("  {}–{} of {}", offset + 1, (offset + rows).min(visible.len()), visible.len())));
    }
    let mut lines = tui::panel(&body, width, Tone::Dim);
    let marked_text;
    let mut pairs = vec![("↑↓", "move"), ("→", "open")];
    if level > 0 {
        pairs.push(("←", "back"));
    }
    pairs.push(("space", "mark"));
    if marked.is_empty() {
        pairs.push(("d", removal.key()));
    } else {
        let bytes: i64 = marked.iter().filter_map(|path| find(root, path)).map(|entry| removed.size(entry)).sum();
        marked_text = format!("{} {} marked ({})", removal.key(), marked.len(), tui::human_bytes(bytes));
        pairs.push(("d", marked_text.as_str()));
    }
    pairs.push(("o", "Finder"));
    pairs.push(("r", "rescan"));
    pairs.push(("q", "done"));
    lines.extend(tui::hints(&tui::keys(&pairs)));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, bytes: i64, children: Vec<LensNode>) -> LensNode {
        LensNode {
            path: format!("/home/u/{}", name),
            name: name.to_string(),
            bytes,
            files: 1,
            is_directory: !children.is_empty(),
            children,
        }
    }

    #[test]
    fn shares_read_like_people_write_them() {
        assert_eq!(percent(1, 1000), "<1%");
        assert_eq!(percent(500, 1000), "50%");
        assert_eq!(percent(1000, 1000), "100%");
        assert_eq!(percent(0, 0), "   ");
    }

    #[test]
    fn only_listed_folders_open() {
        let folder = node("src", 10, vec![node("a.rs", 10, vec![])]);
        let file = node("a.rs", 10, vec![]);
        let small = LensNode { name: "12 smaller items".into(), ..node("x", 5, vec![]) };
        assert!(openable(&folder));
        assert!(!openable(&file));
        assert!(!openable(&small) && small.is_aggregate());
    }

    #[test]
    fn kinds_read_from_names() {
        assert_eq!(kind_of("Movie.MOV", false), "Video");
        assert_eq!(kind_of("Xcode.app", true), "App");
        assert_eq!(kind_of("node_modules", true), "Build output");
        assert_eq!(kind_of("macOS.dmg", false), "Disk image");
        assert_eq!(kind_of(".zshrc", false), "File", "a dot file has no extension");
        assert_eq!(kind_of("notes", true), "Folder");
    }

    #[test]
    fn removed_items_come_off_every_size_above_them() {
        let tree = node("a", 100, vec![node("a/b", 60, vec![node("a/b/c.mov", 60, vec![])]), node("a/d.zip", 40, vec![])]);
        let mut removed = Removed::default();
        removed.paths.insert("/home/u/a/b/c.mov".to_string(), 60);
        assert_eq!(removed.size(&tree), 40);
        assert_eq!(removed.size(&tree.children[0]), 0);
        assert_eq!(removed.size(&tree.children[1]), 40);
        assert!(find(&tree, "/home/u/a/b/c.mov").is_some());
        assert!(find(&tree, "/home/u/a/bc").is_none());
    }

    #[test]
    fn the_biggest_kinds_lead() {
        let movie = node("m.mov", 70, vec![]);
        let zip = node("z.zip", 20, vec![]);
        let folder = node("f", 500, vec![node("f/x", 500, vec![])]);
        let text = mostly([(&movie, 70), (&zip, 20), (&folder, 500)].into_iter()).unwrap();
        assert!(text.starts_with("Video") && text.contains("Archive") && !text.contains("Folder"), "{}", text);
    }

    #[test]
    fn counts_group_thousands() {
        assert_eq!(count(0), "0");
        assert_eq!(count(1234), "1,234");
        assert_eq!(count(1234567), "1,234,567");
    }
}
