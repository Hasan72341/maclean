//! `maclean swap` — the swap in use, the apps holding memory out of RAM, and
//! quitting them to give it back.
use super::{color, human_memory, print_json, CliError, ParsedArgs};
use crate::tui::{self, Tone};
use maclean_core::swap::{self, QuitOutcome, QuitResult, SwapHolder, SwapUsage};
use std::time::Duration;

const HELP: &str = "\
maclean swap — swap in use, and the apps holding memory out of RAM

USAGE
  maclean swap [--limit <n>] [--json]
  maclean swap --quit <name|pid> [--quit <name|pid>]... [--force] --yes [--json]

  macOS writes memory to swap files in /System/Volumes/VM when RAM runs
  short, and frees the swap once that memory is released. The files belong
  to the system, so MacLean never removes them: it lists the apps whose
  memory is out of RAM (compressed or in swap) and quits the ones you name.
  macOS then frees their swap and deletes swap files it no longer needs.

  --quit asks the app to quit as its Quit menu does, so it can ask to save
  first; --force is Force Quit. Without --yes it only shows what it would
  quit. MacLean, the terminal running it and macOS itself are never quit.";

/// How long a quit app gets to exit before it is reported as still open.
const QUIT_WAIT: Duration = Duration::from_secs(10);

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct SwapReport {
    swap: SwapUsage,
    holders: Vec<SwapHolder>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    quit: Vec<QuitOutcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    swap_after: Option<SwapUsage>,
}

pub fn run(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--help") {
        println!("{HELP}");
        return Ok(0);
    }
    let json = args.has("--json");
    let limit = match args.last_value("--limit") {
        Some(value) => value.parse::<usize>().map_err(|_| CliError::new(format!("--limit needs a number, not {}", value), 2))?,
        None => 15,
    };
    let wanted: Vec<String> = args
        .values
        .get("--quit")
        .into_iter()
        .flatten()
        .flat_map(|value| value.split(','))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();

    let before = swap::usage();
    let everyone = swap::holders(usize::MAX);

    if wanted.is_empty() {
        let report = SwapReport { swap: before, holders: everyone.into_iter().take(limit).collect(), quit: Vec::new(), swap_after: None };
        if json {
            print_json(&report)?;
        } else {
            print_usage(&report.swap);
            println!();
            print_holders(&report.holders);
        }
        return Ok(0);
    }

    // Each name or pid to one target; a pid not in the list may still be quit.
    let mut targets: Vec<(i32, String)> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    for value in &wanted {
        match everyone.iter().find(|holder| swap::matches(holder, value)) {
            Some(holder) => match holder.pid {
                Some(pid) => targets.push((pid, holder.name.clone())),
                None => unknown.push(format!("{} (only its helpers are running)", value)),
            },
            None => match value.parse::<i32>() {
                Ok(pid) if pid > 1 => targets.push((pid, format!("pid {}", pid))),
                _ => unknown.push(value.clone()),
            },
        }
    }
    let mut seen = std::collections::HashSet::new();
    targets.retain(|(pid, _)| seen.insert(*pid));
    if !unknown.is_empty() {
        return Err(CliError::new(format!("not running or holding no memory out of RAM: {}", unknown.join(", ")), 2));
    }

    let force = args.has("--force");
    if !args.has("--yes") {
        if json {
            let report = SwapReport { swap: before, holders: everyone.into_iter().take(limit).collect(), quit: Vec::new(), swap_after: None };
            print_json(&report)?;
        } else {
            let names: Vec<String> = targets.iter().map(|(pid, name)| format!("{}  {}", name, color("2", &format!("pid {}", pid)))).collect();
            tui::say(Tone::Warning, &format!("Would {} {}", if force { "force quit" } else { "quit" }, targets.len()), &names);
            println!("{}", color("2", "  Nothing was changed. Add --yes to quit them."));
        }
        return Ok(0);
    }

    let outcomes: Vec<QuitOutcome> = targets.iter().map(|(pid, _)| swap::quit(*pid, force, QUIT_WAIT)).collect();
    // macOS releases the memory of an exited app in a moment.
    std::thread::sleep(Duration::from_secs(1));
    let after = swap::usage();
    let failed = outcomes.iter().any(|outcome| !matches!(outcome.result, QuitResult::Quit));
    if json {
        print_json(&SwapReport { swap: before, holders: swap::holders(limit), quit: outcomes, swap_after: Some(after) })?;
    } else {
        print_outcomes(&outcomes);
        println!();
        print_change(&before, &after);
    }
    Ok(if failed { 1 } else { 0 })
}

