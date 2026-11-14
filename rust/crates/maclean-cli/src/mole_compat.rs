//! Mole compatibility: command aliases, `--dry-run` precedence, argv[0]
//! detection and Mole-style help.
//!
//! This module only decides what a command means. Running it is still the
//! caller's job, so every alias ends up in the same flag path and inherits the
//! same safety rules.

use std::path::Path;

/// Command names a `mo` or `mole` binary accepts, with their one-line summary.
pub const MOLE_COMMANDS: [(&str, &str); 14] = [
    ("clean", "Free up disk space"),
    ("uninstall", "Remove apps completely"),
    ("optimize", "Refresh caches and services"),
    ("analyze", "Explore disk usage"),
    ("status", "Monitor system health"),
    ("history", "Review cleanup activity"),
    ("purge", "Remove old project artifacts"),
    ("installer", "Find and remove installer files"),
    ("slim", "Remove Intel code from universal apps"),
    ("completion", "Print shell completion"),
    ("help", "Show help"),
    ("version", "Show version"),
    ("scan", "List junk without changing anything"),
    ("lens", "Map disk usage"),
];

/// Maps a Mole alias onto the command this binary implements.
///
/// `analyse` is only ever an alias: it resolves to the existing lens command.
pub fn resolve_alias(command: &str) -> Option<&'static str> {
    match command {
        "clean" => Some("clean"),
        "uninstall" => Some("uninstall"),
        "optimize" | "optimise" => Some("optimize"),
        "analyze" | "analyse" => Some("lens"),
        "status" => Some("status"),
        "history" => Some("history"),
        "purge" => Some("purge"),
        "installer" => Some("installer"),
        "slim" => Some("slim"),
        "touchid" => Some("touchid"),
        "completion" => Some("completion"),
        "help" => Some("help"),
        "version" => Some("version"),
        "scan" => Some("scan"),
        "lens" => Some("lens"),
        _ => None,
    }
}

/// True when the program was invoked as `mo` or `mole`.
pub fn is_mole_entry(invoked: &Path) -> bool {
    invoked
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_lowercase())
        .map(|stem| stem == "mo" || stem == "mole")
        .unwrap_or(false)
}

/// `--dry-run` always wins: it forces a preview even next to `--apply --yes`.
/// Returns the arguments to parse and whether a preview was forced.
pub fn apply_dry_run_precedence(arguments: &[String]) -> (Vec<String>, bool) {
    let mut forced = false;
    let mut kept: Vec<String> = Vec::with_capacity(arguments.len());
    for argument in arguments {
        match argument.as_str() {
            "--dry-run" | "-n" => {
                forced = true;
                kept.push("--dry-run".to_string());
            }
            "--debug" => kept.push("--trace".to_string()),
            _ => kept.push(argument.clone()),
        }
    }
    // A preview must never carry an apply instruction into the command.
    if forced {
        kept.retain(|argument| argument != "--apply" && argument != "--yes");
    }
    (kept, forced)
}

pub fn help(program: &str, version: &str) -> String {
    let mut lines: Vec<String> = vec![
        format!("{} {} — deep clean and optimize your Mac.", program, version),
        String::new(),
        "USAGE".to_string(),
        format!("  {} [command] [options]", program),
        String::new(),
        "  Running it with no command opens the interactive menu on a terminal.".to_string(),
        String::new(),
        "COMMANDS".to_string(),
    ];
    for (name, summary) in MOLE_COMMANDS.iter() {
        lines.push(format!("  {:<12} {}", name, summary));
    }
    lines.push(String::new());
    lines.push("OPTIONS".to_string());
    lines.push("  --dry-run, -n     Preview without changing anything".to_string());
    lines.push("  --debug           Verbose logs (same as --trace)".to_string());
    lines.push("  --whitelist       On clean/optimize: print the active whitelist".to_string());
    lines.push("  -h, --help        Show this help message".to_string());
    lines.push("  --version         Show the version".to_string());
    lines.push(String::new());
    lines.push("SAFETY".to_string());
    lines.push("  Nothing is removed without --apply --yes; --dry-run always wins.".to_string());
    lines.push("  Items go to the Trash unless --permanent is passed.".to_string());
    lines.push(String::new());
    lines.push("  ~/.config/mole/whitelist, whitelist_optimize and purge_paths are read".to_string());
    lines.push("  in Mole's format; matching paths are never listed for removal.".to_string());
    lines.join("\n")
}

