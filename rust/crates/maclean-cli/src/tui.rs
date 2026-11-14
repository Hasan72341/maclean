//! Interactive terminal UI: the menu shown when the binary runs with no
//! arguments on a terminal, arrow-key selection lists, spinners and summaries.
//!
//! Nothing here performs a removal itself. Every action hands back a command
//! name that the caller runs through the normal flag path, so interactive
//! flows obey the same dry-run and confirmation rules as the flags.

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor};
use crossterm::terminal::{
    self, disable_raw_mode, enable_raw_mode, Clear, ClearType, EnterAlternateScreen,
    LeaveAlternateScreen,
};
use std::io::{self, IsTerminal, Write};
use std::time::Duration;

pub fn stdin_is_tty() -> bool {
    io::stdin().is_terminal()
}

pub fn stdout_is_tty() -> bool {
    io::stdout().is_terminal()
}

/// Colour is off for pipes and for `NO_COLOR`, and whenever `TERM` is `dumb`.
pub fn color_enabled() -> bool {
    if std::env::var_os("NO_COLOR").is_some() {
        return false;
    }
    if std::env::var("TERM").map(|term| term == "dumb").unwrap_or(false) {
        return false;
    }
    if std::env::var("CLICOLOR").map(|value| value == "0").unwrap_or(false) {
        return false;
    }
    stdout_is_tty()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Dim,
}

/// Applies a colour only when colour is enabled, so piped output stays plain.
pub fn paint(enabled: bool, tone: Tone, text: &str) -> String {
    if !enabled {
        return text.to_string();
    }
    let code = match tone {
        Tone::Dim => "2",
    };
    format!("\u{1b}[{}m{}\u{1b}[0m", code, text)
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

/// Restores the terminal even when a draw or a read fails or the user
/// interrupts: raw mode off, main screen back, cursor visible.
struct Terminal {
    active: bool,
}

impl Terminal {
    fn enter() -> io::Result<Terminal> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, Hide)?;
        Ok(Terminal { active: true })
    }

    fn leave(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        let mut stdout = io::stdout();
        let _ = execute!(stdout, Show, LeaveAlternateScreen, ResetColor);
        let _ = disable_raw_mode();
    }
}

impl Drop for Terminal {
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
        KeyCode::Char(' ') => Some(Key::Toggle),
        KeyCode::Char('c') | KeyCode::Char('C') if control => Some(Key::Quit),
        KeyCode::Char('q') | KeyCode::Char('Q') => Some(Key::Quit),
        KeyCode::Char('j') | KeyCode::Char('J') => Some(Key::Down),
        KeyCode::Char('k') | KeyCode::Char('K') => Some(Key::Up),
        KeyCode::Char(character) => Some(Key::Char(character)),
        _ => None,
    }
}

