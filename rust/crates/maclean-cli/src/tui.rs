//! Terminal UI: the welcome panel and menu shown when the binary runs with no
//! arguments on a terminal, selection lists, confirmations, spinners, and the
//! transcript-style lines every command prints.
//!
//! The layout follows a conversational terminal: rounded panels, a `⏺` line
//! per result with its detail hanging under `⎿`, and selectors that draw in
//! place below the output instead of taking over the screen. The colours are
//! MacLean's own palette.
//!
//! Nothing here performs a removal itself. Every action hands back a choice
//! that the caller runs through the normal flag path, so interactive flows
//! obey the same dry-run and confirmation rules as the flags.

use crossterm::cursor::{Hide, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, disable_raw_mode, enable_raw_mode};
use std::io::{self, IsTerminal, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub fn stdin_is_tty() -> bool {
    io::stdin().is_terminal()
}

pub fn stdout_is_tty() -> bool {
    io::stdout().is_terminal()
}

/// Colour is off for pipes and for `NO_COLOR`, and whenever `TERM` is `dumb`.
pub fn color_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        // no-color.org: set and not empty.
        if std::env::var_os("NO_COLOR").map_or(false, |value| !value.is_empty()) {
            return false;
        }
        if std::env::var("TERM").map(|term| term == "dumb").unwrap_or(false) {
            return false;
        }
        if std::env::var("CLICOLOR").map(|value| value == "0").unwrap_or(false) {
            return false;
        }
        stdout_is_tty()
    })
}

fn truecolor() -> bool {
    static TRUECOLOR: OnceLock<bool> = OnceLock::new();
    *TRUECOLOR.get_or_init(|| {
        std::env::var("COLORTERM")
            .map(|value| value.contains("truecolor") || value.contains("24bit"))
            .unwrap_or(false)
    })
}

/// MacLean's palette. The app's light and dark values are averaged into
/// mid-tones that stay readable on light and dark terminals alike.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Rose, the app accent: headings, the cursor, the selected row.
    Accent,
    /// Sage: something finished.
    Success,
    /// Sand: needs a look before it is removed.
    Warning,
    /// Brick: failed or permanent.
    Danger,
    /// Slate: neutral facts.
    Info,
    Dim,
    Bold,
    AccentBold,
}

fn sgr(tone: Tone) -> &'static str {
    let rich = truecolor();
    match tone {
        Tone::Accent => if rich { "38;2;196;142;146" } else { "38;5;174" },
        Tone::AccentBold => if rich { "1;38;2;196;142;146" } else { "1;38;5;174" },
        Tone::Success => if rich { "38;2;120;154;130" } else { "38;5;108" },
        Tone::Warning => if rich { "38;2;201;162;126" } else { "38;5;180" },
        Tone::Danger => if rich { "38;2;191;89;106" } else { "38;5;167" },
        Tone::Info => if rich { "38;2;121;146;168" } else { "38;5;110" },
        Tone::Dim => "2",
        Tone::Bold => "1",
    }
}

/// Applies a colour only when colour is enabled, so piped output stays plain.
pub fn paint(enabled: bool, tone: Tone, text: &str) -> String {
    if !enabled || text.is_empty() {
        return text.to_string();
    }
    format!("\u{1b}[{}m{}\u{1b}[0m", sgr(tone), text)
}

/// `paint` with the process-wide colour setting.
pub fn tone(tone: Tone, text: &str) -> String {
    paint(color_enabled(), tone, text)
}

pub fn human_bytes(bytes: i64) -> String {
    if bytes <= 0 {
        return "0 B".to_string();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < units.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        return format!("{} B", bytes);
    }
    let decimals = if unit == 1 { 0 } else { 1 };
    let text = format!("{:.*}", decimals, value);
    let text = if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    };
    format!("{} {}", text, units[unit])
}

// MARK: - Measuring styled text

/// Columns one character takes: 0 for combining marks and joiners, 2 for
/// East Asian wide characters and emoji, 1 otherwise. Covers the ranges app
/// and folder names use; not a full Unicode width table.
pub fn char_width(character: char) -> usize {
    let code = character as u32;
    match code {
        0x0300..=0x036F | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F => 0,
        0x1100..=0x115F
        | 0x231A..=0x231B
        | 0x23E9..=0x23EC
        | 0x23F0
        | 0x23F3
        | 0x25FD..=0x25FE
        | 0x2614..=0x2615
        | 0x2648..=0x2653
        | 0x26A1
        | 0x26AA..=0x26AB
        | 0x26BD..=0x26BE
        | 0x26C4..=0x26C5
        | 0x26D4
        | 0x26EA
        | 0x26F2..=0x26F5
        | 0x26FA
        | 0x26FD
        | 0x2705
        | 0x270A..=0x270B
        | 0x2728
        | 0x274C
        | 0x2757
        | 0x2795..=0x2797
        | 0x27B0
        | 0x2B1B..=0x2B1C
        | 0x2B50
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F680..=0x1F6FF
        | 0x1F900..=0x1F9FF
        | 0x1FA70..=0x1FAFF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Columns a string takes on screen, ignoring colour escapes.
pub fn visible_width(text: &str) -> usize {
    let mut width = 0;
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' {
            for next in chars.by_ref() {
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            width += char_width(character);
        }
    }
    width
}

/// Cuts a styled string to `width` columns, ending in `…` when it had to cut.
/// Colour escapes are kept whole and closed.
pub fn clip(text: &str, width: usize) -> String {
    if visible_width(text) <= width {
        return text.to_string();
    }
    if width == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut shown = 0;
    let mut styled = false;
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character == '\u{1b}' {
            out.push(character);
            for next in chars.by_ref() {
                out.push(next);
                if next.is_ascii_alphabetic() {
                    break;
                }
            }
            styled = true;
            continue;
        }
        let columns = char_width(character);
        // Leave one column for the ellipsis.
        if shown + columns + 1 > width {
            break;
        }
        out.push(character);
        shown += columns;
    }
    out.push('…');
    if styled {
        out.push_str("\u{1b}[0m");
    }
    out
}

