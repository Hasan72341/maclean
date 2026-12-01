//! `update` and `remove`: MacLean itself, as Mole's commands of the same name
//! handle Mole. Both hand the work to the published installer, which already
//! downloads, checks, signs and removes; nothing here repeats it.

use super::{CliError, ParsedArgs, VERSION};
use maclean_core::process_runner;
use std::path::{Path, PathBuf};
use std::time::Duration;

const REPOSITORY: &str = "hasan72341/maclean";

fn installer_url() -> String {
    let repository = std::env::var("MACLEAN_REPO").unwrap_or_else(|_| REPOSITORY.to_string());
    format!("https://raw.githubusercontent.com/{}/main/scripts/install.sh", repository)
}

fn manifest_url() -> String {
    std::env::var("MACLEAN_BASE_URL")
        .map(|base| format!("{}/latest.txt", base.trim_end_matches('/')))
        .unwrap_or_else(|_| {
            let repository = std::env::var("MACLEAN_REPO").unwrap_or_else(|_| REPOSITORY.to_string());
            format!("https://raw.githubusercontent.com/{}/main/packaging/apple-silicon/latest.txt", repository)
        })
}

/// Homebrew's copy, when MacLean came from the cask: brew updates and removes it.
fn homebrew_install() -> Option<PathBuf> {
    ["/opt/homebrew/Caskroom/maclean", "/usr/local/Caskroom/maclean"]
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_dir())
}

/// "0.3.10" is newer than "0.3.9".
fn newer(candidate: &str, current: &str) -> bool {
    let parts = |text: &str| -> Vec<u64> {
        text.trim_start_matches('v').split('.').map(|part| part.trim().parse().unwrap_or(0)).collect()
    };
    parts(candidate) > parts(current)
}

fn latest_version() -> Result<String, CliError> {
    let result = process_runner::run(
        "/usr/bin/curl",
        &["-fsSL".to_string(), "--retry".to_string(), "2".to_string(), "--connect-timeout".to_string(), "10".to_string(), manifest_url()],
        maclean_core::timeouts::medium_probe(Duration::from_secs(30)),
    );
    if result.status != 0 {
        return Err(CliError::new("Could not reach the MacLean releases. Check your connection and try again.", 1));
    }
    result
        .stdout
        .lines()
        .find_map(|line| line.strip_prefix("version="))
        .map(|version| version.trim().to_string())
        .filter(|version| !version.is_empty())
        .ok_or_else(|| CliError::new("The release manifest is malformed.", 1))
}

/// Runs the installer from GitHub with `options`, in this terminal.
fn run_installer(options: &[&str]) -> Result<i32, CliError> {
    let script = format!("curl -fsSL {} | bash -s -- {}", installer_url(), options.join(" "));
    let status = std::process::Command::new("/bin/bash")
        .args(["-c", &script])
        .status()
        .map_err(|error| CliError::new(format!("could not run the installer: {}", error), 1))?;
    Ok(status.code().unwrap_or(1))
}

/// `update [--force|-f] [--nightly]`: installs the newest release when it is
/// newer than this one, or always with `--force`. MacLean publishes releases
/// only, so `--nightly` builds the newest release on this Mac instead.
pub fn update(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(cask) = homebrew_install() {
        println!("MacLean was installed with Homebrew ({}).", cask.display());
        println!("Update it with: brew upgrade --cask maclean");
        return Ok(0);
    }
    let force = args.has("--force") || args.positionals.iter().any(|argument| argument == "-f");
    let latest = latest_version()?;
    if args.has("--json") {
        super::print_json(&serde_json::json!({
            "command": "update",
            "current": VERSION,
            "latest": latest,
            "updateAvailable": newer(&latest, VERSION),
            "installer": installer_url(),
            "applied": false,
        }))?;
        return Ok(0);
    }
    if !force && !newer(&latest, VERSION) {
        println!("MacLean {} is the newest version.", VERSION);
        return Ok(0);
    }
    if args.has("--dry-run") {
        println!("Would update MacLean {} → {} with {}", VERSION, latest, installer_url());
        return Ok(0);
    }
    if args.has("--nightly") {
        println!("MacLean publishes releases only; building {} on this Mac.", latest);
        return run_installer(&["--from-source"]);
    }
    run_installer(&[])
}

/// What `remove` takes away, for `--dry-run`. The installer's `--uninstall`
/// is the list that counts; this shows the parts that are there.
fn removal_paths(home: &Path) -> Vec<PathBuf> {
    let library = home.join("Library");
    let mut paths = vec![
        PathBuf::from("/Applications/MacLean.app"),
        home.join("Applications/MacLean.app"),
        library.join("LaunchAgents/xyz.nyora.maclean.monitor.plist"),
        library.join("Caches/MacLean"),
        library.join("Caches/maclean"),
        library.join("Caches/xyz.nyora.maclean"),
        library.join("HTTPStorages/xyz.nyora.maclean"),
        library.join("WebKit/xyz.nyora.maclean"),
        library.join("Saved Application State/xyz.nyora.maclean.savedState"),
        library.join("Application Support/MacLean"),
        library.join("Preferences/xyz.nyora.maclean.plist"),
    ];
    for name in ["maclean", "mc"] {
        let link = PathBuf::from("/usr/local/bin").join(name);
        let ours = std::fs::read_link(&link).map_or(false, |target| target.to_string_lossy().contains("MacLean.app"));
        if ours {
            paths.push(link);
        }
    }
    paths.retain(|path| std::fs::symlink_metadata(path).is_ok());
    paths
}

/// `remove [--dry-run] [--keep-data]`: takes MacLean off this Mac. Mole's
/// config folder (~/.config/mole) is left for Mole.
pub fn remove(args: &ParsedArgs) -> Result<i32, CliError> {
    if let Some(cask) = homebrew_install() {
        println!("MacLean was installed with Homebrew ({}).", cask.display());
        println!("Remove it with: brew uninstall --cask maclean");
        return Ok(0);
    }
    let home = super::home_directory();
    let keep = |path: &Path| {
        args.has("--keep-data") && (path.ends_with("Application Support/MacLean") || path.ends_with("Preferences/xyz.nyora.maclean.plist"))
    };
    if args.has("--json") {
        let paths: Vec<String> = removal_paths(&home).into_iter().filter(|path| !keep(path)).map(|path| path.to_string_lossy().into_owned()).collect();
        super::print_json(&serde_json::json!({ "command": "remove", "paths": paths, "applied": false }))?;
        return Ok(0);
    }
    if args.has("--dry-run") {
        let paths = removal_paths(&home);
        println!("Would remove:");
        if paths.is_empty() {
            println!("  nothing; MacLean is not installed here");
        }
        for path in paths {
            if !keep(&path) {
                println!("  {}", crate::interactive::short_path(&path.to_string_lossy(), &home));
            }
        }
        return Ok(0);
    }
    let mut options = vec!["--uninstall"];
    if args.has("--keep-data") {
        options.push("--keep-data");
    }
    run_installer(&options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("0.3.10", "0.3.9"));
        assert!(newer("v1.0.0", "0.9.9"));
        assert!(!newer("0.3.7", "0.3.7"));
        assert!(!newer("0.3.6", "0.3.7"));
    }

    #[test]
    fn a_dry_run_lists_only_what_is_there() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join("Library/Caches/MacLean")).unwrap();
        let paths = removal_paths(temp.path());
        assert!(paths.contains(&temp.path().join("Library/Caches/MacLean")));
        assert!(!paths.iter().any(|path| path.starts_with(temp.path()) && !path.exists()));
    }
}
