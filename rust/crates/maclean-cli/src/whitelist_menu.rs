//! `clean --whitelist` and `optimize --whitelist` on a terminal: a checklist
//! of what can be protected, saved to Mole's own files in Mole's format, so
//! Mole and MacLean read the same choices. Off a terminal, the list is
//! printed instead.

use crate::config::{self, ConfigPaths, Mode, Whitelist};
use crate::tui::{self, Tone};
use std::path::Path;

/// What `clean --whitelist` offers: the caches Mole lists, by the names it
/// gives them. Patterns start with `~`; the saved file keeps that spelling.
const CACHE_ITEMS: &[(&str, &str, &str)] = &[
    ("Apple Mail cache", "~/Library/Caches/com.apple.mail/*", "System"),
    ("Font cache", "~/Library/Caches/com.apple.FontRegistry/*", "System"),
    ("Spotlight metadata cache", "~/Library/Caches/com.apple.spotlight/*", "System"),
    ("CloudKit cache", "~/Library/Caches/CloudKit/*", "System"),
    ("Trash", "~/.Trash", "System"),
    ("Finder metadata, .DS_Store", config::FINDER_METADATA, "System"),
    ("iOS/iPadOS device firmware (.ipsw)", "~/Library/iTunes/*Software Updates/*.ipsw", "System"),
    ("Apple Configurator 2 device firmware (.ipsw)", "~/Library/Group Containers/*.group.com.apple.configurator/**/*.ipsw", "System"),
    ("Gradle build cache", "~/.gradle/caches/*", "Developer tools"),
    ("Gradle daemon processes cache", "~/.gradle/daemon/*", "Developer tools"),
    ("Gradle worker cache", "~/.gradle/workers/*", "Developer tools"),
    ("Xcode DerivedData", "~/Library/Developer/Xcode/DerivedData/*", "Developer tools"),
    ("Xcode internal cache files", "~/Library/Caches/com.apple.dt.Xcode/*", "Developer tools"),
    ("Xcode device support symbols", "~/Library/Developer/Xcode/* DeviceSupport/*/Symbols/System/Library/Caches/*", "Developer tools"),
    ("JetBrains IDEs data", "~/Library/Application Support/JetBrains/*", "Developer tools"),
    ("JetBrains IDEs cache", "~/Library/Caches/JetBrains/*", "Developer tools"),
    ("Android Studio cache and indexes", "~/Library/Caches/Google/AndroidStudio*/*", "Developer tools"),
    ("Android build cache", "~/.android/build-cache/*", "Developer tools"),
    ("VS Code runtime cache", "~/Library/Application Support/Code/Cache/*", "Developer tools"),
    ("VS Code extension and update cache", "~/Library/Application Support/Code/CachedData/*", "Developer tools"),
    ("VS Code system cache (Cursor, VSCodium)", "~/Library/Caches/com.microsoft.VSCode/*", "Developer tools"),
    ("Cursor editor cache", "~/Library/Caches/com.todesktop.230313mzl4w4u92/*", "Developer tools"),
    ("Bazel build cache", "~/.cache/bazel/*", "Compilers and build tools"),
    ("Rust Cargo registry cache", "~/.cargo/registry/cache/*", "Compilers and build tools"),
    ("Rustup toolchain downloads", "~/.rustup/downloads/*", "Compilers and build tools"),
    ("Turbo monorepo build cache", "~/.turbo/*", "Compilers and build tools"),
    ("Next.js build cache", "~/.next/*", "Compilers and build tools"),
    ("Vite build cache", "~/.vite/*", "Compilers and build tools"),
    ("Parcel bundler cache", "~/.parcel-cache/*", "Compilers and build tools"),
    ("pre-commit hooks cache", "~/.cache/pre-commit/*", "Compilers and build tools"),
    ("Ruff Python linter cache", "~/.cache/ruff/*", "Compilers and build tools"),
    ("MyPy type checker cache", "~/.cache/mypy/*", "Compilers and build tools"),
    ("Pytest test cache", "~/.pytest_cache/*", "Compilers and build tools"),
    ("PyInstaller binary cache", "~/Library/Application Support/pyinstaller/bincache*", "Compilers and build tools"),
    ("Swift Package Manager cache", "~/.cache/swift-package-manager/*", "Compilers and build tools"),
    ("Zig compiler cache", "~/.cache/zig/*", "Compilers and build tools"),
    ("CocoaPods cache", "~/Library/Caches/CocoaPods/*", "Package managers"),
    ("npm package cache", "~/.npm/_cacache/*", "Package managers"),
    ("pip Python package cache", "~/Library/Caches/pip/*", "Package managers"),
    ("uv Python package cache", "~/.cache/uv/*", "Package managers"),
    ("tealdeer tldr pages cache", "~/Library/Caches/tealdeer/tldr-pages", "Package managers"),
    ("Homebrew downloaded packages", "~/Library/Caches/Homebrew/*", "Package managers"),
    ("Yarn v1 package cache", "~/Library/Caches/Yarn/*", "Package managers"),
    ("pnpm package store", "~/Library/pnpm/store/*", "Package managers"),
    ("Bun package cache", "~/.bun/install/cache/*", "Package managers"),
    ("Composer PHP dependencies cache (legacy)", "~/.composer/cache/*", "Package managers"),
    ("Composer PHP dependencies cache", "~/Library/Caches/composer/*", "Package managers"),
    ("RubyGems package cache", "~/.gem/ruby/*/cache/*.gem", "Package managers"),
    ("RubyGems spec cache", "~/.gem/specs/*", "Package managers"),
    ("Conda package cache", "~/.conda/pkgs", "Package managers"),
    ("Anaconda package cache", "~/anaconda3/pkgs", "Package managers"),
    ("LM Studio app cache", "~/Library/Caches/com.lmstudio.lmstudio/*", "AI and test browsers"),
    ("Codex Desktop update staging", "~/Library/Caches/com.openai.codex/org.sparkle-project.Sparkle/Installation", "AI and test browsers"),
    ("Chrome on-device AI models", "~/Library/Application Support/Google/Chrome/OptGuideOnDevice*/*", "AI and test browsers"),
    ("Chrome optimization guide models", "~/Library/Application Support/Google/Chrome/optimization_guide_model_store/*", "AI and test browsers"),
    ("Ollama models", "~/.ollama/models/*", "AI and test browsers"),
    ("Playwright browser binaries", "~/Library/Caches/ms-playwright*", "AI and test browsers"),
    ("Camoufox browser binaries", "~/Library/Caches/camoufox*", "AI and test browsers"),
    ("Cypress test runner binaries", "~/Library/Caches/Cypress*", "AI and test browsers"),
    ("Safari web browser cache", "~/Library/Caches/com.apple.Safari/*", "Browsers"),
    ("Chrome browser cache", "~/Library/Caches/Google/Chrome/*", "Browsers"),
    ("Firefox browser cache", "~/Library/Caches/Firefox/*", "Browsers"),
    ("Brave browser cache", "~/Library/Caches/BraveSoftware/Brave-Browser/*", "Browsers"),
    ("Surge proxy cache", "~/Library/Caches/com.nssurge.surge-mac/*", "Network tools"),
    ("Surge configuration and data", "~/Library/Application Support/com.nssurge.surge-mac/*", "Network tools"),
    ("Docker BuildX cache", "~/.docker/buildx/cache/*", "Containers"),
    ("Docker build cache and dangling images", "~/Library/Containers/com.docker.docker/Data", "Containers"),
    ("Podman container storage temp", "~/.local/share/containers/storage/tmp/*", "Containers"),
    ("Tart OCI/IPSW cache", "~/.tart/cache", "Containers"),
];