fn print_usage(usage: &SwapUsage) {
    let detail = format!(
        "· {} used of {} · {} {} on disk, {}",
        human_memory(usage.used_bytes as i64),
        human_memory(usage.total_bytes as i64),
        usage.files.len(),
        if usage.files.len() == 1 { "file" } else { "files" },
        human_memory(usage.files_bytes as i64)
    );
    tui::say(Tone::Accent, &format!("{} {}", color("1", "Swap"), color("2", &detail)), &[]);
}

fn print_holders(holders: &[SwapHolder]) {
    if holders.is_empty() {
        tui::say(Tone::Success, "No app has memory out of RAM.", &[]);
        return;
    }
    let mut lines: Vec<String> = holders
        .iter()
        .map(|holder| {
            let pid = holder.pid.map(|pid| format!("pid {}", pid)).unwrap_or_else(|| "helpers only".to_string());
            let note = match &holder.protected {
                Some(reason) => format!("{} · {}", pid, reason),
                None => pid,
            };
            format!(
                "{:>9}  {}  {}",
                human_memory(holder.out_of_ram_bytes as i64),
                holder.name,
                color("2", &format!("{} · {} in all", note, human_memory(holder.memory_bytes as i64)))
            )
        })
        .collect();
    if let Some(first) = holders.iter().find(|holder| holder.protected.is_none() && holder.pid.is_some()) {
        lines.push(color("2", &format!("Quit one to free its swap: maclean swap --quit \"{}\" --yes", first.name)));
    }
    tui::say(Tone::Accent, &format!("{} {}", color("1", "Memory out of RAM"), color("2", "· compressed or in swap, most first")), &lines);
}

fn print_outcomes(outcomes: &[QuitOutcome]) {
    for outcome in outcomes {
        let name = if outcome.name.is_empty() { format!("pid {}", outcome.pid) } else { outcome.name.clone() };
        let (tone, text) = match &outcome.result {
            QuitResult::Quit => (Tone::Success, format!("Quit {}", name)),
            QuitResult::StillRunning => (Tone::Warning, format!("{} is still open; it may be asking to save. Use --force to force quit.", name)),
            QuitResult::Refused { reason } => (Tone::Warning, format!("Left {} running: {}", name, reason)),
            QuitResult::NotFound => (Tone::Dim, format!("{} is not running", name)),
            QuitResult::Failed { reason } => (Tone::Danger, format!("Could not quit {}: {}", name, reason)),
        };
        tui::say(tone, &text, &[]);
    }
}

fn print_change(before: &SwapUsage, after: &SwapUsage) {
    let freed = before.used_bytes.saturating_sub(after.used_bytes);
    let detail = format!(
        "· {} → {} used · {} {} on disk",
        human_memory(before.used_bytes as i64),
        human_memory(after.used_bytes as i64),
        after.files.len(),
        if after.files.len() == 1 { "file" } else { "files" },
    );
    let lines = if after.files_bytes < before.files_bytes {
        Vec::new()
    } else {
        vec![color("2", "macOS deletes swap files it no longer needs on its own, usually within minutes.")]
    };
    tui::say(
        if freed > 0 { Tone::Success } else { Tone::Info },
        &format!("{} {}", color("1", &format!("Swap freed {}", human_memory(freed as i64))), color("2", &detail)),
        &lines,
    );
}
