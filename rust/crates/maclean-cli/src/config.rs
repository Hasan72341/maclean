//! Mole-compatible configuration files, read from a directory that callers
//! inject so tests never touch the real `~/.config/mole`.
//!
//! File names and line syntax follow Mole: one entry per line, `#` starts a
//! comment, `~` and `$HOME` expand to the home directory. Nothing here writes.

use std::fs;
use std::path::{Path, PathBuf};

pub const WHITELIST_FILE: &str = "whitelist";
pub const WHITELIST_OPTIMIZE_FILE: &str = "whitelist_optimize";
pub const WHITELIST_OPTIMIZE_LEGACY_FILE: &str = "whitelist_checks";
pub const PURGE_PATHS_FILE: &str = "purge_paths";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigPaths {
    pub directory: PathBuf,
}

impl ConfigPaths {
    pub fn new(directory: impl Into<PathBuf>) -> ConfigPaths {
        ConfigPaths {
            directory: directory.into(),
        }
    }

    /// `~/.config/mole`, or `$MOLE_CONFIG_DIR` when set.
    pub fn from_environment() -> ConfigPaths {
        if let Some(directory) = std::env::var_os("MOLE_CONFIG_DIR") {
            if !directory.is_empty() {
                return ConfigPaths::new(PathBuf::from(directory));
            }
        }
        ConfigPaths::new(home_directory().join(".config/mole"))
    }

    pub fn whitelist(&self) -> PathBuf {
        self.directory.join(WHITELIST_FILE)
    }

    pub fn optimize_whitelist(&self) -> PathBuf {
        self.directory.join(WHITELIST_OPTIMIZE_FILE)
    }

    pub fn optimize_whitelist_legacy(&self) -> PathBuf {
        self.directory.join(WHITELIST_OPTIMIZE_LEGACY_FILE)
    }

    pub fn purge_paths(&self) -> PathBuf {
        self.directory.join(PURGE_PATHS_FILE)
    }
}

pub fn home_directory() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// Expands `~`, `$HOME` and `${HOME}` the way Mole's config readers do.
pub fn expand_home(value: &str, home: &Path) -> String {
    let home_text = home.to_string_lossy();
    let mut text = value.to_string();
    if text == "~" {
        return home_text.into_owned();
    }
    if let Some(rest) = text.strip_prefix("~/") {
        text = format!("{}/{}", home_text, rest);
    }
    text = text.replace("${HOME}", &home_text);
    text.replace("$HOME", &home_text)
}

