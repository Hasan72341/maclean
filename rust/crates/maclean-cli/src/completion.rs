//! Shell completion output for bash, zsh and fish.
//!
//! The scripts reference the same command and flag names the CLI accepts. They
//! are printed, never installed: no file outside the caller's terminal is
//! touched.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shell {
    Bash,
    Zsh,
    Fish,
}

impl Shell {
    pub fn parse(value: &str) -> Option<Shell> {
        match value {
            "bash" => Some(Shell::Bash),
            "zsh" => Some(Shell::Zsh),
            "fish" => Some(Shell::Fish),
            _ => None,
        }
    }
}

pub const COMMANDS: [(&str, &str); 25] = [
    ("clean", "Free up disk space"),
    ("uninstall", "Remove apps completely"),
    ("optimize", "Refresh caches and services"),
    ("analyze", "Explore disk usage"),
    ("status", "Monitor system health"),
    ("history", "Review cleanup activity"),
    ("purge", "Remove old project artifacts"),
    ("installer", "Find and remove installer files"),
    ("slim", "Remove Intel code from universal apps"),
    ("touchid", "Configure Touch ID for sudo"),
    ("completion", "Print shell completion"),
    ("scan", "List junk without changing anything"),
    ("lens", "Map disk usage"),
    ("rules", "List scan rules"),
    ("leftovers", "List leftovers of removed apps"),
    ("apps", "List installed applications"),
    ("brew", "Manage Homebrew packages and services"),
    ("pkg", "Manage installer receipts (pkgutil)"),
    ("app-updates", "Check third-party app updates"),
    ("dev", "Xcode, Android, package and editor caches"),
    ("swap", "Show swap and quit the apps holding it"),
    ("shell", "Put maclean on your PATH and set up completion"),
    ("mcp", "Serve MacLean's tools to AI assistants (MCP)"),
    ("restore-items", "Restore items that were moved to the Trash"),
    ("version", "Show version"),
];

const CLEAN_OPTIONS: &str = "--dry-run -n --whitelist --include-caution --permanent --apply --yes --debug --json --help -h";
const UNINSTALL_OPTIONS: &str =
    "--list --with-data --dry-run -n --include-caution --permanent --apply --yes --force --debug --json --help -h";
const OPTIMIZE_OPTIONS: &str = "--dry-run -n --whitelist --yes --apply --debug --json --help -h";
const ANALYZE_OPTIONS: &str =
    "--mode --fast --full --depth --top --json --no-cache --cache-dir --clear-cache --verify-cache --verbose --help -h";
const STATUS_OPTIONS: &str = "--json --help -h";
const HISTORY_OPTIONS: &str = "--json --limit --help -h";
const PURGE_OPTIONS: &str =
    "--paths --include-empty --dry-run -n --recent-days --min-size --include-caution --permanent --apply --yes --debug --json --help -h";
const INSTALLER_OPTIONS: &str =
    "--dry-run -n --min-size --older-than --include-caution --permanent --apply --yes --debug --json --help -h";
const SLIM_OPTIONS: &str = "--dry-run -n --apply --yes --json --no-resign --help -h";
const TOUCHID_OPTIONS: &str = "--json --dry-run --yes --help -h";
const BREW_OPTIONS: &str = "--installed --outdated --search --info --services --taps --install --uninstall --upgrade --upgrade-all --service-start --service-stop --tap-add --tap-remove --cask --zap --cleanup --update --doctor --apply --yes --json --help -h";
const PKG_OPTIONS: &str = "--list --files --forget --apply --yes --json --help -h";
const APP_UPDATE_OPTIONS: &str = "--json --help -h";
const RESTORE_OPTIONS: &str = "--apply --yes --json --help -h";

/// Text for inside a single-quoted shell word: each `'` closes the word,
/// adds an escaped quote and opens it again.
fn quoted(text: &str) -> String {
    text.replace('\'', "'\\''")
}

/// The program and Mole's names, each once: `maclean mo mole`, or `mo mole`.
fn names_for(program: &str) -> Vec<&str> {
    let mut names = vec![program];
    for alias in ["mo", "mole"] {
        if !names.contains(&alias) {
            names.push(alias);
        }
    }
    names
}