const CLEAN_HEADER: &str = "# Mole Whitelist - Protected paths won't be deleted\n# Saved selections replace optional defaults; built-in safety protections still apply.\n# Add one pattern per line to keep items safe.";
const OPTIMIZE_HEADER: &str = "# Mole Optimization Whitelist - These checks will be skipped during optimization";

/// The checklist on a terminal, the printed list otherwise. `tasks` are the
/// optimize task ids and names, for `Mode::Optimize`.
pub fn manage(mode: Mode, whitelist: &Whitelist, home: &Path, tasks: &[(String, String)]) -> Result<i32, String> {
    let paths = ConfigPaths::from_environment();
    let file = match mode {
        Mode::Clean => paths.whitelist(),
        Mode::Optimize => paths.optimize_whitelist(),
    };
    let own = whitelist.own_patterns(home);
    let saved = |pattern: &str| -> bool {
        if pattern == config::FINDER_METADATA {
            return whitelist.finder_metadata;
        }
        let expanded = config::expand_home(pattern, home);
        own.iter().any(|entry| *entry == expanded || entry == pattern)
    };
    let items: Vec<(String, String, String)> = match mode {
        Mode::Clean => CACHE_ITEMS.iter().map(|(name, pattern, group)| (name.to_string(), pattern.to_string(), group.to_string())).collect(),
        Mode::Optimize => tasks.iter().map(|(id, name)| (name.clone(), id.clone(), "Optimization tasks".to_string())).collect(),
    };
    // Lines the person added by hand (or Mole's defaults, before a file is
    // saved) stay in the file and in the list, written with ~ as Mole does.
    let home_prefix = format!("{}/", home.to_string_lossy().trim_end_matches('/'));
    let custom: Vec<String> = own
        .iter()
        .filter(|entry| !items.iter().any(|(_, pattern, _)| config::expand_home(pattern, home) == **entry || pattern == *entry))
        .map(|entry| match entry.strip_prefix(&home_prefix) {
            Some(rest) => format!("~/{}", rest),
            None => entry.clone(),
        })
        .collect();
    let saved_file = file.exists();

    if !(tui::stdin_is_tty() && tui::stdout_is_tty()) {
        print_list(mode, &file, &items, &custom, whitelist, &saved);
        return Ok(0);
    }

    let mut choices: Vec<tui::Choice> = items
        .iter()
        .map(|(name, pattern, group)| tui::Choice {
            path: name.clone(),
            bytes: -1,
            preselected: saved(pattern),
            detail: if pattern == config::FINDER_METADATA { ".DS_Store and ._ files".to_string() } else { pattern.clone() },
            group: Some(group.clone()),
        })
        .collect();
    choices.extend(custom.iter().map(|entry| tui::Choice {
        path: entry.clone(),
        bytes: -1,
        preselected: true,
        detail: if saved_file { "in your file" } else { "Mole default" }.to_string(),
        group: Some(if saved_file { "Your own entries" } else { "Other Mole defaults" }.to_string()),
    }));
    let subtitle = format!(
        "Selected items are protected. Saved to {}, which Mole reads too.",
        crate::interactive::short_path(&file.to_string_lossy(), home)
    );
    let title = match mode {
        Mode::Clean => "Protect from clean",
        Mode::Optimize => "Skip during optimize",
    };
    let picked = match tui::choose_many(title, &subtitle, &choices).map_err(|error| format!("terminal error: {}", error))? {
        Some(picked) => picked,
        None => {
            tui::say(Tone::Dim, "Not saved", &["The whitelist was not changed.".to_string()]);
            return Ok(0);
        }
    };
    let mut lines: Vec<String> = Vec::new();
    for index in picked {
        if index < items.len() {
            lines.push(items[index].1.clone());
        } else if let Some(entry) = custom.get(index - items.len()) {
            lines.push(entry.clone());
        }
    }
    let header = if mode == Mode::Clean { CLEAN_HEADER } else { OPTIMIZE_HEADER };
    save(&file, header, &lines)?;
    tui::say(
        Tone::Success,
        &format!("Saved {}", tui::amount(lines.len(), "pattern")),
        &[crate::interactive::short_path(&file.to_string_lossy(), home)],
    );
    Ok(0)
}