/// Trims a config line and drops comments and blanks.
pub fn config_line(raw: &str) -> Option<String> {
    let line = raw.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    Some(line.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Clean,
    Optimize,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Clean => "clean",
            Mode::Optimize => "optimize",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Whitelist {
    pub patterns: Vec<String>,
    /// Set while reading when a line could not be accepted, for `--whitelist`.
    pub warnings: Vec<String>,
}

impl Whitelist {
    /// Reads the whitelist for `mode` from `paths`.
    ///
    /// An error means the file exists but could not be read; callers must then
    /// refuse to continue rather than treat the user's list as empty.
    pub fn load(paths: &ConfigPaths, mode: Mode, home: &Path) -> Result<Whitelist, String> {
        let file = match mode {
            Mode::Clean => paths.whitelist(),
            Mode::Optimize => {
                let current = paths.optimize_whitelist();
                if current.is_file() {
                    current
                } else {
                    paths.optimize_whitelist_legacy()
                }
            }
        };
        if !file.exists() {
            return Ok(Whitelist::default());
        }
        let text = fs::read_to_string(&file).map_err(|error| {
            format!("could not read whitelist {}: {}", file.to_string_lossy(), error)
        })?;

        let mut whitelist = Whitelist::default();
        for raw in text.lines() {
            let Some(line) = config_line(raw) else {
                continue;
            };
            // The optimize list holds task identifiers as well as paths, so
            // only the clean list requires every entry to be a path.
            if mode == Mode::Optimize && !line.starts_with('/') && !line.starts_with('~') {
                if !whitelist.patterns.contains(&line) {
                    whitelist.patterns.push(line);
                }
                continue;
            }
            let expanded = expand_home(&line, home);
            if let Some(reason) = rejection(&expanded, &line) {
                whitelist.warnings.push(format!("{}: {}", reason, line));
                continue;
            }
            if !whitelist.patterns.contains(&expanded) {
                whitelist.patterns.push(expanded);
            }
        }
        Ok(whitelist)
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// Exact match, or a match once `*`, `?` and `[...]` are honoured.
    pub fn matches(&self, path: &str) -> bool {
        let target = strip_trailing_slash(path);
        self.patterns
            .iter()
            .any(|pattern| glob_match(&strip_trailing_slash(pattern), &target))
    }

    /// True when `path` or anything below it is covered by the whitelist.
    pub fn covers(&self, path: &str) -> bool {
        let target = strip_trailing_slash(path);
        if self.matches(&target) {
            return true;
        }
        let prefix = format!("{}/", target);
        self.patterns.iter().any(|pattern| {
            let pattern = strip_trailing_slash(pattern);
            glob_prefix_reaches(&pattern, &prefix) || glob_match(&pattern, &prefix)
        })
    }
}

fn rejection(expanded: &str, original: &str) -> Option<&'static str> {
    if original.contains("..") {
        return Some("path traversal not allowed");
    }
    if !expanded.starts_with('/') {
        return Some("must be an absolute path");
    }
    if expanded.contains("//") {
        return Some("consecutive slashes");
    }
    if expanded.chars().any(|character| character.is_control()) {
        return Some("invalid path format");
    }
    None
}

fn strip_trailing_slash(path: &str) -> String {
    if path.len() > 1 {
        path.trim_end_matches('/').to_string()
    } else {
        path.to_string()
    }
}

/// Matches one path segment against a glob pattern (`*`, `?`, `[...]`).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    let mut memo = vec![vec![None; text.len() + 1]; pattern.len() + 1];

    fn walk(
        pattern: &[char],
        text: &[char],
        pi: usize,
        ti: usize,
        memo: &mut Vec<Vec<Option<bool>>>,
    ) -> bool {
        if let Some(answer) = memo[pi][ti] {
            return answer;
        }
        let answer = if pi == pattern.len() {
            ti == text.len()
        } else {
            match pattern[pi] {
                '*' => {
                    walk(pattern, text, pi + 1, ti, memo)
                        || (ti < text.len() && walk(pattern, text, pi, ti + 1, memo))
                }
                '?' => ti < text.len() && walk(pattern, text, pi + 1, ti + 1, memo),
                '[' => {
                    if let Some((matches, next)) = class_matches(pattern, pi, text.get(ti).copied()) {
                        matches && walk(pattern, text, next, ti + 1, memo)
                    } else {
                        ti < text.len()
                            && text[ti] == '['
                            && walk(pattern, text, pi + 1, ti + 1, memo)
                    }
                }
                character => {
                    ti < text.len()
                        && text[ti] == character
                        && walk(pattern, text, pi + 1, ti + 1, memo)
                }
            }
        };
        memo[pi][ti] = Some(answer);
        answer
    }

    walk(&pattern, &text, 0, 0, &mut memo)
}

/// Parses `[abc]`, `[a-z]` and `[!abc]`, returning whether it matched and the
/// index just past the closing bracket. A missing bracket is not a class.
fn class_matches(pattern: &[char], start: usize, candidate: Option<char>) -> Option<(bool, usize)> {
    let mut index = start + 1;
    let negated = matches!(pattern.get(index), Some('!') | Some('^'));
    if negated {
        index += 1;
    }
    let mut matched = false;
    let mut first = true;
    while index < pattern.len() {
        if pattern[index] == ']' && !first {
            return Some(((matched != negated) && candidate.is_some(), index + 1));
        }
        first = false;
        if index + 2 < pattern.len() && pattern[index + 1] == '-' && pattern[index + 2] != ']' {
            let Some(candidate) = candidate else {
                index += 3;
                continue;
            };
            if pattern[index] <= candidate && candidate <= pattern[index + 2] {
                matched = true;
            }
            index += 3;
            continue;
        }
        if Some(pattern[index]) == candidate {
            matched = true;
        }
        index += 1;
    }
    None
}

fn glob_prefix_reaches(pattern: &str, prefix: &str) -> bool {
    if !has_glob(pattern) {
        return prefix.starts_with(pattern) && prefix.len() > pattern.len();
    }
    // A glob that matches the directory itself covers everything under it.
    let trimmed = pattern.trim_end_matches("/**").trim_end_matches("/*");
    glob_match(trimmed, prefix.trim_end_matches('/'))
}

pub fn has_glob(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?') || pattern.contains('[')
}

/// `$PURGE_PATHS_CONFIG`, when set, names the purge configuration outright.
pub fn purge_paths_override() -> Option<PathBuf> {
    std::env::var_os("PURGE_PATHS_CONFIG")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Keeps whitelisted paths out of a scan result. Nothing here writes.
pub fn filter_items(
    items: Vec<maclean_core::models::JunkItem>,
    whitelist: &Whitelist,
) -> Vec<maclean_core::models::JunkItem> {
    if whitelist.is_empty() {
        return items;
    }
    items
        .into_iter()
        .filter(|item| !whitelist.covers(&item.path))
        .collect()
}

/// The artifact counterpart of `filter_items`.
pub fn filter_artifacts(
    artifacts: Vec<maclean_core::artifact::Artifact>,
    whitelist: &Whitelist,
) -> Vec<maclean_core::artifact::Artifact> {
    if whitelist.is_empty() {
        return artifacts;
    }
    artifacts
        .into_iter()
        .filter(|artifact| !whitelist.covers(&artifact.path))
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PurgePaths {
    /// Custom roots from `purge_paths`, already expanded.
    pub custom: Vec<String>,
    /// True when the config file existed and held at least one entry.
    pub from_config: bool,
}

impl PurgePaths {
    /// Reads `purge_paths`. `$PURGE_PATHS_CONFIG` overrides the location, as in
    /// Mole, so a caller can point at a file in a temp directory.
    pub fn load(paths: &ConfigPaths, home: &Path) -> Result<PurgePaths, String> {
        let file = purge_paths_override().unwrap_or_else(|| paths.purge_paths());
        PurgePaths::load_file(&file, home)
    }

    pub fn load_file(file: &Path, home: &Path) -> Result<PurgePaths, String> {
        if !file.exists() {
            return Ok(PurgePaths::default());
        }
        let text = fs::read_to_string(file).map_err(|error| {
            format!(
                "could not read purge paths {}: {}",
                file.to_string_lossy(),
                error
            )
        })?;
        let mut custom: Vec<String> = Vec::new();
        for raw in text.lines() {
            let Some(line) = config_line(raw) else {
                continue;
            };
            let expanded = expand_home(&line, home);
            if !custom.contains(&expanded) {
                custom.push(expanded);
            }
        }
        let from_config = !custom.is_empty();
        Ok(PurgePaths { custom, from_config })
    }

    /// The roots a purge scan uses: the configured ones, else the defaults.
    pub fn roots(&self, defaults: &[PathBuf]) -> Vec<PathBuf> {
        if self.from_config {
            return self.custom.iter().map(PathBuf::from).collect();
        }
        defaults.to_vec()
    }
}

/// The default purge roots, in Mole's order.
pub fn default_purge_roots(home: &Path) -> Vec<PathBuf> {
    [
        "www",
        "dev",
        "Projects",
        "GitHub",
        "Code",
        "Workspace",
        "Repos",
        "Development",
        "Developer",
        "Library/CloudStorage",
        ".codex/worktrees",
        ".claude/worktrees",
        ".t3/worktrees",
    ]
    .iter()
    .map(|relative| home.join(relative))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn box_home() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn write(directory: &Path, name: &str, text: &str) {
        fs::create_dir_all(directory).unwrap();
        fs::write(directory.join(name), text).unwrap();
    }

    #[test]
    fn parses_comments_blanks_and_tilde() {
        let home = box_home();
        let home_path = PathBuf::from(maclean_core::safety::standardized(
            &home.path().to_string_lossy(),
        ));
        let config = home_path.join(".config/mole");
        write(
            &config,
            WHITELIST_FILE,
            "# keep these\n\n~/Library/Caches/Acme\n   \n$HOME/Library/Logs/Acme\n",
        );
        let whitelist = Whitelist::load(&ConfigPaths::new(&config), Mode::Clean, &home_path).unwrap();
        assert_eq!(
            whitelist.patterns,
            vec![
                format!("{}/Library/Caches/Acme", home_path.to_string_lossy()),
                format!("{}/Library/Logs/Acme", home_path.to_string_lossy()),
            ]
        );
    }

    #[test]
    fn missing_whitelist_is_empty_not_an_error() {
        let home = box_home();
        let config = ConfigPaths::new(home.path().join("absent"));
        let whitelist = Whitelist::load(&config, Mode::Clean, home.path()).unwrap();
        assert!(whitelist.is_empty());
        assert!(whitelist.warnings.is_empty());
    }

    #[test]
    fn rejects_relative_and_traversing_entries() {
        let home = box_home();
        let config = home.path().join(".config/mole");
        write(
            &config,
            WHITELIST_FILE,
            "relative/path\n~/Library/../etc\n//double\n~/keep\n",
        );
        let whitelist = Whitelist::load(&ConfigPaths::new(&config), Mode::Clean, home.path()).unwrap();
        assert_eq!(whitelist.patterns.len(), 1);
        assert_eq!(whitelist.warnings.len(), 3);
    }

    #[test]
    fn matches_exact_paths_and_globs() {
        let whitelist = Whitelist {
            patterns: vec![
                "/Users/me/Library/Caches/Acme".to_string(),
                "/Users/me/Library/Logs/Acme/*.log".to_string(),
            ],
            warnings: Vec::new(),
        };
        assert!(whitelist.matches("/Users/me/Library/Caches/Acme"));
        assert!(whitelist.matches("/Users/me/Library/Caches/Acme/"));
        assert!(whitelist.matches("/Users/me/Library/Logs/Acme/today.log"));
        assert!(!whitelist.matches("/Users/me/Library/Logs/Acme/today.txt"));
        assert!(!whitelist.matches("/Users/me/Library/Caches/Other"));
    }

    #[test]
    fn does_not_match_a_sibling_with_the_same_prefix() {
        let whitelist = Whitelist {
            patterns: vec!["/Users/me/Cache".to_string()],
            warnings: Vec::new(),
        };
        assert!(!whitelist.matches("/Users/me/CacheManager"));
    }

    #[test]
    fn covers_paths_below_a_protected_directory() {
        let whitelist = Whitelist {
            patterns: vec!["/Users/me/Library/Caches/Acme".to_string()],
            warnings: Vec::new(),
        };
        assert!(whitelist.covers("/Users/me/Library/Caches/Acme/sub/dir"));
        assert!(!whitelist.covers("/Users/me/Library/Caches/Other"));
    }

    #[test]
    fn glob_supports_question_marks_and_classes() {
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "ac"));
        assert!(glob_match("file[0-9].log", "file7.log"));
        assert!(!glob_match("file[0-9].log", "filex.log"));
        assert!(glob_match("file[!0-9].log", "filex.log"));
        assert!(glob_match("**/*.log", "a/b/c.log"));
    }

    #[test]
    fn reads_optimize_whitelist_and_legacy_name() {
        let home = box_home();
        let config = home.path().join(".config/mole");
        write(&config, WHITELIST_OPTIMIZE_FILE, "flush_dns\n");
        let current =
            Whitelist::load(&ConfigPaths::new(&config), Mode::Optimize, home.path()).unwrap();
        assert_eq!(current.patterns, vec!["flush_dns".to_string()]);

        let legacy = home.path().join("legacy");
        write(&legacy, WHITELIST_OPTIMIZE_LEGACY_FILE, "spotlight_reindex\n");
        let from_legacy =
            Whitelist::load(&ConfigPaths::new(&legacy), Mode::Optimize, home.path()).unwrap();
        assert_eq!(from_legacy.patterns, vec!["spotlight_reindex".to_string()]);
    }

    #[test]
    fn unreadable_whitelist_is_an_error() {
        let home = box_home();
        let config = home.path().join(".config/mole");
        fs::create_dir_all(config.join(WHITELIST_FILE)).unwrap();
        assert!(Whitelist::load(&ConfigPaths::new(&config), Mode::Clean, home.path()).is_err());
    }

    #[test]
    fn purge_paths_override_the_default_roots() {
        let home = box_home();
        let config = home.path().join(".config/mole");
        write(&config, PURGE_PATHS_FILE, "# mine\n~/Work/ClientA\n~/Work/ClientB\n");
        let purge = PurgePaths::load(&ConfigPaths::new(&config), home.path()).unwrap();
        assert!(purge.from_config);
        let roots = purge.roots(&default_purge_roots(home.path()));
        assert_eq!(
            roots,
            vec![home.path().join("Work/ClientA"), home.path().join("Work/ClientB")]
        );
    }

    #[test]
    fn purge_paths_fall_back_to_defaults_when_empty_or_comments_only() {
        let home = box_home();
        let config = home.path().join(".config/mole");
        write(&config, PURGE_PATHS_FILE, "# only a comment\n\n");
        let purge = PurgePaths::load(&ConfigPaths::new(&config), home.path()).unwrap();
        assert!(!purge.from_config);
        let roots = purge.roots(&default_purge_roots(home.path()));
        assert_eq!(roots.len(), 13);
    }

    #[test]
    fn purge_paths_keep_a_final_line_without_a_newline() {
        let home = box_home();
        let config = home.path().join(".config/mole");
        write(&config, PURGE_PATHS_FILE, "~/only");
        let purge = PurgePaths::load(&ConfigPaths::new(&config), home.path()).unwrap();
        assert_eq!(purge.custom, vec![home.path().join("only").to_string_lossy()]);
    }

    #[test]
    fn purge_paths_config_environment_override() {
        let home = box_home();
        let custom = home.path().join("elsewhere.conf");
        fs::write(&custom, "~/External\n").unwrap();
        let purge =
            PurgePaths::load_file(&custom, home.path()).unwrap();
        assert_eq!(purge.custom, vec![home.path().join("External").to_string_lossy()]);
    }
}