pub fn for_shell(shell: Shell, program: &str) -> String {
    match shell {
        Shell::Bash => bash(program),
        Shell::Zsh => zsh(program),
        Shell::Fish => fish(program),
    }
}

fn bash(program: &str) -> String {
    let names = COMMANDS
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<&str>>()
        .join(" ");
    format!(
        r#"# {program} bash completion
#
# Install for the current shell:
#   if output="$({program} completion bash 2>/dev/null)"; then eval "$output"; fi
# Or add that line to ~/.bashrc / ~/.bash_profile.

_{program}_complete() {{
    local cur prev words cword
    COMPREPLY=()
    cur="${{COMP_WORDS[COMP_CWORD]}}"
    prev="${{COMP_WORDS[COMP_CWORD-1]}}"
    cword=$COMP_CWORD

    local commands="{names}"

    if [[ $cword -eq 1 ]]; then
        if [[ "$cur" == -* ]]; then
            COMPREPLY=( $(compgen -W "--version --help -h" -- "$cur") )
        else
            COMPREPLY=( $(compgen -W "$commands" -- "$cur") )
        fi
        return 0
    fi

    local cmd="${{COMP_WORDS[1]}}"
    case "$cmd" in
        clean)              COMPREPLY=( $(compgen -W "{clean}" -- "$cur") ) ;;
        uninstall)          COMPREPLY=( $(compgen -W "{uninstall}" -- "$cur") ) ;;
        optimize|optimise)  COMPREPLY=( $(compgen -W "{optimize}" -- "$cur") ) ;;
        analyze|analyse|lens) COMPREPLY=( $(compgen -W "{analyze}" -- "$cur") ) ;;
        status)             COMPREPLY=( $(compgen -W "{status}" -- "$cur") ) ;;
        history)            COMPREPLY=( $(compgen -W "{history}" -- "$cur") ) ;;
        purge)              COMPREPLY=( $(compgen -W "{purge}" -- "$cur") ) ;;
        installer)          COMPREPLY=( $(compgen -W "{installer}" -- "$cur") ) ;;
        slim)               COMPREPLY=( $(compgen -W "{slim}" -- "$cur") ) ;;
        touchid)            COMPREPLY=( $(compgen -W "enable disable status {touchid}" -- "$cur") ) ;;
        brew)               COMPREPLY=( $(compgen -W "{brew}" -- "$cur") ) ;;
        pkg)                COMPREPLY=( $(compgen -W "{pkg}" -- "$cur") ) ;;
        app-updates)        COMPREPLY=( $(compgen -W "{appupdates}" -- "$cur") ) ;;
        restore-items)      COMPREPLY=( $(compgen -W "{restore}" -- "$cur") ) ;;
        completion)         COMPREPLY=( $(compgen -W "bash zsh fish" -- "$cur") ) ;;
        *)
            COMPREPLY=( $(compgen -W "--help -h" -- "$cur") )
            ;;
    esac

    if [[ "$prev" == "--path" || "$prev" == "--library" || "$prev" == "--yara-rules" || "$prev" == "--cache-dir" ]]; then
        COMPREPLY=( $(compgen -d -- "$cur") )
    fi
    if [[ "$prev" == "--mode" ]]; then
        COMPREPLY=( $(compgen -W "fast full" -- "$cur") )
    fi
    return 0
}}

{bash_aliases}# mc is MacLean's short alias; another program called mc keeps its own.
case "$(readlink "$(command -v mc 2>/dev/null)" 2>/dev/null)" in
    */maclean) complete -F _{program}_complete mc ;;
esac
"#,
        program = program,
        bash_aliases = names_for(program).iter().map(|name| format!("complete -F _{}_complete {}\n", program, name)).collect::<String>(),
        names = names,
        clean = CLEAN_OPTIONS,
        uninstall = UNINSTALL_OPTIONS,
        optimize = OPTIMIZE_OPTIONS,
        analyze = ANALYZE_OPTIONS,
        status = STATUS_OPTIONS,
        history = HISTORY_OPTIONS,
        purge = PURGE_OPTIONS,
        installer = INSTALLER_OPTIONS,
        slim = SLIM_OPTIONS,
        touchid = TOUCHID_OPTIONS,
        brew = BREW_OPTIONS,
        pkg = PKG_OPTIONS,
        appupdates = APP_UPDATE_OPTIONS,
        restore = RESTORE_OPTIONS,
    )
}

