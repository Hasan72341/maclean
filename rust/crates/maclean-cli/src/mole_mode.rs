//! How a run started as `mo` or `mole` behaves: the way Mole does.
//!
//! Mole acts when it is run (`mo clean` cleans, `mo optimize` optimizes) and
//! uses `--dry-run` to preview; `maclean` previews unless `--apply --yes`.
//! Mole rejects options it does not know with exit status 1; `maclean`
//! accepts MacLean's own options on top, so `mo` takes both sets.
//!
//! This module only decides what a Mole command line means. The commands
//! themselves, and every safety check they make, are MacLean's.

use super::{CliError, ParsedArgs};

/// Every option a MacLean command reads, plus Mole's own. `mo` refuses
/// anything else, as Mole does. A test keeps this list in step with the
/// options the code reads.
pub const KNOWN_FLAGS: &[&str] = &[
    "--add-path", "--app", "--apply", "--archive", "--assess", "--bundle", "--cache-dir", "--cask",
    "--categories", "--category", "--clamav", "--clamav-db", "--clean", "--cleanup", "--clear-cache",
    "--completion", "--configurations", "--corpus", "--corpus-refresh", "--corpus-status",
    "--corpus-yara", "--count", "--debug", "--delete-ids", "--depth", "--detail", "--dir", "--doctor",
    "--dry-run", "--entries", "--events", "--exclude", "--ext", "--external", "--fast", "--files",
    "--flush-dns", "--folded-of", "--force", "--forget", "--full", "--help", "--home",
    "--home-only", "--include", "--include-caution", "--include-empty", "--include-junk",
    "--include-library", "--info", "--install", "--interval", "--json", "--keep", "--keep-bytes",
    "--keep-data", "--large-bytes", "--last-used", "--library", "--limit", "--link", "--list",
    "--max-distance", "--memory", "--min-bytes", "--min-size", "--mode", "--moves-file",
    "--nightly", "--no-apps", "--no-bundled-rules", "--no-cache", "--no-corpus-yara", "--no-document-versions",
    "--no-input", "--no-mail", "--no-permissions", "--no-photos", "--no-prompt", "--no-resign",
    "--no-system", "--older-than", "--outdated", "--outside-home", "--owner", "--path", "--paths",
    "--permanent", "--preview", "--preview-accuracy", "--proc-cpu-alerts", "--proc-cpu-window",
    "--profile", "--progress-file", "--read-only", "--reason", "--recent-days",
    "--remove", "--remove-completion", "--remove-path", "--reset", "--reset-paths", "--restore",
    "--restore-id", "--rule-delete", "--rule-disable", "--rule-draft", "--rule-enable",
    "--rule-export", "--rule-files", "--rule-import", "--rule-override", "--rule-reset-all",
    "--rule-reset-edits", "--rule-roots", "--rule-upsert", "--rule-validate", "--run", "--save",
    "--scope", "--search", "--select", "--service", "--service-start", "--service-stop",
    "--services", "--shell", "--similar", "--similar-images", "--spotlight", "--stream",
    "--system", "--tap-add", "--tap-remove", "--taps", "--thin", "--to-trash", "--tool", "--top",
    "--trace", "--translations", "--trash", "--uninstall", "--unlink", "--unused-days",
    "--update", "--upgrade", "--upgrade-all", "--verbose", "--verify-cache", "--version",
    "--watch", "--whitelist", "--with-data", "--yara-rules", "--yes", "--zap", "--interval-ms",
    "--corpus-yara-only", "--rule", "--reset-all", "--no-color", "--proc-cpu-threshold",
];

/// Commands Mole has, as Mole names them in errors.
fn mole_command(command: &str) -> bool {
    matches!(
        command,
        "clean" | "uninstall" | "optimize" | "optimise" | "analyze" | "analyse" | "status"
            | "history" | "purge" | "installer" | "slim" | "touchid" | "completion" | "update"
            | "remove" | "help" | "version"
    )
}