pub fn command_help(program: &str, command: &str) -> Option<String> {
    let body = match command {
        "clean" => vec![
            "Usage: %P% clean [OPTIONS]",
            "",
            "Free up disk space: caches, logs, temporary files and leftovers of",
            "apps that are already gone.",
            "",
            "Options:",
            "  --dry-run, -n     Preview cleanup without making changes",
            "  --whitelist       Print the active whitelist and its file path",
            "  --include-caution Include items that need review",
            "  --permanent       Delete instead of moving to the Trash",
            "  --apply --yes     Actually remove the selected items",
            "  --debug           Show detailed operation logs",
            "  -h, --help        Show this help message",
        ],
        "uninstall" => vec![
            "Usage: %P% uninstall [OPTIONS] [APP ...]",
            "",
            "Remove applications and their leftover files. Without a name, an",
            "interactive selector opens on a terminal.",
            "",
            "Options:",
            "  --list            List installed apps with the name uninstall accepts",
            "  --with-data       Start with personal data selected",
            "  --dry-run, -n     Preview without making changes",
            "  --permanent       Delete instead of moving to the Trash",
            "  --apply --yes     Actually remove the selected files",
            "  -h, --help        Show this help message",
        ],
        "optimize" => vec![
            "Usage: %P% optimize [OPTIONS]",
            "",
            "Refresh system caches and services, and print the maintenance tasks",
            "this build performs.",
            "",
            "Options:",
            "  --dry-run, -n     Preview without making changes",
            "  --whitelist       Print the active optimize whitelist",
            "  --flush-dns --yes Flush the DNS cache now",
            "  -h, --help        Show this help message",
        ],
        "analyze" | "analyse" => vec![
            "Usage: %P% analyze [OPTIONS] [PATH]",
            "",
            "Explore disk usage. Without PATH the home folder is scanned.",
            "",
            "Modes:",
            "  full              Exact walk; the default. Uses the repeat cache.",
            "  fast              Spotlight preview: approximate, labelled, and",
            "                    falls back to full when Spotlight is unusable.",
            "",
            "Options:",
            "  --mode fast|full  Pick a mode (default: full, with a preview on a TTY)",
            "  --fast, --full    Shorthands for the two modes",
            "  --depth <n>       Folder depth to show (default 3)",
            "  --top <n>         Entries per folder (default 20)",
            "  --json            Machine-readable output (the exact result)",
            "  --cache-dir <dir> Store/reuse the repeat-scan snapshot here",
            "  --no-cache        Walk the tree even when a snapshot exists",
            "  -h, --help        Show this help message",
        ],
        "lens" => vec![
            "Usage: %P% lens [OPTIONS] [PATH]",
            "",
            "Map disk usage. Without PATH the home folder is scanned.",
            "",
            "Modes:",
            "  full              Exact walk; the default. Uses the repeat cache.",
            "  fast              Spotlight preview: approximate, labelled, and",
            "                    falls back to full when Spotlight is unusable.",
            "",
            "Options:",
            "  --mode fast|full  Pick a mode (default: full, with a preview on a TTY)",
            "  --fast, --full    Shorthands for the two modes",
            "  --depth <n>       Folder depth to show (default 3)",
            "  --top <n>         Entries per folder (default 20)",
            "  --json            Machine-readable output (the exact result)",
            "  --cache-dir <dir> Store/reuse the repeat-scan snapshot here",
            "  --no-cache        Walk the tree even when a snapshot exists",
            "  -h, --help        Show this help message",
        ],
        "status" => vec![
            "Usage: %P% status [OPTIONS]",
            "",
            "One-shot system health: CPU, memory, disk, network and battery.",
            "",
            "Options:",
            "  --json            Machine-readable output",
            "  -h, --help        Show this help message",
        ],
        "history" => vec![
            "Usage: %P% history [OPTIONS]",
            "",
            "Review recent cleanup activity.",
            "",
            "Options:",
            "  --json            Output history as JSON",
            "  --limit N         Show the most recent N entries, 1-200",
            "  -h, --help        Show this help message",
        ],
        "purge" => vec![
            "Usage: %P% purge [OPTIONS]",
            "",
            "Remove rebuildable project artifacts (node_modules, target, .build…).",
            "",
            "Options:",
            "  --paths           Show the custom scan directories and their file",
            "  --include-empty   Show zero-size artifact directories",
            "  --dry-run, -n     Preview without making changes",
            "  --yes             Confirm unattended cleanup of eligible items",
            "  --path <dir>      Scan this directory instead of the defaults",
            "  -h, --help        Show this help message",
        ],
        "installer" => vec![
            "Usage: %P% installer [OPTIONS]",
            "",
            "Find and remove installer files (.dmg, .pkg, .iso, .xip, .zip).",
            "",
            "Options:",
            "  --dry-run, -n     Preview without making changes",
            "  --apply --yes     Actually remove them",
            "  -h, --help        Show this help message",
        ],
        "slim" => vec![
            "Usage: %P% slim [OPTIONS]",
            "",
            "Remove the Intel code from universal apps on Apple Silicon.",
            "",
            "Options:",
            "  --dry-run, -n     Preview without making changes",
            "  --no-resign       Do not re-sign an app after thinning",
            "  --apply --yes     Actually thin the binaries",
            "  -h, --help        Show this help message",
        ],
        "touchid" => vec![
            "Usage: %P% touchid [COMMAND]",
            "",
            "Configure Touch ID for sudo via /etc/pam.d/sudo_local.",
            "",
            "Commands:",
            "  status            Show the current state (read-only)",
            "  enable            Add the pam_tid.so line",
            "  disable           Remove the pam_tid.so line",
            "",
            "Options:",
            "  --dry-run         Show the change without writing it",
            "  -h, --help        Show this help message",
        ],
        "completion" => vec![
            "Usage: %P% completion <bash|zsh|fish>",
            "",
            "Print a shell completion script on stdout.",
            "",
            "  eval \"$(%P% completion bash)\"     # current bash session",
        ],
        _ => return None,
    };
    Some(
        body.join("\n")
            .replace("%P%", program),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn analyse_is_only_an_alias_for_lens() {
        assert_eq!(resolve_alias("analyse"), Some("lens"));
        assert_eq!(resolve_alias("analyze"), Some("lens"));
        assert_eq!(resolve_alias("analyse"), resolve_alias("analyze"));
    }

    #[test]
    fn optimize_alias_keeps_its_own_command() {
        assert_eq!(resolve_alias("optimize"), Some("optimize"));
        assert_eq!(resolve_alias("optimise"), Some("optimize"));
    }

    #[test]
    fn unknown_commands_do_not_resolve() {
        assert_eq!(resolve_alias("frobnicate"), None);
    }

    #[test]
    fn detects_the_mo_and_mole_entry_points() {
        assert!(is_mole_entry(&PathBuf::from("/usr/local/bin/mo")));
        assert!(is_mole_entry(&PathBuf::from("/opt/homebrew/bin/mole")));
        assert!(is_mole_entry(&PathBuf::from("mo")));
        assert!(!is_mole_entry(&PathBuf::from("/usr/local/bin/maclean")));
        assert!(!is_mole_entry(&PathBuf::from("/usr/local/bin/maclean-monitor")));
    }

    #[test]
    fn dry_run_wins_over_apply_and_yes() {
        let arguments: Vec<String> = ["clean", "--apply", "--yes", "--dry-run"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let (kept, forced) = apply_dry_run_precedence(&arguments);
        assert!(forced);
        assert_eq!(kept, vec!["clean", "--dry-run"]);
    }

    #[test]
    fn dry_run_keeps_apply_out_of_the_flag_set() {
        let arguments: Vec<String> = ["clean", "-n", "--apply", "--yes", "--permanent"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let (kept, forced) = apply_dry_run_precedence(&arguments);
        assert!(forced);
        assert!(!kept.contains(&"--apply".to_string()));
        assert!(!kept.contains(&"--yes".to_string()));
    }

    #[test]
    fn without_dry_run_the_flags_are_untouched() {
        let arguments: Vec<String> = ["clean", "--apply", "--yes"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let (kept, forced) = apply_dry_run_precedence(&arguments);
        assert!(!forced);
        assert_eq!(kept, arguments);
    }

    #[test]
    fn debug_becomes_trace() {
        let arguments: Vec<String> = ["clean", "--debug"]
            .iter()
            .map(|value| value.to_string())
            .collect();
        let (kept, _) = apply_dry_run_precedence(&arguments);
        assert_eq!(kept, vec!["clean", "--trace"]);
    }

    #[test]
    fn help_lists_mole_commands() {
        let text = help("mo", "1.0");
        for (command, _) in MOLE_COMMANDS.iter() {
            assert!(text.contains(command), "help missing {}", command);
        }
        assert!(text.contains("--dry-run"));
    }

    #[test]
    fn per_command_help_exists_for_every_documented_command() {
        for command in [
            "clean", "uninstall", "optimize", "analyze", "lens", "status", "history", "purge",
            "installer", "slim", "touchid", "completion",
        ] {
            let text = command_help("mo", command).unwrap_or_else(|| panic!("missing {}", command));
            assert!(text.contains("Usage: mo "), "{} help lacks usage", command);
        }
        assert!(command_help("mo", "frobnicate").is_none());
    }
}