fn zsh(program: &str) -> String {
    let mut commands = String::new();
    for (name, description) in COMMANDS.iter() {
        commands.push_str(&format!("        '{}:{}'\n", name, quoted(description)));
    }

    format!(
        r#"#compdef {aliases}
# {program} zsh completion
#
# Install for the current shell:
#   if output="$({program} completion zsh 2>/dev/null)"; then eval "$output"; fi
# Or add that line to ~/.zshrc.

_{program}() {{
    local -a commands
    commands=(
{commands}    )

    _arguments -C \
        '1: :->command' \
        '*:: :->args' && return 0

    case $state in
        command)
            _describe -t commands 'command' commands
            ;;
        args)
            case $words[1] in
                clean)
                    _arguments '*: :({clean})'
                    ;;
                uninstall)
                    _arguments '*: :({uninstall})' '*:app:_files -g "*.app"'
                    ;;
                optimize|optimise)
                    _arguments '*: :({optimize})'
                    ;;
                analyze|analyse|lens)
                    _arguments '*: :({analyze})' '*:path:_files -/'
                    ;;
                status)
                    _arguments '*: :({status})'
                    ;;
                history)
                    _arguments '*: :({history})'
                    ;;
                purge)
                    _arguments '*: :({purge})' '*:path:_files -/'
                    ;;
                installer)
                    _arguments '*: :({installer})'
                    ;;
                slim)
                    _arguments '*: :({slim})'
                    ;;
                touchid)
                    _arguments '1: :(enable disable status)' '*: :({touchid})'
                    ;;
                brew)
                    _arguments '*: :({brew})'
                    ;;
                pkg)
                    _arguments '*: :({pkg})'
                    ;;
                app-updates)
                    _arguments '*: :({appupdates})'
                    ;;
                restore-items)
                    _arguments '*: :({restore})'
                    ;;
                completion)
                    _arguments '1: :(bash zsh fish)'
                    ;;
            esac
            ;;
    esac
}}

# Autoloaded from $fpath this file is the completion function itself; eval'd
# from ~/.zshrc it registers that function instead.
if [[ "${{funcstack[1]}}" == "_{program}" ]]; then
    _{program} "$@"
elif (( $+functions[compdef] )); then
    compdef _{program} {aliases}
    # mc is MacLean's short alias; another program called mc keeps its own.
    [[ ${{commands[mc]:A}} == */maclean ]] && compdef _{program} mc
fi
"#,
        program = program,
        aliases = names_for(program).join(" "),
        commands = commands,
        clean = CLEAN_OPTIONS,
        uninstall = UNINSTALL_OPTIONS,
        optimize = OPTIMIZE_OPTIONS,
        analyze = ANALYZE_OPTIONS,
        status = STATUS_OPTIONS,
        history = HISTORY_OPTIONS,
        purge = PURGE_OPTIONS,
        installer = INSTALLER_OPTIONS,
        slim = SLIM_OPTIONS,
        touchid = TOUCHID_OPTIONS,
        brew = BREW_OPTIONS,
        pkg = PKG_OPTIONS,
        appupdates = APP_UPDATE_OPTIONS,
        restore = RESTORE_OPTIONS,
    )
}