/// What `mo <command>` should do beyond the parsed flags.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// After cleaning the home folder, ask before cleaning system caches
    /// with sudo, as Mole does.
    pub system_clean_prompt: bool,
    /// Open MacLean's picker for this command (purge, installer, uninstall
    /// without a name) instead of printing a list.
    pub picker: bool,
    /// Ask once before removing, then remove (uninstall by name, slim).
    pub confirm: bool,
}

/// An error worded and numbered the way Mole reports a bad command line.
fn usage_error(message: String, command: &str) -> CliError {
    let hint = if command.is_empty() {
        "Use 'mole --help' for usage information.".to_string()
    } else {
        format!("Run 'mo {} --help' for usage.", command)
    };
    CliError::new(format!("{}\n{}", message, hint), 1)
}

/// Checks a `mo` command line the way Mole does and turns Mole's "act when
/// run" into MacLean's flags. `terminal` is whether a person is there to
/// answer prompts.
pub fn adapt(args: &mut ParsedArgs, terminal: bool) -> Result<Plan, CliError> {
    let Some(command) = args.command.clone() else {
        return Ok(Plan::default());
    };
    let mut flags: Vec<String> = args.flags.iter().cloned().collect();
    flags.extend(args.values.keys().cloned());
    flags.sort();
    for flag in &flags {
        if !KNOWN_FLAGS.contains(&flag.as_str()) {
            let name = if mole_command(&command) { command.as_str() } else { "" };
            return Err(usage_error(format!("Unknown option for mo {}: {}", command, flag), name));
        }
    }

    let dry_run = args.has("--dry-run");
    let mut plan = Plan::default();
    match command.as_str() {
        "clean" => {
            for removed in ["--select", "--categories", "--exclude"] {
                if args.has(removed) || args.values.contains_key(removed) {
                    return Err(CliError::new(
                        format!(
                            "mo clean {} was removed in this release.\nUse 'mo clean --dry-run' to preview cleanup and 'mo clean --whitelist' to protect paths.",
                            removed
                        ),
                        1,
                    ));
                }
            }
            if let Some(extra) = args.positionals.first() {
                return Err(usage_error(format!("Unexpected argument for mo clean: {}", extra), "clean"));
            }
            let scoped = args.has("--whitelist")
                || args.has("--system")
                || args.has("--outside-home")
                || args.has("--home-only")
                || args.values.contains_key("--path")
                || args.values.contains_key("--external");
            if !dry_run && !args.has("--whitelist") {
                act(args);
                if !scoped {
                    // The home folder first; system caches after a prompt.
                    args.flags.insert("--home-only".to_string());
                    plan.system_clean_prompt = terminal && unsafe { libc::geteuid() } != 0;
                }
            }
        }
        "optimize" | "optimise" => {
            if !dry_run && !args.has("--whitelist") && !args.has("--json") {
                act(args);
            }
        }
        "purge" => {
            if !dry_run && !args.has("--paths") {
                if args.has("--yes") {
                    act(args);
                } else if terminal {
                    plan.picker = true;
                }
            }
        }
        "installer" => {
            if !dry_run && terminal {
                plan.picker = true;
            }
        }
        "uninstall" => {
            if args.has("--whitelist") {
                return Err(CliError::new(
                    "Unknown uninstall option: --whitelist\nWhitelist management is currently supported by: mo clean --whitelist / mo optimize --whitelist\nUse 'mo uninstall --help' for supported options.",
                    1,
                ));
            }
            // Mole moves an uninstalled app to the Trash unless told otherwise.
            if !args.has("--permanent") && !args.has("--to-trash") && maclean_core::removal::mole_delete_mode().ok().flatten().is_none() {
                args.flags.insert("--to-trash".to_string());
            }
            if !dry_run && !args.has("--list") {
                if args.positionals.is_empty() {
                    plan.picker = terminal;
                } else if args.has("--yes") {
                    act(args);
                } else if terminal {
                    plan.confirm = true;
                }
            }
        }
        "slim" => {
            if !dry_run && terminal {
                plan.confirm = true;
            }
        }
        "update" | "remove" => {
            let allowed = if command == "update" { &["-f"][..] } else { &[][..] };
            if let Some(extra) = args.positionals.iter().find(|argument| !allowed.contains(&argument.as_str())) {
                return Err(usage_error(format!("Unknown {} option: {}", command, extra), &command));
            }
        }
        _ => {}
    }
    Ok(plan)
}

static ASKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Set while `mo` shows a preview it is about to ask about, so the preview
/// does not call itself a dry run.
pub fn set_asking(value: bool) {
    ASKING.store(value, std::sync::atomic::Ordering::Relaxed);
}

pub fn asking() -> bool {
    ASKING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Mole acts when run: the flags that make a MacLean command remove.
fn act(args: &mut ParsedArgs) {
    args.flags.insert("--apply".to_string());
    args.flags.insert("--yes".to_string());
}

/// Mole's wording for a command it does not have.
pub fn unknown_command(command: &str) -> CliError {
    usage_error(format!("Unknown command: {}", command), "")
}

/// `MOLE_DRY_RUN=1` previews and `MO_DEBUG=1` adds detail, as `--dry-run`
/// and `--debug` do; both work for `maclean` too.
pub fn environment_flags() -> Vec<String> {
    let mut flags = Vec::new();
    if std::env::var("MOLE_DRY_RUN").map_or(false, |value| value.trim() == "1") {
        flags.push("--dry-run".to_string());
    }
    if std::env::var("MO_DEBUG").map_or(false, |value| value.trim() == "1") {
        flags.push("--debug".to_string());
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &[&str]) -> ParsedArgs {
        ParsedArgs::parse(&line.iter().map(|value| value.to_string()).collect::<Vec<_>>()).unwrap()
    }

    /// Every option the code reads is one `mo` accepts.
    #[test]
    fn known_flags_cover_what_the_code_reads() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut missing = Vec::new();
        for entry in std::fs::read_dir(&directory).unwrap().flatten() {
            let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
            for call in ["has(\"", "last_value(\"", "values.get(\"", "contains_key(\""] {
                for piece in text.split(call).skip(1) {
                    let flag: String = piece.chars().take_while(|character| *character != '"').collect();
                    if flag.starts_with("--") && !KNOWN_FLAGS.contains(&flag.as_str()) && !missing.contains(&flag) {
                        missing.push(flag);
                    }
                }
            }
        }
        assert!(missing.is_empty(), "add to KNOWN_FLAGS: {:?}", missing);
    }

    #[test]
    fn mole_commands_act_when_run() {
        let mut args = parse(&["clean"]);
        let plan = adapt(&mut args, true).unwrap();
        assert!(args.has("--apply") && args.has("--yes") && args.has("--home-only"));
        assert_eq!(plan.system_clean_prompt, unsafe { libc::geteuid() } != 0);

        let mut args = parse(&["clean", "--dry-run"]);
        adapt(&mut args, true).unwrap();
        assert!(!args.has("--apply"), "a dry run never applies");

        let mut args = parse(&["purge"]);
        assert!(adapt(&mut args, true).unwrap().picker);
        let mut args = parse(&["purge", "--yes"]);
        adapt(&mut args, false).unwrap();
        assert!(args.has("--apply"));
        let mut args = parse(&["purge"]);
        adapt(&mut args, false).unwrap();
        assert!(!args.has("--apply"), "no one to ask: a list, nothing removed");
    }

    #[test]
    fn uninstall_uses_the_trash_unless_told() {
        let mut args = parse(&["uninstall", "Foo"]);
        let plan = adapt(&mut args, true).unwrap();
        assert!(args.has("--to-trash") && plan.confirm && !args.has("--apply"));
        let mut args = parse(&["uninstall", "--permanent", "Foo"]);
        adapt(&mut args, true).unwrap();
        assert!(!args.has("--to-trash"));
    }

    #[test]
    fn bad_command_lines_fail_like_mole() {
        for line in [&["clean", "--bogus"][..], &["clean", "extra"], &["clean", "--select"], &["uninstall", "--whitelist"]] {
            let mut args = parse(line);
            let error = adapt(&mut args, false).unwrap_err();
            assert_eq!(error.code, 1, "{:?}: {}", line, error.message);
        }
        let mut args = parse(&["status", "--proc-cpu-window", "1m"]);
        assert!(adapt(&mut args, false).is_ok());
    }
}