/// Pads a styled string with spaces to `width` columns, clipping if longer.
pub fn pad(text: &str, width: usize) -> String {
    let clipped = clip(text, width);
    let fill = width.saturating_sub(visible_width(&clipped));
    format!("{}{}", clipped, " ".repeat(fill))
}

/// Shortens `path` to `width` columns by cutting its middle, so both the
/// start and the name at the end stay readable.
pub fn truncate_middle(path: &str, width: usize) -> String {
    if width == 0 || visible_width(path) <= width {
        return path.to_string();
    }
    if width <= 3 {
        return clip(path, width);
    }
    let head_room = (width - 1) / 2;
    let tail_room = width - head_room - 1;
    let mut start = String::new();
    let mut used = 0;
    for character in path.chars() {
        let columns = char_width(character);
        if used + columns > head_room {
            break;
        }
        start.push(character);
        used += columns;
    }
    let mut end: Vec<char> = Vec::new();
    let mut used = 0;
    for character in path.chars().rev() {
        let columns = char_width(character);
        if used + columns > tail_room {
            break;
        }
        end.push(character);
        used += columns;
    }
    end.reverse();
    format!("{}…{}", start, end.into_iter().collect::<String>())
}

/// The terminal width used for panels and rows: the real width, at most 110
/// columns so panels never sprawl across a wide window, and never wider than
/// the window however narrow it is.
pub fn width() -> usize {
    // One column short of the edge: a line that fills the last column makes
    // some terminals wrap, which would break redrawing in place.
    terminal::size()
        .map(|(columns, _)| (columns as usize).saturating_sub(1))
        .unwrap_or(80)
        .clamp(12, 110)
}

pub(crate) fn height() -> usize {
    terminal::size().map(|(_, rows)| rows as usize).unwrap_or(24).max(4)
}

// MARK: - Transcript lines

/// A result line: `⏺ text`, the dot coloured by `kind`.
pub fn bullet(kind: Tone, text: &str) -> String {
    format!("{} {}", tone(kind, "⏺"), text)
}

/// Detail under a result line: the first line hangs on `⎿`, the rest align
/// under it.
pub fn detail(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            if index == 0 {
                format!("  {}  {}", tone(Tone::Dim, "⎿"), line)
            } else {
                format!("     {}", line)
            }
        })
        .collect()
}

/// Prints a result line with its detail, clipped to the terminal width when
/// stdout is a terminal.
/// Output lines are printed whole and left to the terminal to wrap: they are
/// what a dry run or a failure is about, so cutting them would hide the part
/// of a path that says what is removed.
pub fn say(kind: Tone, text: &str, lines: &[String]) {
    println!("{}", bullet(kind, text));
    for line in detail(lines) {
        println!("{}", line);
    }
}

/// A bar `cells` wide for `fraction` (0 to 1) in `fill`, in eighths so
/// small differences show; the empty part is dim dots.
pub fn bar(fraction: f64, cells: usize, fill: Tone) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    let eighths = (fraction * (cells * 8) as f64).round() as usize;
    let full = (eighths / 8).min(cells);
    let mut filled = "█".repeat(full);
    let mut used = full;
    if full < cells && eighths % 8 > 0 {
        filled.push_str(PARTS[eighths % 8]);
        used += 1;
    }
    format!("{}{}", tone(fill, &filled), tone(Tone::Dim, &"·".repeat(cells - used)))
}

/// The tone for how full something is: calm, then warning, then danger.
pub fn load_tone(percent: f64) -> Tone {
    if percent >= 90.0 {
        Tone::Danger
    } else if percent >= 75.0 {
        Tone::Warning
    } else {
        Tone::Success
    }
}

/// A dim hint line, indented to sit under results.
pub fn hint(text: &str) -> String {
    format!("  {}", tone(Tone::Dim, text))
}

/// A key footer as dim hint lines, broken between keys so none is cut off
/// on a narrow window.
pub fn hints(text: &str) -> Vec<String> {
    let room = width().saturating_sub(4).max(20);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for part in text.split(" · ") {
        if !line.is_empty() && visible_width(&line) + 3 + visible_width(part) > room {
            lines.push(hint(&line));
            line.clear();
        }
        if !line.is_empty() {
            line.push_str(" · ");
        }
        line.push_str(part);
    }
    if !line.is_empty() {
        lines.push(hint(&line));
    }
    lines
}

/// "1 item", "3 items".
pub fn amount(count: usize, noun: &str) -> String {
    if count == 1 {
        format!("1 {}", noun)
    } else {
        format!("{} {}s", count, noun)
    }
}

/// Plain text broken into lines of at most `width` columns, between words.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(10);
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        if !line.is_empty() && visible_width(&line) + 1 + visible_width(word) > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// A rounded panel around `lines`, `width` columns wide.
pub fn panel(lines: &[String], width: usize, border: Tone) -> Vec<String> {
    let inner = width.saturating_sub(4).max(10);
    let edge = |text: &str| tone(border, text);
    let mut out = vec![edge(&format!("╭{}╮", "─".repeat(inner + 2)))];
    for line in lines {
        out.push(format!("{} {} {}", edge("│"), pad(line, inner), edge("│")));
    }
    out.push(edge(&format!("╰{}╯", "─".repeat(inner + 2))));
    out
}

/// Keys and what they do, joined the way a footer reads: `↑↓ move · enter select`.
pub fn keys(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, action)| format!("{} {}", key, action))
        .collect::<Vec<_>>()
        .join(" · ")
}

// MARK: - Drawing in place

/// Raw mode for a selector drawn below the existing output. Restores the
/// terminal even when a draw or a read fails: raw mode off, cursor visible,
/// the frame erased.
pub(crate) struct Live {
    active: bool,
    height: usize,
}