fn fish(program: &str) -> String {
    let mut output = String::new();
    output.push_str(&format!("# {} fish completion\n", program));
    output.push_str("#\n");
    output.push_str(&format!(
        "# Install: {} completion fish > ~/.config/fish/completions/{}.fish\n\n",
        program, program
    ));

    for (name, description) in COMMANDS.iter() {
        output.push_str(&format!(
            "complete -c {program} -n __fish_use_subcommand -a {name} -d '{description}'\n",
            program = program,
            name = name,
            description = quoted(description)
        ));
    }

    let flags: &[(&str, &str)] = &[
        ("clean", CLEAN_OPTIONS),
        ("uninstall", UNINSTALL_OPTIONS),
        ("optimize", OPTIMIZE_OPTIONS),
        ("analyze", ANALYZE_OPTIONS),
        ("lens", ANALYZE_OPTIONS),
        ("status", STATUS_OPTIONS),
        ("history", HISTORY_OPTIONS),
        ("purge", PURGE_OPTIONS),
        ("installer", INSTALLER_OPTIONS),
        ("slim", SLIM_OPTIONS),
        ("touchid", TOUCHID_OPTIONS),
        ("brew", BREW_OPTIONS),
        ("pkg", PKG_OPTIONS),
        ("app-updates", APP_UPDATE_OPTIONS),
        ("restore-items", RESTORE_OPTIONS),
    ];
    for (command, options) in flags {
        for option in options.split_whitespace() {
            let long = option.trim_start_matches('-');
            if option.starts_with("--") {
                output.push_str(&format!(
                    "complete -c {} -n '__fish_seen_subcommand_from {}' -l {}\n",
                    program, command, long
                ));
            } else if option.starts_with('-') && option.len() == 2 {
                output.push_str(&format!(
                    "complete -c {} -n '__fish_seen_subcommand_from {}' -s {}\n",
                    program, command, long
                ));
            }
        }
    }

    output.push_str(&format!(
        "complete -c {p} -n '__fish_seen_subcommand_from touchid' -a 'enable disable status'\n",
        p = program
    ));
    output.push_str(&format!(
        "complete -c {p} -n '__fish_seen_subcommand_from completion' -a 'bash zsh fish'\n",
        p = program
    ));
    // mc is MacLean's short alias; another program called mc keeps its own.
    output.push_str(&format!(
        "if string match -q '*/maclean' -- (realpath (command -v mc) 2>/dev/null)\n    complete -c mc -w {p}\nend\n",
        p = program
    ));
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_shells() {
        assert_eq!(Shell::parse("bash"), Some(Shell::Bash));
        assert_eq!(Shell::parse("zsh"), Some(Shell::Zsh));
        assert_eq!(Shell::parse("fish"), Some(Shell::Fish));
        assert_eq!(Shell::parse("powershell"), None);
    }

    #[test]
    fn bash_mentions_every_command() {
        let script = for_shell(Shell::Bash, "maclean");
        for (command, _) in COMMANDS.iter() {
            assert!(script.contains(command), "bash missing {}", command);
        }
        assert!(script.contains("complete -F _maclean_complete maclean"));
        assert!(script.contains("complete -F _maclean_complete mo"));
        assert!(script.contains("complete -F _maclean_complete mole"));
    }

    /// A quote in a description once broke the whole zsh script.
    #[test]
    fn every_script_parses_in_its_shell() {
        for (shell, kind) in [("bash", Shell::Bash), ("zsh", Shell::Zsh), ("fish", Shell::Fish)] {
            let binary = format!("/bin/{}", shell);
            let found = [binary.clone(), format!("/opt/homebrew/bin/{}", shell), format!("/usr/local/bin/{}", shell)]
                .into_iter()
                .find(|path| std::path::Path::new(path).exists());
            let Some(found) = found else { continue };
            let script = for_shell(kind, "maclean");
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), &script).unwrap();
            let output = std::process::Command::new(&found).arg("-n").arg(file.path()).output().unwrap();
            assert!(output.status.success(), "{} rejects its script: {}", shell, String::from_utf8_lossy(&output.stderr));
        }
        assert!(for_shell(Shell::Zsh, "maclean").contains("compdef _maclean mc"), "mc is completed when it is MacLean");
    }

    #[test]
    fn zsh_declares_the_aliases() {
        let script = for_shell(Shell::Zsh, "maclean");
        assert!(script.starts_with("#compdef maclean mo mole"));
        assert!(script.contains("'clean:Free up disk space'"));
        assert!(script.contains("compdef _maclean maclean mo mole"), "works when eval'd");
    }

    #[test]
    fn fish_offers_subcommands_and_flags() {
        let script = for_shell(Shell::Fish, "maclean");
        assert!(script.contains("-a clean -d 'Free up disk space'"));
        assert!(script.contains("__fish_seen_subcommand_from purge"));
        assert!(script.contains("-l dry-run"));
        assert!(script.contains("__fish_seen_subcommand_from lens"));
        assert!(script.contains("-l mode"));
    }

    #[test]
    fn completion_uses_the_invoked_name() {
        let script = for_shell(Shell::Bash, "mo");
        assert!(script.contains("complete -F _mo_complete mo"));
        assert!(script.contains("_mo_complete()"));
    }
}
