//! `maclean dev` — developer-toolchain data per tool (Xcode, Android, package
//! caches, editors, Docker): report, and clean a selection from the report.
use super::{color, human_bytes, print_json, CliError, ParsedArgs};
use crate::tui::{self, Choice, Tone};
use maclean_core::dev_tools::{self, DevAction, DevCleanRequest, DevCleanResult, DevContext, DevReport, DevRoots, TOOL_IDS};
use std::path::Path;

const HELP: &str = "\
maclean dev — developer tools: Xcode, Android Studio, package caches, editors, Docker

USAGE
  maclean dev [--tool xcode|android|packages|editors|docker] [--json]
  maclean dev --clean [--apply --yes] [--json]   < {\"paths\":[...],\"simulators\":[...]}

  The report never changes anything. --clean reads a selection on standard
  input and accepts only paths and simulator UDIDs the report lists; without
  --apply --yes it only shows what it would do. Paths go to the Trash;
  simulators are deleted with `xcrun simctl delete`.

  On a terminal, `maclean dev` lists everything and lets you pick what to
  remove, tool by tool, with a confirmation before anything changes.
  --no-input prints the report only.";

pub fn run(args: &ParsedArgs) -> Result<i32, CliError> {
    if args.has("--help") {
        println!("{HELP}");
        return Ok(0);
    }
    let json = args.has("--json");
    let home = super::invoking_user_home().unwrap_or_else(super::home_directory);
    let roots = DevRoots::new(&home);

    if args.has("--clean") {
        if args.has("--apply") && !args.has("--yes") {
            return Err(CliError::new("--apply requires --yes", 2));
        }
        let apply = args.has("--apply") && args.has("--yes");
        let input = super::engine_cmd::read_stdin()?;
        let mut request: DevCleanRequest = if input.trim().is_empty() {
            DevCleanRequest { permanent: super::removal_permanent(args), ..DevCleanRequest::default() }
        } else {
            serde_json::from_str(&input)
                .map_err(|error| CliError::new(format!("invalid dev clean input: {}", error), 2))?
        };
        // A flag on the command line wins over the request.
        if args.has("--to-trash") || args.has("--permanent") {
            request.permanent = super::removal_permanent(args);
        }
        let report = dev_tools::report(&roots, &DevContext::live(&roots, None), None);
        let result = dev_tools::clean(&roots, &report, &request, apply, &mut dev_tools::simctl_delete);
        if apply {
            record(&result);
        }
        if json {
            print_json(&result)?;
        } else {
            print_result(&result, apply, &home);
        }
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    let tool = args.last_value("--tool");
    if let Some(tool) = tool {
        if !TOOL_IDS.contains(&tool) {
            return Err(CliError::new(
                format!("unknown tool '{}': use one of {}", tool, TOOL_IDS.join(", ")),
                2,
            ));
        }
    }
    let interactive = !json && !args.has("--no-input") && tui::stdin_is_tty() && tui::stdout_is_tty();
    let spinner = (!json && tui::stdout_is_tty()).then(|| tui::Spinner::start("Measuring Xcode, Android, package caches and editors…"));
    let report = dev_tools::report(&roots, &DevContext::live(&roots, tool), tool);
    let took = spinner.as_ref().map(|spinner| spinner.elapsed());
    drop(spinner);
    if json {
        print_json(&report)?;
        return Ok(0);
    }
    if interactive {
        return pick_and_clean(&roots, &report, &home, took);
    }
    print_report(&report, &home);
    Ok(0)
}

fn short(path: &str, home: &Path) -> String {
    crate::interactive::short_path(path, home)
}

fn tool_heading(tool: &dev_tools::DevTool) -> String {
    let mut facts = vec![human_bytes(tool.bytes)];
    if let Some(version) = &tool.version {
        facts.insert(0, format!("v{}", version));
    }
    if tool.running {
        facts.push(color("33", "running"));
    }
    format!("{} {}", color("1", &tool.name), color("2", &format!("· {}", facts.join(" · "))))
}

fn print_report(report: &DevReport, home: &Path) {
    if report.tools.is_empty() {
        tui::say(Tone::Success, "No developer tool data found.", &[]);
        return;
    }
    for tool in &report.tools {
        let mut lines = Vec::new();
        for group in &tool.groups {
            lines.push(format!(
                "{} {}",
                color("1", &group.title),
                color("2", &format!("· {} · {}", human_bytes(group.bytes), tui::amount(group.items.len(), "item")))
            ));
            for item in group.items.iter().take(8) {
                let note = item.note.clone().unwrap_or_else(|| short(&item.path, home));
                lines.push(format!("  {}", super::item_line(item.autoselect, item.bytes, &item.name, &note)));
            }
            if group.items.len() > 8 {
                lines.push(color("2", &format!("  … {} more · --json lists them all", group.items.len() - 8)));
            }
        }
        tui::say(Tone::Accent, &tool_heading(tool), &lines);
        println!();
    }
    tui::say(
        Tone::Accent,
        &format!(
            "{} {} {}",
            color("1", "Developer tools"),
            color("2", &format!("· {} ·", human_bytes(report.bytes))),
            color("32", &format!("{} safe to remove", human_bytes(report.reclaimable)))
        ),
        &[color("2", "● picked by default. Run `maclean dev` in a terminal to choose and remove.")],
    );
}

/// The removable items in report order, with what `--clean` needs for each.
fn removable(report: &DevReport) -> Vec<(&dev_tools::DevTool, &dev_tools::DevGroup, &dev_tools::DevItem)> {
    report
        .tools
        .iter()
        .flat_map(|tool| tool.groups.iter().map(move |group| (tool, group)))
        .filter(|(_, group)| group.action != DevAction::None)
        .flat_map(|(tool, group)| group.items.iter().map(move |item| (tool, group, item)))
        .collect()
}

fn pick_and_clean(roots: &DevRoots, report: &DevReport, home: &Path, took: Option<std::time::Duration>) -> Result<i32, CliError> {
    let rows = removable(report);
    let summary = report
        .tools
        .iter()
        .map(|tool| format!("{} {}", tool.name, human_bytes(tool.bytes)))
        .collect::<Vec<_>>()
        .join(" · ");
    tui::say(
        Tone::Accent,
        &format!(
            "Measured {} {}",
            color("1", &human_bytes(report.bytes)),
            color("2", &format!("· {} safe to remove{}", human_bytes(report.reclaimable), took.map(|t| format!(" · {}", tui::elapsed(t))).unwrap_or_default()))
        ),
        &[color("2", &summary)],
    );
    if rows.is_empty() {
        tui::say(Tone::Success, "Nothing to remove.", &[]);
        return Ok(0);
    }
    let choices: Vec<Choice> = rows
        .iter()
        .map(|(tool, group, item)| Choice {
            path: item.name.clone(),
            bytes: item.bytes,
            preselected: item.autoselect && item.blocked.is_none(),
            detail: item
                .blocked
                .clone()
                .or_else(|| item.note.clone())
                .unwrap_or_else(|| short(&item.path, home)),
            group: Some(format!("{} › {}", tool.name, group.title)),
        })
        .collect();
    let picked = match tui::choose_many(
        "Developer tools",
        "Caches and builds come back when the tool needs them. Simulators and emulators lose their data.",
        &choices,
    ) {
        Ok(Some(picked)) => picked,
        Ok(None) => {
            tui::say(Tone::Dim, "Cancelled. Nothing was changed.", &[]);
            return Ok(0);
        }
        Err(error) => return Err(CliError::new(format!("terminal error: {}", error), 1)),
    };
    if picked.is_empty() {
        tui::say(Tone::Dim, "Nothing selected. Nothing was changed.", &[]);
        return Ok(0);
    }

    let removal = crate::interactive::Removal::preferred();
    let mut request = DevCleanRequest { permanent: removal.permanent, ..DevCleanRequest::default() };
    for index in &picked {
        let (_, group, item) = rows[*index];
        match (group.action, &item.id) {
            (DevAction::Simulator, Some(id)) => request.simulators.push(id.clone()),
            _ => request.paths.push(item.path.clone()),
        }
    }
    let preview = dev_tools::clean(roots, report, &request, false, &mut dev_tools::simctl_delete);
    let mut lines = vec![format!("{}, {}.", tui::amount(preview.planned.len(), "item"), human_bytes(preview.bytes))];
    if !request.paths.is_empty() {
        lines.push(format!("Files and folders: {}", removal.promise(request.paths.len()).to_lowercase()));
    }
    if !request.simulators.is_empty() {
        lines.push(color("33", &format!("{} deleted with simctl, with their apps and data.", match request.simulators.len() { 1 => "1 simulator is".to_string(), n => format!("{} simulators are", n) })));
    }
    for failure in preview.failed.iter().take(4) {
        lines.push(color("33", &format!("skipped: {} — {}", short(&failure.path, home), failure.reason)));
    }
    let count = preview.planned.len();
    if !tui::confirm(&removal.question("the selected developer data"), &lines, removal.answers(count))
        .map_err(|error| CliError::new(format!("terminal error: {}", error), 1))?
    {
        return Ok(0);
    }
    let spinner = tui::Spinner::start(removal.doing());
    // Measured again now: a simulator booted, an emulator or Gradle started
    // while the picker was open must still block its files.
    let fresh = dev_tools::report(roots, &DevContext::live(roots, None), None);
    let result = dev_tools::clean(roots, &fresh, &request, true, &mut dev_tools::simctl_delete);
    drop(spinner);
    record(&result);
    print_result(&result, true, home);
    Ok(if result.failed.is_empty() { 0 } else { 1 })
}

/// Logs a developer clean in the operations log. Sizes are per clean, not
/// per item, so each item is logged without one.
fn record(result: &DevCleanResult) {
    let moved: std::collections::HashSet<&str> = result.moves.iter().map(|item| item.from.as_str()).collect();
    let (trashed, deleted): (Vec<&String>, Vec<&String>) = result.removed.iter().partition(|path| moved.contains(path.as_str()));
    super::log_run(
        "dev",
        &trashed.iter().map(|path| (path.as_str(), 0)).collect::<Vec<_>>(),
        &deleted.iter().map(|path| (path.as_str(), 0)).collect::<Vec<_>>(),
        &[],
        &result.failed.iter().map(|failure| (failure.path.as_str(), failure.reason.as_str())).collect::<Vec<_>>(),
    );
}

fn print_result(result: &DevCleanResult, apply: bool, home: &Path) {
    let listed = if apply { &result.removed } else { &result.planned };
    let mut lines: Vec<String> = listed.iter().take(12).map(|path| color("2", &short(path, home))).collect();
    if listed.len() > 12 {
        lines.push(color("2", &format!("… {} more", listed.len() - 12)));
    }
    if apply && !result.moves.is_empty() {
        lines.push(color("2", "Moved to the Trash; empty it to reclaim the space."));
    }
    let title = if apply {
        format!("Removed {} · {}", tui::amount(result.removed.len(), "item"), human_bytes(result.bytes))
    } else {
        format!("Would remove {} · {}. Nothing was changed.", tui::amount(result.planned.len(), "item"), human_bytes(result.bytes))
    };
    tui::say(if apply { Tone::Success } else { Tone::Accent }, &color("1", &title), &lines);
    if !result.failed.is_empty() {
        let lines: Vec<String> = result
            .failed
            .iter()
            .map(|failure| format!("{} {}", color("31", &short(&failure.path, home)), color("2", &format!("— {}", failure.reason))))
            .collect();
        tui::say(Tone::Danger, &format!("{} could not be removed", result.failed.len()), &lines);
    }
}