/// Writes the file the way Mole does: its header, a blank line, one
/// pattern per line.
pub fn save(file: &Path, header: &str, lines: &[String]) -> Result<(), String> {
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("could not create {}: {}", parent.display(), error))?;
    }
    let mut text = format!("{}\n\n", header);
    let mut seen: Vec<&String> = Vec::new();
    for line in lines {
        if !seen.contains(&line) {
            text.push_str(line);
            text.push('\n');
            seen.push(line);
        }
    }
    crate::config::write_atomically(file, &text).map_err(|error| format!("could not write {}: {}", file.display(), error))
}

fn print_list(
    mode: Mode,
    file: &Path,
    items: &[(String, String, String)],
    custom: &[String],
    whitelist: &Whitelist,
    saved: &dyn Fn(&str) -> bool,
) {
    println!("Whitelist ({}) {}", mode.name(), file.display());
    let on: Vec<&(String, String, String)> = items.iter().filter(|(_, pattern, _)| saved(pattern)).collect();
    if on.is_empty() && custom.is_empty() {
        println!("  nothing saved");
    }
    for (name, pattern, _) in on {
        println!("  {}  {}", pattern, name);
    }
    for entry in custom {
        println!("  {}", entry);
    }
    if mode == Mode::Clean {
        println!("Always protected:");
        for pattern in config::SAFETY_PATTERNS {
            println!("  {}", pattern);
        }
    }
    for warning in &whitelist.warnings {
        println!("  skipped {}", warning);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_files_read_back_the_same() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("whitelist");
        save(&file, CLEAN_HEADER, &["~/.Trash".to_string(), config::FINDER_METADATA.to_string(), "~/.Trash".to_string()]).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.starts_with("# Mole Whitelist"));
        assert_eq!(text.matches("~/.Trash").count(), 1, "{}", text);
        let whitelist = Whitelist::load(&ConfigPaths::new(temp.path()), Mode::Clean, temp.path()).unwrap();
        assert!(whitelist.finder_metadata);
        assert!(whitelist.covers(&temp.path().join(".Trash/old.txt").to_string_lossy()));
    }

    #[test]
    fn every_item_is_a_pattern_the_whitelist_accepts() {
        for (name, pattern, _) in CACHE_ITEMS {
            assert!(pattern.starts_with("~/") || *pattern == config::FINDER_METADATA, "{}: {}", name, pattern);
        }
    }
}