fn read_key() -> io::Result<Key> {
    loop {
        if let Event::Key(event) = event::read()? {
            if let Some(key) = decode_key(event) {
                return Ok(key);
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub title: String,
    pub detail: String,
}

/// One menu row: arrow keys or j/k move, Enter picks, q quits.
pub fn choose(title: &str, subtitle: &str, items: &[MenuItem]) -> io::Result<Option<usize>> {
    if items.is_empty() {
        return Ok(None);
    }
    let colour = color_enabled();
    let mut terminal = Terminal::enter()?;
    let mut selected = 0usize;
    let mut stdout = io::stdout();

    loop {
        draw_menu(&mut stdout, title, subtitle, items, selected, colour)?;
        match read_key() {
            Ok(Key::Up) => {
                selected = if selected == 0 {
                    items.len() - 1
                } else {
                    selected - 1
                }
            }
            Ok(Key::Down) => {
                selected = if selected + 1 >= items.len() {
                    0
                } else {
                    selected + 1
                }
            }
            Ok(Key::Enter) => {
                terminal.leave();
                return Ok(Some(selected));
            }
            Ok(Key::Escape) | Ok(Key::Quit) => {
                terminal.leave();
                return Ok(None);
            }
            Ok(Key::Char(character)) => {
                if let Some(digit) = character.to_digit(10) {
                    let index = digit as usize;
                    if index >= 1 && index <= items.len() {
                        terminal.leave();
                        return Ok(Some(index - 1));
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                terminal.leave();
                return Err(error);
            }
        }
    }
}

fn draw_menu(
    stdout: &mut io::Stdout,
    title: &str,
    subtitle: &str,
    items: &[MenuItem],
    selected: usize,
    colour: bool,
) -> io::Result<()> {
    execute!(stdout, MoveTo(0, 0), Clear(ClearType::All))?;
    let mut line = 0u16;
    let heading = if subtitle.is_empty() {
        title.to_string()
    } else {
        format!("{}  {}", title, subtitle)
    };
    execute!(stdout, SetAttribute(Attribute::Bold), Print(&heading))?;
    execute!(stdout, SetAttribute(Attribute::Reset), Print("\r\n\r\n"))?;
    line += 2;

    let width = items
        .iter()
        .map(|item| item.title.chars().count())
        .max()
        .unwrap_or(0)
        .max(20);

    for (index, item) in items.iter().enumerate() {
        let active = index == selected;
        execute!(stdout, MoveTo(0, line + index as u16))?;
        let marker = if active { "❯" } else { " " };
        if active {
            if colour {
                execute!(stdout, SetForegroundColor(Color::Cyan))?;
            }
            execute!(stdout, SetAttribute(Attribute::Bold))?;
        }
        let padded = format!("{:<width$}", item.title, width = width);
        execute!(stdout, Print(format!(" {} {}  ", marker, padded)))?;
        execute!(stdout, SetAttribute(Attribute::Reset))?;
        if colour {
            execute!(stdout, SetForegroundColor(Color::DarkGrey))?;
        }
        execute!(stdout, Print(&item.detail))?;
        if colour {
            execute!(stdout, ResetColor)?;
        }
        execute!(stdout, Print("\r\n"))?;
    }

    execute!(
        stdout,
        MoveTo(0, line + items.len() as u16 + 1),
        SetForegroundColor(if colour {
            Color::DarkGrey
        } else {
            Color::Reset
        })
    )?;
    execute!(stdout, Print("↑↓ / j k  move    Enter  select    q  quit"))?;
    execute!(stdout, ResetColor)?;
    stdout.flush()
}

#[derive(Clone, Debug)]
pub struct Choice {
    pub path: String,
    pub bytes: i64,
    pub preselected: bool,
}

/// A multi-select list: space toggles, Enter confirms, q cancels.
pub fn choose_many(
    title: &str,
    subtitle: &str,
    items: &[Choice],
) -> io::Result<Option<Vec<usize>>> {
    if items.is_empty() {
        return Ok(Some(Vec::new()));
    }
    let colour = color_enabled();
    let mut terminal = Terminal::enter()?;
    let mut selected: Vec<bool> = items.iter().map(|item| item.preselected).collect();
    let mut cursor = 0usize;
    let mut offset = 0usize;
    let mut stdout = io::stdout();

    loop {
        let rows = terminal::size()
            .map(|(_, height)| height.saturating_sub(6) as usize)
            .unwrap_or(15)
            .max(3);
        if cursor < offset {
            offset = cursor;
        }
        if cursor >= offset + rows {
            offset = cursor + 1 - rows;
        }
        draw_choices(&mut stdout, title, subtitle, items, &selected, cursor, offset, rows, colour)?;
        match read_key() {
            Ok(Key::Up) => cursor = if cursor == 0 { items.len() - 1 } else { cursor - 1 },
            Ok(Key::Down) => cursor = (cursor + 1) % items.len(),
            Ok(Key::Toggle) => selected[cursor] = !selected[cursor],
            Ok(Key::Enter) => {
                terminal.leave();
                let picked: Vec<usize> = selected
                    .iter()
                    .enumerate()
                    .filter(|(_, chosen)| **chosen)
                    .map(|(index, _)| index)
                    .collect();
                return Ok(Some(picked));
            }
            Ok(Key::Escape) | Ok(Key::Quit) => {
                terminal.leave();
                return Ok(None);
            }
            Ok(Key::Char(character)) => {
                if let Some(digit) = character.to_digit(10) {
                    if let Some(index) = resolve_digit(digit, cursor, offset, items.len()) {
                        selected[index] = !selected[index];
                    }
                } else if character == 'a' || character == 'A' {
                    let all = selected.iter().all(|value| *value);
                    for value in selected.iter_mut() {
                        *value = !all;
                    }
                }
            }
            Ok(_) => {}
            Err(error) => {
                terminal.leave();
                return Err(error);
            }
        }
    }
}

fn resolve_digit(digit: u32, cursor: usize, offset: usize, len: usize) -> Option<usize> {
    let index = digit as usize;
    if (1..=9).contains(&index) {
        let target = offset + index - 1;
        if target < len && target != cursor {
            return Some(target);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn draw_choices(
    stdout: &mut io::Stdout,
    title: &str,
    subtitle: &str,
    items: &[Choice],
    selected: &[bool],
    cursor: usize,
    offset: usize,
    rows: usize,
    colour: bool,
) -> io::Result<()> {
    execute!(stdout, MoveTo(0, 0), Clear(ClearType::All))?;
    let heading = if subtitle.is_empty() {
        title.to_string()
    } else {
        format!("{}  {}", title, subtitle)
    };
    execute!(stdout, SetAttribute(Attribute::Bold), Print(heading))?;
    execute!(stdout, SetAttribute(Attribute::Reset), Print("\r\n"))?;

    let chosen: i64 = selected
        .iter()
        .enumerate()
        .filter(|(index, value)| **value && *index < items.len())
        .map(|(index, _)| items[index].bytes.max(0))
        .sum();
    let count = selected.iter().filter(|value| **value).count();
    if colour {
        execute!(stdout, SetForegroundColor(Color::DarkGrey))?;
    }
    execute!(
        stdout,
        Print(format!(
            "{} selected of {} · {}",
            count,
            items.len(),
            human_bytes(chosen)
        )),
        ResetColor,
        Print("\r\n\r\n")
    )?;

    let width = items
        .iter()
        .map(|item| item.path.chars().count())
        .max()
        .unwrap_or(0)
        .min(60);

    for (row, index) in (offset..items.len()).take(rows).enumerate() {
        let item = &items[index];
        let active = index == cursor;
        let box_mark = if selected[index] { "◉" } else { "○" };
        execute!(stdout, MoveTo(0, 4 + row as u16))?;
        if active {
            execute!(stdout, SetAttribute(Attribute::Bold))?;
            if colour {
                execute!(stdout, SetForegroundColor(Color::Cyan))?;
            }
        }
        let displayed = truncate_middle(&item.path, width);
        let marker = if active { "❯" } else { " " };
        execute!(
            stdout,
            Print(format!(
                " {} {} {:>10}  {}\r\n",
                marker,
                box_mark,
                human_bytes(item.bytes),
                displayed
            )),
            SetAttribute(Attribute::Reset)
        )?;
        if colour {
            execute!(stdout, ResetColor)?;
        }
    }

    execute!(
        stdout,
        MoveTo(0, 4 + rows as u16 + 1),
        ResetColor
    )?;
    if colour {
        execute!(stdout, SetForegroundColor(Color::DarkGrey))?;
    }
    let hint = if offset + rows < items.len() {
        "↑↓ / j k  move    space  toggle    a  all    Enter  confirm    q  cancel  (more below)"
    } else {
        "↑↓ / j k  move    space  toggle    a  all    Enter  confirm    q  cancel"
    };
    execute!(stdout, Print(hint), ResetColor)?;
    stdout.flush()
}

fn truncate_middle(path: &str, width: usize) -> String {
    let count = path.chars().count();
    if width == 0 || count <= width {
        return path.to_string();
    }
    if width <= 3 {
        return path.chars().take(width).collect();
    }
    let head = (width - 1) / 2;
    let tail = width - head - 1;
    let start: String = path.chars().take(head).collect();
    let end: String = path.chars().skip(count - tail).collect();
    format!("{}…{}", start, end)
}

/// Confirmation that never defaults to yes.
pub fn confirm(title: &str, lines: &[String]) -> io::Result<bool> {
    let colour = color_enabled();
    let mut terminal = Terminal::enter()?;
    let mut stdout = io::stdout();
    execute!(stdout, MoveTo(0, 0), Clear(ClearType::All))?;
    execute!(stdout, SetAttribute(Attribute::Bold), Print(title))?;
    execute!(stdout, SetAttribute(Attribute::Reset), Print("\r\n\r\n"))?;
    for line in lines {
        execute!(stdout, Print(format!("  {}\r\n", line)))?;
    }
    execute!(stdout, Print("\r\n"))?;
    execute!(stdout, Print("Proceed? [y/N] "))?;
    stdout.flush()?;
    let _ = colour;

    let answer = read_key();
    terminal.leave();
    let confirmed = matches!(answer, Ok(Key::Char('y')) | Ok(Key::Char('Y')));
    if !confirmed {
        println!("Cancelled. Nothing was changed.");
    }
    Ok(confirmed)
}

/// A spinner for a slow scan. Dropping it erases the line and restores the
/// cursor, so an early return or an error never leaves the terminal altered.
pub struct Spinner {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Spinner {
    pub fn start(label: &str) -> Spinner {
        let enabled = stdout_is_tty() && std::env::var_os("NO_COLOR").is_none();
        if !enabled {
            eprintln!("{}", label);
            return Spinner {
                stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                handle: None,
            };
        }
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&stop);
        let text = label.to_string();
        let handle = std::thread::spawn(move || {
            let frames = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
            let mut index = 0usize;
            let mut stderr = io::stderr();
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                let _ = write!(stderr, "\r\u{1b}[2K{} {}", frames[index % frames.len()], text);
                let _ = stderr.flush();
                index += 1;
                std::thread::sleep(Duration::from_millis(90));
            }
            let _ = write!(stderr, "\r\u{1b}[2K");
            let _ = stderr.flush();
        });
        Spinner {
            stop,
            handle: Some(handle),
        }
    }

    pub fn stop(mut self) {
        self.finish();
    }

    fn finish(&mut self) {
        self.stop
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.finish();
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
    }

    #[test]
    fn decodes_menu_keys() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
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
    }

    #[test]
    fn release_events_are_ignored() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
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
    fn digit_resolution_only_reaches_visible_rows() {
        assert_eq!(resolve_digit(1, 3, 0, 10), Some(0));
        assert_eq!(resolve_digit(3, 0, 0, 10), Some(2));
        assert_eq!(resolve_digit(3, 2, 0, 10), None);
        assert_eq!(resolve_digit(9, 0, 0, 3), None);
        assert_eq!(resolve_digit(2, 0, 5, 10), Some(6));
    }
}