impl Live {
    pub(crate) fn enter() -> io::Result<Live> {
        enable_raw_mode()?;
        execute!(io::stdout(), Hide)?;
        Ok(Live { active: true, height: 0 })
    }

    /// Replaces the previous frame with `lines`, each cut to fit one row so
    /// nothing wraps and the next redraw knows how far up to go.
    pub(crate) fn draw(&mut self, lines: &[String]) -> io::Result<()> {
        let limit = terminal::size().map(|(columns, _)| columns as usize).unwrap_or(80).saturating_sub(1);
        // A frame taller than the window would scroll its top away and the
        // next redraw would rewind too little; keep the bottom, where the
        // cursor row and the keys are.
        let fits = height().saturating_sub(1).max(1);
        let lines = if lines.len() > fits { &lines[lines.len() - fits..] } else { lines };
        let mut frame = self.rewind();
        frame.push_str(
            &lines
                .iter()
                .map(|line| clip(line, limit))
                .collect::<Vec<_>>()
                .join("\r\n"),
        );
        let mut stdout = io::stdout();
        stdout.write_all(frame.as_bytes())?;
        stdout.flush()?;
        self.height = lines.len();
        Ok(())
    }

    fn rewind(&self) -> String {
        let mut text = String::from("\r");
        if self.height > 1 {
            text.push_str(&format!("\u{1b}[{}A", self.height - 1));
        }
        text.push_str("\u{1b}[J");
        text
    }

    pub(crate) fn leave(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut stdout = io::stdout();
        let _ = stdout.write_all(self.rewind().as_bytes());
        let _ = execute!(stdout, Show);
        let _ = disable_raw_mode();
        let _ = stdout.flush();
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.leave();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Escape,
    Quit,
    Toggle,
    Backspace,
    PageUp,
    PageDown,
    Char(char),
}

pub fn decode_key(event: KeyEvent) -> Option<Key> {
    if event.kind == KeyEventKind::Release {
        return None;
    }
    let control = event.modifiers.contains(KeyModifiers::CONTROL);
    match event.code {
        KeyCode::Up => Some(Key::Up),
        KeyCode::Down => Some(Key::Down),
        KeyCode::Left => Some(Key::Left),
        KeyCode::Right => Some(Key::Right),
        KeyCode::Enter => Some(Key::Enter),
        KeyCode::Esc => Some(Key::Escape),
        KeyCode::Backspace => Some(Key::Backspace),
        KeyCode::PageUp => Some(Key::PageUp),
        KeyCode::PageDown => Some(Key::PageDown),
        KeyCode::Char(' ') => Some(Key::Toggle),
        KeyCode::Char('c') | KeyCode::Char('C') if control => Some(Key::Quit),
        KeyCode::Char('n') | KeyCode::Char('N') if control => Some(Key::Down),
        KeyCode::Char('p') | KeyCode::Char('P') if control => Some(Key::Up),
        KeyCode::Char('q') | KeyCode::Char('Q') => Some(Key::Quit),
        KeyCode::Char('j') | KeyCode::Char('J') => Some(Key::Down),
        KeyCode::Char('k') | KeyCode::Char('K') => Some(Key::Up),
        KeyCode::Char(character) => Some(Key::Char(character)),
        _ => None,
    }
}

fn read_event() -> io::Result<KeyEvent> {
    loop {
        if let Event::Key(event) = event::read()? {
            if event.kind != KeyEventKind::Release {
                return Ok(event);
            }
        }
    }
}

pub(crate) fn read_key() -> io::Result<Key> {
    loop {
        if let Some(key) = decode_key(read_event()?) {
            return Ok(key);
        }
    }
}

/// Keeps `cursor` inside a window of `rows` rows starting at `offset`.
pub(crate) fn scroll(cursor: usize, offset: usize, rows: usize) -> usize {
    if cursor < offset {
        cursor
    } else if cursor >= offset + rows {
        cursor + 1 - rows
    } else {
        offset
    }
}

// MARK: - Single choice

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub title: String,
    pub detail: String,
}

/// Lists with more rows than this filter as you type instead of using
/// letters as keys.
const FILTER_FROM: usize = 16;

/// Rows of a single-choice list that match `query`, by title or detail.
fn matching(items: &[MenuItem], query: &str) -> Vec<usize> {
    let needle = query.to_lowercase();
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| {
            needle.is_empty()
                || item.title.to_lowercase().contains(&needle)
                || item.detail.to_lowercase().contains(&needle)
        })
        .map(|(index, _)| index)
        .collect()
}

/// One choice from a list, drawn in place: arrows or j/k move, a digit picks,
/// Enter picks, Esc or q leaves. Long lists filter as you type.
pub fn choose(title: &str, subtitle: &str, items: &[MenuItem]) -> io::Result<Option<usize>> {
    Ok(match pick(title, subtitle, items, None, 0)? {
        Picked::Item(index) => Some(index),
        Picked::Cycle(_) | Picked::Cancel => None,
    })
}

/// What a cycling menu ended with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Picked {
    Item(usize),
    /// Shift+Tab, with the item the cursor was on.
    Cycle(usize),
    Cancel,
}

/// A menu with a mode line under it, the way Claude Code shows its mode:
/// Shift+Tab hands back [`Picked::Cycle`] so the caller can switch the mode
/// and show the menu again, starting at `start`.
pub fn choose_cycling(title: &str, subtitle: &str, items: &[MenuItem], mode: &str, start: usize) -> io::Result<Picked> {
    pick(title, subtitle, items, Some(mode), start)
}

fn pick(title: &str, subtitle: &str, items: &[MenuItem], mode: Option<&str>, start: usize) -> io::Result<Picked> {
    if items.is_empty() {
        return Ok(Picked::Cancel);
    }
    let filtering = items.len() >= FILTER_FROM;
    let mut live = Live::enter()?;
    let mut query = String::new();
    let mut cursor = start.min(items.len() - 1);
    let mut offset = 0usize;

    loop {
        let shown = matching(items, &query);
        cursor = cursor.min(shown.len().saturating_sub(1));
        let overhead = 5 + usize::from(!subtitle.is_empty()) + if filtering { 2 } else { 0 } + usize::from(mode.is_some());
        let rows = height().saturating_sub(overhead + 1).clamp(1, 14);
        offset = scroll(cursor, offset, rows).min(shown.len().saturating_sub(rows.min(shown.len())));
        live.draw(&menu_frame(title, subtitle, items, &shown, cursor, offset, rows, filtering.then_some(query.as_str()), mode))?;
        let event = read_event()?;
        if event.code == KeyCode::BackTab && mode.is_some() {
            live.leave();
            return Ok(Picked::Cycle(shown.get(cursor).copied().unwrap_or(0)));
        }
        let control = event.modifiers.contains(KeyModifiers::CONTROL);
        if filtering {
            match event.code {
                KeyCode::Char('c') if control => return Ok(Picked::Cancel),
                KeyCode::Char(character) if !control => {
                    query.push(character);
                    cursor = 0;
                    offset = 0;
                    continue;
                }
                KeyCode::Backspace => {
                    query.pop();
                    cursor = 0;
                    offset = 0;
                    continue;
                }
                KeyCode::Esc if !query.is_empty() => {
                    query.clear();
                    continue;
                }
                _ => {}
            }
        }
        match decode_key(event) {
            Some(Key::Up) if !shown.is_empty() => cursor = if cursor == 0 { shown.len() - 1 } else { cursor - 1 },
            Some(Key::Down) if !shown.is_empty() => cursor = (cursor + 1) % shown.len(),
            Some(Key::PageUp) => cursor = cursor.saturating_sub(rows),
            Some(Key::PageDown) => cursor = (cursor + rows).min(shown.len().saturating_sub(1)),
            Some(Key::Enter) if !shown.is_empty() => {
                live.leave();
                return Ok(Picked::Item(shown[cursor]));
            }
            Some(Key::Escape) | Some(Key::Quit) => {
                live.leave();
                return Ok(Picked::Cancel);
            }
            Some(Key::Char(character)) if !filtering => {
                if let Some(digit) = character.to_digit(10) {
                    let index = digit as usize;
                    if index >= 1 && index <= items.len() {
                        live.leave();
                        return Ok(Picked::Item(index - 1));
                    }
                }
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn menu_frame(
    title: &str,
    subtitle: &str,
    items: &[MenuItem],
    shown: &[usize],
    cursor: usize,
    offset: usize,
    rows: usize,
    query: Option<&str>,
    mode: Option<&str>,
) -> Vec<String> {
    let total = width();
    let mut body = vec![tone(Tone::Bold, title)];
    if !subtitle.is_empty() {
        body.push(tone(Tone::Dim, subtitle));
    }
    body.push(String::new());
    if let Some(query) = query {
        let field = if query.is_empty() {
            tone(Tone::Dim, "type to filter")
        } else {
            query.to_string()
        };
        body.push(format!("{} {}{}", tone(Tone::Accent, "⌕"), field, tone(Tone::Dim, "▏")));
        body.push(String::new());
    }
    let number_width = items.len().to_string().len();
    let title_width = items
        .iter()
        .map(|item| visible_width(&item.title))
        .max()
        .unwrap_or(0)
        .clamp(12, 28);
    if shown.is_empty() {
        body.push(tone(Tone::Dim, "  No matches"));
    }
    for (position, &index) in shown.iter().enumerate().skip(offset).take(rows) {
        let item = &items[index];
        let active = position == cursor;
        // Only 1-9 can be typed to jump, so only those carry a number.
        let number = if index < 9 {
            format!("{:>width$}.", index + 1, width = number_width)
        } else {
            " ".repeat(number_width + 1)
        };
        let name = pad(&item.title, title_width);
        let line = if active {
            format!(
                "{} {} {}  {}",
                tone(Tone::Accent, "❯"),
                tone(Tone::Accent, &number),
                tone(Tone::AccentBold, &name),
                tone(Tone::Dim, &item.detail)
            )
        } else {
            format!("  {} {}  {}", tone(Tone::Dim, &number), name, tone(Tone::Dim, &item.detail))
        };
        body.push(line);
    }
    let mut frame = panel(&body, total, Tone::Dim);
    let more = shown.len().saturating_sub(offset + rows);
    let mut footer = if query.is_some() {
        keys(&[("↑↓", "move"), ("enter", "select"), ("esc", "clear or leave")])
    } else {
        keys(&[("↑↓", "move"), ("1-9", "jump"), ("enter", "select"), ("esc", "leave")])
    };
    if more > 0 {
        footer.push_str(&format!(" · ↓ {} more", more));
    }
    frame.extend(hints(&footer));
    if let Some(mode) = mode {
        frame.push(format!("  {} {}", mode, tone(Tone::Dim, "(shift+tab to switch)")));
    }
    frame
}

// MARK: - Many choices

#[derive(Clone, Debug)]
pub struct Choice {
    pub path: String,
    pub bytes: i64,
    pub preselected: bool,
    /// What the item is: the rule, the folder kind, why it needs a look.
    pub detail: String,
    /// Rows with the same group sit under one heading (a project, a tool).
    pub group: Option<String>,
}

/// What is on screen in a selection list: a group heading or an item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Heading(usize),
    Item(usize),
}

/// The display rows for `items`: a heading wherever the group changes.
fn rows_for(items: &[Choice]) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut last: Option<&str> = None;
    for (index, item) in items.iter().enumerate() {
        if let Some(group) = item.group.as_deref() {
            if last != Some(group) {
                rows.push(Row::Heading(index));
                last = Some(group);
            }
        }
        rows.push(Row::Item(index));
    }
    rows
}

/// Indices of the items in the same group as `index`.
fn group_members(items: &[Choice], index: usize) -> Vec<usize> {
    match items[index].group.as_deref() {
        None => vec![index],
        Some(group) => items
            .iter()
            .enumerate()
            .filter(|(_, item)| item.group.as_deref() == Some(group))
            .map(|(position, _)| position)
            .collect(),
    }
}

/// A multi-select list drawn in place: space toggles, `a` all, `i` invert,
/// `g` the whole group, Enter confirms, Esc or q cancels. Items that are not
/// preselected keep their detail in the warning tone, so a hand-picked risky
/// item still reads as one.
pub fn choose_many(
    title: &str,
    subtitle: &str,
    items: &[Choice],
) -> io::Result<Option<Vec<usize>>> {
    if items.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let mut live = Live::enter()?;
    let mut selected: Vec<bool> = items.iter().map(|item| item.preselected).collect();
    let display = rows_for(items);
    let mut cursor = 0usize;
    let mut offset = 0usize;

    loop {
        let subtitle_rows = if subtitle.is_empty() { 0 } else { wrap(subtitle, width().saturating_sub(4)).len() };
        // One more row for a key footer that wraps on a narrow window.
        let overhead = 8 + subtitle_rows;
        let rows = height().saturating_sub(overhead + 1).clamp(1, 30);
        let at = display
            .iter()
            .position(|row| *row == Row::Item(cursor))
            .unwrap_or(0);
        // Keep the heading of the cursor's group in view when there is room.
        let wanted = if at > 0 && matches!(display[at - 1], Row::Heading(_)) { at - 1 } else { at };
        offset = if wanted < offset { wanted } else { scroll(at, offset, rows) };
        live.draw(&choices_frame(title, subtitle, items, &selected, &display, cursor, offset, rows))?;

        match read_key() {
            Ok(Key::Up) => cursor = if cursor == 0 { items.len() - 1 } else { cursor - 1 },
            Ok(Key::Down) => cursor = (cursor + 1) % items.len(),
            Ok(Key::PageUp) => cursor = cursor.saturating_sub(rows),
            Ok(Key::PageDown) => cursor = (cursor + rows).min(items.len() - 1),
            Ok(Key::Toggle) => selected[cursor] = !selected[cursor],
            Ok(Key::Enter) => {
                live.leave();
                let picked: Vec<usize> = selected
                    .iter()
                    .enumerate()
                    .filter(|(_, chosen)| **chosen)
                    .map(|(index, _)| index)
                    .collect();
                return Ok(Some(picked));
            }
            Ok(Key::Escape) | Ok(Key::Quit) => {
                live.leave();
                return Ok(None);
            }
            Ok(Key::Char(character)) => match character.to_ascii_lowercase() {
                'a' => {
                    let all = selected.iter().all(|value| *value);
                    selected.iter_mut().for_each(|value| *value = !all);
                }
                'i' => selected.iter_mut().for_each(|value| *value = !*value),
                'g' | 'x' => {
                    let members = group_members(items, cursor);
                    let all = members.iter().all(|index| selected[*index]);
                    for index in members {
                        selected[index] = !all;
                    }
                }
                'r' => {
                    for (index, item) in items.iter().enumerate() {
                        selected[index] = item.preselected;
                    }
                }
                _ => {}
            },
            Ok(_) => {}
            Err(error) => {
                live.leave();
                return Err(error);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn choices_frame(
    title: &str,
    subtitle: &str,
    items: &[Choice],
    selected: &[bool],
    display: &[Row],
    cursor: usize,
    offset: usize,
    rows: usize,
) -> Vec<String> {
    let total = width();
    let inner = total.saturating_sub(4);
    let chosen: i64 = items
        .iter()
        .zip(selected)
        .filter(|(_, on)| **on)
        .map(|(item, _)| item.bytes.max(0))
        .sum();
    let count = selected.iter().filter(|value| **value).count();
    let grouped = items.iter().any(|item| item.group.is_some());

    let mut body = vec![tone(Tone::Bold, title)];
    for line in wrap(subtitle, inner) {
        body.push(tone(Tone::Dim, &line));
    }
    // Rows without a size (settings, not files) say only how many are on.
    let sized = items.iter().any(|item| item.bytes >= 0);
    if sized {
        body.push(format!(
            "{} {}",
            tone(Tone::AccentBold, &human_bytes(chosen)),
            tone(Tone::Dim, &format!("selected · {} of {}", count, amount(items.len(), "item")))
        ));
    } else {
        body.push(tone(Tone::Dim, &format!("{} of {} selected", count, items.len())));
    }
    body.push(String::new());

    let path_width = inner.saturating_sub(if grouped { 20 } else { 18 }).max(16);
    for row in display.iter().skip(offset).take(rows) {
        match *row {
            Row::Heading(first) => {
                let group = items[first].group.clone().unwrap_or_default();
                let members = group_members(items, first);
                let bytes: i64 = members.iter().map(|index| items[*index].bytes.max(0)).sum();
                let picked = members.iter().filter(|index| selected[**index]).count();
                body.push(format!(
                    "{} {}  {}",
                    tone(Tone::Accent, "▾"),
                    tone(Tone::Bold, &group),
                    tone(Tone::Dim, &if sized { format!("{} · {}/{} selected", human_bytes(bytes), picked, members.len()) } else { format!("{}/{} selected", picked, members.len()) })
                ));
            }
            Row::Item(index) => {
                let item = &items[index];
                let active = index == cursor;
                let mark = if selected[index] { tone(Tone::Success, "[✔]") } else { tone(Tone::Dim, "[ ]") };
                let indent = if grouped { "  " } else { "" };
                let size = if item.bytes < 0 { String::new() } else { format!("{:>9}", human_bytes(item.bytes)) };
                let path = truncate_middle(&item.path, path_width);
                let note = if item.detail.is_empty() {
                    String::new()
                } else if item.preselected || item.bytes < 0 {
                    format!("  {}", tone(Tone::Dim, &item.detail))
                } else {
                    format!("  {}", tone(Tone::Warning, &item.detail))
                };
                let pointer = if active { tone(Tone::Accent, "❯") } else { " ".to_string() };
                let path = if active { tone(Tone::AccentBold, &path) } else { path };
                body.push(format!("{}{} {} {}  {}{}", indent, pointer, mark, tone(Tone::Dim, &size), path, note));
            }
        }
    }
    let mut frame = panel(&body, total, Tone::Dim);
    let mut pairs = vec![("↑↓", "move"), ("space", "select"), ("a", "all"), ("i", "invert")];
    if grouped {
        pairs.push(("g", "group"));
    }
    pairs.push(("r", "reset"));
    pairs.push(("enter", "continue"));
    pairs.push(("esc", "cancel"));
    let mut footer = keys(&pairs);
    let below = display.len().saturating_sub(offset + rows);
    if below > 0 {
        footer.push_str(&format!(" · ↓ {} more", below));
    }
    frame.extend(hints(&footer));
    frame
}

// MARK: - Confirmation

/// A confirmation that never defaults to yes: the cursor starts on "No",
/// `y` answers yes at once, `n`, Esc and q answer no.
/// Asks `title` (the question) with `lines` of detail. `answers` names what
/// each choice does, such as ("Yes, delete permanently", "No, keep them");
/// No is the default.
pub fn confirm(title: &str, lines: &[String], answers: (&str, &str)) -> io::Result<bool> {
    let mut live = Live::enter()?;
    let mut yes = false;
    let answer = loop {
        live.draw(&confirm_frame(title, lines, answers, yes))?;
        match read_key() {
            Ok(Key::Up) | Ok(Key::Down) | Ok(Key::Left) | Ok(Key::Right) | Ok(Key::Toggle) => yes = !yes,
            Ok(Key::Enter) => break yes,
            Ok(Key::Char('y')) | Ok(Key::Char('Y')) | Ok(Key::Char('1')) => break true,
            Ok(Key::Char('n')) | Ok(Key::Char('N')) | Ok(Key::Char('2')) => break false,
            Ok(Key::Escape) | Ok(Key::Quit) => break false,
            Ok(_) => {}
            Err(error) => {
                live.leave();
                return Err(error);
            }
        }
    };
    live.leave();
    if !answer {
        say(Tone::Dim, "Cancelled", &["Nothing was changed.".to_string()]);
    }
    Ok(answer)
}

fn confirm_frame(title: &str, lines: &[String], answers: (&str, &str), yes: bool) -> Vec<String> {
    let mut body = vec![tone(Tone::AccentBold, title), String::new()];
    // Title, two blanks, two answers, two borders and the keys take eight
    // rows; the details get what is left of the window.
    let room = height().saturating_sub(9).max(1);
    let shown = if lines.len() > room { room.saturating_sub(1).max(1) } else { lines.len() };
    for line in lines.iter().take(shown) {
        body.push(format!("  {}", line));
    }
    if shown < lines.len() {
        body.push(format!("  {}", tone(Tone::Dim, &format!("… {} more lines", lines.len() - shown))));
    }
    // With no details, one blank line separates the title and the answers.
    if !lines.is_empty() {
        body.push(String::new());
    }
    let option = |active: bool, number: &str, label: &str| {
        if active {
            format!("{} {} {}", tone(Tone::Accent, "❯"), tone(Tone::Accent, number), tone(Tone::AccentBold, label))
        } else {
            format!("  {} {}", tone(Tone::Dim, number), label)
        }
    };
    body.push(option(yes, "1.", answers.0));
    body.push(option(!yes, "2.", answers.1));
    let mut frame = panel(&body, width(), Tone::Accent);
    frame.extend(hints(&keys(&[("y", "yes"), ("n", "no"), ("↑↓", "move"), ("enter", "choose"), ("esc", "cancel")])));
    frame
}

// MARK: - Spinner

/// A spinner for slow work, on stderr: `✻ Scanning for junk… (4s · ctrl+c to
/// cancel)`. Dropping it erases the line, so an early return or an error
/// never leaves the terminal altered.
pub struct Spinner {
    stop: Arc<AtomicBool>,
    text: Arc<Mutex<String>>,
    started: Instant,
    handle: Option<std::thread::JoinHandle<()>>,
}

/// True while a spinner owns the line and has hidden the cursor, so the
/// Ctrl+C handler knows to put the cursor back.
static SPINNING: AtomicBool = AtomicBool::new(false);

/// The terminal settings from before a spinner turned echo off.
static SAVED_TERMIOS: Mutex<Option<libc::termios>> = Mutex::new(None);

/// Keys typed while a spinner runs would be echoed into its line and push it
/// up out of reach of the redraw, so echo is off until it stops. The keys
/// stay queued for whatever reads next.
fn hold_echo() {
    unsafe {
        let mut settings: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(libc::STDIN_FILENO, &mut settings) != 0 {
            return;
        }
        if let Ok(mut saved) = SAVED_TERMIOS.lock() {
            if saved.is_none() {
                *saved = Some(settings);
            }
        }
        settings.c_lflag &= !libc::ECHO;
        libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &settings);
    }
}

fn release_echo() {
    if let Ok(mut saved) = SAVED_TERMIOS.lock() {
        if let Some(settings) = saved.take() {
            unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &settings) };
        }
    }
}

extern "C" fn interrupted(signal: libc::c_int) {
    // During a removal the first signal asks for a stop after the item in
    // hand, so what was removed is still logged; a second one exits at once.
    if maclean_core::interrupt::removing() && !maclean_core::interrupt::request_stop() {
        let note: &[u8] = if unsafe { libc::isatty(libc::STDERR_FILENO) } == 1 {
            b"\r\x1b[2K  Stopping after the current item\xe2\x80\xa6\n"
        } else {
            b"Stopping after the current item\n"
        };
        unsafe { libc::write(libc::STDERR_FILENO, note.as_ptr() as *const libc::c_void, note.len()) };
        return;
    }
    if SPINNING.load(Ordering::Relaxed) {
        let restore = b"\r\x1b[2K\x1b[?25h";
        unsafe {
            libc::write(libc::STDERR_FILENO, restore.as_ptr() as *const libc::c_void, restore.len());
        }
        // try_lock: never block inside a signal handler.
        if let Ok(saved) = SAVED_TERMIOS.try_lock() {
            if let Some(settings) = saved.as_ref() {
                unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, settings) };
            }
        }
    }
    unsafe { libc::_exit(128 + signal) };
}

/// Restores the cursor if Ctrl+C lands while a spinner runs, and turns
/// Ctrl+C or a termination signal during a removal into a clean stop.
/// Raw-mode pickers read Ctrl+C as a key, so only the spinner needs this.
pub fn install_interrupt_handler() {
    unsafe {
        libc::signal(libc::SIGINT, interrupted as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGTERM, interrupted as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
}

const SPINNER_FRAMES: [&str; 10] = ["·", "✢", "✳", "✶", "✻", "✽", "✻", "✶", "✳", "✢"];

impl Spinner {
    pub fn start(label: &str) -> Spinner {
        let stop = Arc::new(AtomicBool::new(false));
        let text = Arc::new(Mutex::new(label.to_string()));
        let started = Instant::now();
        let enabled = io::stderr().is_terminal() && stdout_is_tty();
        if !enabled {
            eprintln!("{}", label);
            return Spinner { stop, text, started, handle: None };
        }
        if stdin_is_tty() {
            hold_echo();
        }
        let flag = Arc::clone(&stop);
        let shared = Arc::clone(&text);
        let colour = color_enabled();
        let handle = std::thread::spawn(move || {
            let mut index = 0usize;
            let mut stderr = io::stderr();
            SPINNING.store(true, Ordering::Relaxed);
            let _ = write!(stderr, "\u{1b}[?25l");
            while !flag.load(Ordering::Relaxed) {
                let label = shared.lock().map(|label| label.clone()).unwrap_or_default();
                let seconds = started.elapsed().as_secs();
                let tail = if seconds >= 1 {
                    format!(" ({}s · ctrl+c to cancel)", seconds)
                } else {
                    " (ctrl+c to cancel)".to_string()
                };
                let line = format!(
                    "{} {}{}",
                    paint(colour, Tone::Accent, SPINNER_FRAMES[index % SPINNER_FRAMES.len()]),
                    paint(colour, Tone::Accent, &label),
                    paint(colour, Tone::Dim, &tail)
                );
                let limit = terminal::size().map(|(columns, _)| columns as usize).unwrap_or(80).saturating_sub(1);
                let _ = write!(stderr, "\r\u{1b}[2K{}", clip(&line, limit));
                let _ = stderr.flush();
                index += 1;
                // Sleep in short steps so stopping never waits a full frame.
                for _ in 0..6 {
                    if flag.load(Ordering::Relaxed) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            let _ = write!(stderr, "\r\u{1b}[2K\u{1b}[?25h");
            let _ = stderr.flush();
            SPINNING.store(false, Ordering::Relaxed);
        });
        Spinner { stop, text, started, handle: Some(handle) }
    }

    /// Changes what the spinner says, from the next frame on.
    pub fn set_label(&self, label: &str) {
        if let Ok(mut text) = self.text.lock() {
            *text = label.to_string();
        }
    }

    /// Seconds since the spinner started, for the result line.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
            release_echo();
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.finish();
    }
}

/// `1.2s`, `14s`, `2m 05s`.
pub fn elapsed(duration: Duration) -> String {
    let seconds = duration.as_secs_f64();
    if seconds < 10.0 {
        format!("{:.1}s", seconds)
    } else if seconds < 60.0 {
        format!("{}s", seconds as u64)
    } else {
        format!("{}m {:02}s", seconds as u64 / 60, seconds as u64 % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_bytes_matches_the_cli_format() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(999), "999 B");
        assert_eq!(human_bytes(1_000), "1 KB");
        assert_eq!(human_bytes(1_500), "2 KB");
        assert_eq!(human_bytes(2_000_000), "2 MB");
        assert_eq!(human_bytes(1_500_000_000), "1.5 GB");
    }

    #[test]
    fn colour_can_be_disabled_per_call() {
        assert_eq!(paint(false, Tone::Dim, "ok"), "ok");
        assert!(paint(true, Tone::Dim, "ok").contains("\u{1b}[2m"));
        assert!(paint(true, Tone::Accent, "ok").starts_with("\u{1b}[38;"));
    }

    #[test]
    fn decodes_menu_keys() {
        let key = |code| KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        };
        assert_eq!(decode_key(key(KeyCode::Up)), Some(Key::Up));
        assert_eq!(decode_key(key(KeyCode::Char('j'))), Some(Key::Down));
        assert_eq!(decode_key(key(KeyCode::Char('k'))), Some(Key::Up));
        assert_eq!(decode_key(key(KeyCode::Enter)), Some(Key::Enter));
        assert_eq!(decode_key(key(KeyCode::Char(' '))), Some(Key::Toggle));
        assert_eq!(decode_key(key(KeyCode::Char('q'))), Some(Key::Quit));
        assert_eq!(decode_key(key(KeyCode::Backspace)), Some(Key::Backspace));
    }

    #[test]
    fn release_events_are_ignored() {
        let event = KeyEvent {
            code: KeyCode::Enter,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Release,
            state: crossterm::event::KeyEventState::NONE,
        };
        assert_eq!(decode_key(event), None);
    }

    #[test]
    fn truncates_long_paths_in_the_middle() {
        assert_eq!(truncate_middle("/short", 20), "/short");
        let long = "/Users/me/Library/Application Support/Some/Very/Deep/Path/Here";
        let short = truncate_middle(long, 20);
        assert_eq!(short.chars().count(), 20);
        assert!(short.contains('…'));
        assert!(short.starts_with("/Users"));
        assert!(short.ends_with("Path/Here"));
    }

    #[test]
    fn widths_ignore_colour_and_clipping_keeps_it_closed() {
        let styled = paint(true, Tone::Accent, "hello world");
        assert_eq!(visible_width(&styled), 11);
        let clipped = clip(&styled, 6);
        assert_eq!(visible_width(&clipped), 6);
        assert!(clipped.ends_with("…\u{1b}[0m"));
        assert_eq!(visible_width(&pad("ab", 5)), 5);
        assert_eq!(clip("plain", 10), "plain");
    }

    #[test]
    fn counts_read_as_words() {
        assert_eq!(amount(1, "item"), "1 item");
        assert_eq!(amount(0, "file"), "0 files");
        assert_eq!(amount(3, "project"), "3 projects");
    }

    #[test]
    fn text_wraps_between_words() {
        let lines = wrap("Folders in use, recently active or not ignored by Git are not selected for you.", 30);
        assert!(lines.iter().all(|line| visible_width(line) <= 30), "{:?}", lines);
        assert_eq!(lines.join(" "), "Folders in use, recently active or not ignored by Git are not selected for you.");
        assert!(wrap("", 30).is_empty());
    }

    /// The question is the title; the answers say what they do.
    #[test]
    fn confirmations_ask_once_and_name_the_action() {
        let frame = confirm_frame("Delete node_modules?", &["1 item · 3 MB.".to_string()], ("Yes, delete permanently", "No, keep it"), false).join("\n");
        assert!(!frame.contains("proceed"), "{}", frame);
        assert!(frame.contains("Yes, delete permanently") && frame.contains("No, keep it"), "{}", frame);
    }

    #[test]
    fn bars_fill_in_eighths() {
        let strip = |text: String| text.chars().filter(|c| "█▏▎▍▌▋▊▉·".contains(*c)).collect::<String>();
        assert_eq!(strip(bar(1.0, 4, Tone::Accent)), "████");
        assert_eq!(strip(bar(0.0, 4, Tone::Accent)), "····");
        assert_eq!(strip(bar(0.5, 4, Tone::Accent)), "██··");
        assert_eq!(strip(bar(0.5625, 4, Tone::Accent)), "██▎·");
        assert_eq!(strip(bar(f64::NAN, 3, Tone::Accent)), "···");
        assert_eq!(strip(bar(7.0, 3, Tone::Accent)), "███");
    }

    #[test]
    fn wide_characters_take_two_columns() {
        assert_eq!(visible_width("微信"), 4);
        assert_eq!(visible_width("Cafe\u{301}"), 4);
        let clipped = clip("微信微信微信", 5);
        assert!(visible_width(&clipped) <= 5, "{clipped}");
        let short = truncate_middle("/Apps/微信微信微信微信微信.app", 12);
        assert!(visible_width(&short) <= 12, "{short}");
        assert_eq!(visible_width(&pad("微信", 6)), 6);
    }

    #[test]
    fn panels_are_rounded_and_even() {
        let lines = panel(&["one".to_string(), "a much longer line than fits".to_string()], 20, Tone::Dim);
        assert_eq!(lines.len(), 4);
        assert!(lines[0].contains('╭') && lines[3].contains('╯'));
        let widths: Vec<usize> = lines.iter().map(|line| visible_width(line)).collect();
        assert!(widths.iter().all(|width| *width == widths[0]), "{:?}", widths);
    }

    #[test]
    fn result_detail_hangs_under_the_first_line() {
        let lines = detail(&["first".to_string(), "second".to_string()]);
        assert!(lines[0].contains('⎿') && lines[0].ends_with("first"));
        assert!(lines[1].starts_with("     ") && !lines[1].contains('⎿'));
        assert!(bullet(Tone::Success, "Done").contains('⏺'));
    }

    #[test]
    fn groups_get_one_heading_each() {
        let choice = |group: Option<&str>| Choice {
            path: "/p".into(),
            bytes: 1,
            preselected: true,
            detail: String::new(),
            group: group.map(str::to_string),
        };
        let items = vec![choice(Some("a")), choice(Some("a")), choice(Some("b"))];
        assert_eq!(rows_for(&items), vec![Row::Heading(0), Row::Item(0), Row::Item(1), Row::Heading(2), Row::Item(2)]);
        assert_eq!(group_members(&items, 1), vec![0, 1]);
        let flat = vec![choice(None), choice(None)];
        assert_eq!(rows_for(&flat), vec![Row::Item(0), Row::Item(1)]);
    }

    #[test]
    fn filtering_matches_title_or_detail() {
        let items = vec![
            MenuItem { title: "Xcode".into(), detail: "com.apple.dt.Xcode".into() },
            MenuItem { title: "Slack".into(), detail: "com.tinyspeck".into() },
        ];
        assert_eq!(matching(&items, ""), vec![0, 1]);
        assert_eq!(matching(&items, "sla"), vec![1]);
        assert_eq!(matching(&items, "apple"), vec![0]);
        assert!(matching(&items, "zzz").is_empty());
    }

    #[test]
    fn scrolling_keeps_the_cursor_in_view() {
        assert_eq!(scroll(0, 0, 5), 0);
        assert_eq!(scroll(7, 0, 5), 3);
        assert_eq!(scroll(2, 3, 5), 2);
    }

    #[test]
    fn elapsed_reads_naturally() {
        assert_eq!(elapsed(Duration::from_millis(1200)), "1.2s");
        assert_eq!(elapsed(Duration::from_secs(14)), "14s");
        assert_eq!(elapsed(Duration::from_secs(125)), "2m 05s");
    }
}
