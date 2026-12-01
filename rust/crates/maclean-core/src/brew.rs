//! Homebrew manager backend.
//!
//! Homebrew already speaks JSON for the read side and has stable commands for
//! the write side. This module only locates it, runs it with a quiet
//! environment, and turns its answers into the same small models the CLI and
//! the app show. Nothing here changes a package unless the caller passes
//! `apply`; every mutation has a dry-run that prints the command it would run.

use crate::process_runner::run_with_env;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const SHORT: Duration = Duration::from_secs(60);
const MAINTENANCE: Duration = Duration::from_secs(300);
const LONG: Duration = Duration::from_secs(1_800);

const ENVIRONMENT: [(&str, &str); 6] = [
    ("HOMEBREW_NO_AUTO_UPDATE", "1"),
    ("HOMEBREW_NO_ANALYTICS", "1"),
    ("HOMEBREW_NO_ENV_HINTS", "1"),
    ("HOMEBREW_NO_INSTALL_CLEANUP", "1"),
    ("HOMEBREW_NO_COLOR", "1"),
    ("HOMEBREW_NONINTERACTIVE", "1"),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewPackage {
    pub name: String,
    pub display_name: Option<String>,
    pub description: Option<String>,
    pub version: Option<String>,
    #[serde(default)]
    pub installed_versions: Vec<String>,
    pub kind: String,
    pub tap: Option<String>,
    pub pinned: bool,
    pub outdated: bool,
    pub latest_version: Option<String>,
    pub bytes: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewTap {
    pub name: String,
    pub path: Option<String>,
    pub formula_count: Option<usize>,
    pub cask_count: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewService {
    pub name: String,
    pub status: String,
    pub user: Option<String>,
    pub file: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewList {
    pub brew_version: String,
    pub prefix: String,
    pub formulae: Vec<BrewPackage>,
    pub casks: Vec<BrewPackage>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewSearch {
    pub query: String,
    pub formulae: Vec<BrewPackage>,
    pub casks: Vec<BrewPackage>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewServices {
    pub services: Vec<BrewService>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewTaps {
    pub taps: Vec<BrewTap>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewAction {
    pub apply: bool,
    pub command: String,
    pub ok: bool,
    pub output: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrewInfo {
    pub package: BrewPackage,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub caveats: Option<String>,
    pub dependencies: Vec<String>,
    pub required_by: Vec<String>,
    pub artifacts: Vec<String>,
    pub installed_on_request: bool,
}

struct OutdatedInfo {
    current: String,
}

pub struct Brew {
    binary: PathBuf,
    prefix: PathBuf,
}

impl Brew {
    /// The brew a normal shell would run: the Apple-silicon and Intel paths,
    /// then a Homebrew under the user's home. `MACLEAN_BREW` overrides both.
    pub fn locate() -> Option<Brew> {
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Ok(override_path) = std::env::var("MACLEAN_BREW") {
            if !override_path.is_empty() {
                candidates.push(PathBuf::from(override_path));
            }
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin/brew"));
        candidates.push(PathBuf::from("/usr/local/bin/brew"));
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(PathBuf::from(home).join(".linuxbrew/bin/brew"));
        }
        candidates.into_iter().find(|path| path.is_file()).map(|binary| {
            let prefix = binary
                .parent()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .unwrap_or_default();
            Brew { binary, prefix }
        })
    }

    /// The cask that installed the app at `app_path`, if Homebrew did. A cask
    /// keeps a link to each app it installed at `Caskroom/<cask>/<version>/`.
    /// Only this Homebrew's own Caskroom counts, and only a cask with an
    /// install receipt, so a look-alike folder or a stray link never makes
    /// MacLean run brew for an app Homebrew does not manage.
    pub fn cask_for_app(&self, app_path: &str) -> Option<String> {
        cask_in(&self.prefix.join("Caskroom"), app_path)
    }

    /// Drops Homebrew's record of a cask whose app MacLean just removed, with
    /// its links, man pages and completions. The app itself is already gone
    /// or in the Trash, so this never deletes what the person chose to keep.
    pub fn forget_cask(&self, token: &str) -> Result<String, String> {
        self.run(&["uninstall", "--cask", token], Duration::from_secs(300))
    }

    pub fn prefix(&self) -> &Path {
        &self.prefix
    }

    fn run(&self, arguments: &[&str], timeout: Duration) -> Result<String, String> {
        let arguments: Vec<String> = arguments.iter().map(|value| value.to_string()).collect();
        let result = run_with_env(
            &self.binary.to_string_lossy(),
            &arguments,
            &ENVIRONMENT,
            timeout,
        );
        if result.status == 0 {
            return Ok(result.stdout);
        }
        let stderr = result.stderr.trim();
        let stdout = result.stdout.trim();
        Err(if !stderr.is_empty() {
            stderr.to_string()
        } else if !stdout.is_empty() {
            stdout.to_string()
        } else if result.timed_out {
            "Homebrew did not finish in time.".to_string()
        } else {
            format!("Homebrew exited with status {}.", result.status)
        })
    }

    pub fn version(&self) -> String {
        self.run(&["--version"], SHORT)
            .ok()
            .and_then(|text| text.lines().next().map(|line| line.trim().to_string()))
            .unwrap_or_default()
    }

    fn package_size(&self, name: &str, cask: bool) -> Option<u64> {
        self.package_sizes(&[name], cask).pop().flatten()
    }

    /// On-disk size of each package, summed over its installed versions.
    ///
    /// A keg's contents do not change after install, so each version folder's
    /// size is cached by path and modification time; only new or changed
    /// versions are walked, in parallel.
    fn package_sizes(&self, names: &[&str], cask: bool) -> Vec<Option<u64>> {
        use rayon::prelude::*;
        let root = self.prefix.join(if cask { "Caskroom" } else { "Cellar" });
        let mut cache = SizeCache::load();
        let kegs: Vec<Option<Vec<(String, i64)>>> = names
            .iter()
            .map(|name| version_folders(&root.join(name)))
            .collect();
        let misses: Vec<(String, i64)> = kegs
            .iter()
            .flatten()
            .flatten()
            .filter(|(path, mtime)| cache.get(path, *mtime).is_none())
            .cloned()
            .collect();
        let walked: Vec<(String, i64, u64)> = misses
            .into_par_iter()
            .map(|(path, mtime)| {
                let bytes = directory_size(Path::new(&path)).unwrap_or(0);
                (path, mtime, bytes)
            })
            .collect();
        let changed = !walked.is_empty();
        for (path, mtime, bytes) in walked {
            cache.put(path, mtime, bytes);
        }
        let sizes = kegs
            .iter()
            .map(|versions| {
                versions.as_ref().map(|versions| {
                    versions
                        .iter()
                        .map(|(path, mtime)| cache.get(path, *mtime).unwrap_or(0))
                        .sum()
                })
            })
            .collect();
        if changed {
            cache.retain_under(&root, &kegs);
            cache.save();
        }
        sizes
    }

    /// Installed formulae and casks from the Cellar/Caskroom listing.
    ///
    /// `brew list --versions` is the fast path: it does not evaluate formula
    /// Ruby files, so it stays responsive even when one installed formula is
    /// broken. The detailed `brew info --installed` path is only a fallback
    /// for an empty listing.
    pub fn installed(&self) -> Result<BrewList, String> {
        let formulae = self.list_versions("--formula").unwrap_or_default();
        let casks = self.list_versions("--cask").unwrap_or_default();
        if formulae.is_empty() && casks.is_empty() {
            return self.installed_from_info();
        }
        Ok(BrewList {
            brew_version: self.version(),
            prefix: self.prefix.to_string_lossy().into_owned(),
            formulae,
            casks,
        })
    }

    fn installed_from_info(&self) -> Result<BrewList, String> {
        let info = self.run(&["info", "--json=v2", "--installed"], SHORT)?;
        let value: Value = serde_json::from_str(&info)
            .map_err(|error| format!("could not read `brew info`: {error}"))?;
        let outdated = self
            .run(&["outdated", "--json=v2"], SHORT)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or(Value::Null);
        let formula_outdated = outdated_map(outdated.get("formulae"));
        let cask_outdated = outdated_map(outdated.get("casks"));
        Ok(BrewList {
            brew_version: self.version(),
            prefix: self.prefix.to_string_lossy().into_owned(),
            formulae: parse_formulae(value.get("formulae"), &formula_outdated),
            casks: parse_casks(value.get("casks"), &cask_outdated),
        })
    }

    fn list_versions(&self, kind: &str) -> Result<Vec<BrewPackage>, String> {
        let output = self.run(&["list", kind, "--versions"], crate::timeouts::package_list(SHORT))?;
        let cask = kind == "--cask";
        let kind_name = if cask { "cask" } else { "formula" };
        let mut packages: Vec<BrewPackage> = output
            .lines()
            .filter_map(|line| {
                let mut parts = line.split_whitespace();
                let name = parts.next()?.to_string();
                let versions: Vec<String> = parts.map(str::to_string).collect();
                Some(BrewPackage {
                    name: name.clone(),
                    display_name: Some(name),
                    description: None,
                    version: versions.first().cloned(),
                    installed_versions: versions,
                    kind: kind_name.to_string(),
                    tap: None,
                    pinned: false,
                    outdated: false,
                    latest_version: None,
                    bytes: None,
                })
            })
            .collect();
        self.fill_sizes(&mut packages, cask);
        Ok(packages)
    }

    fn fill_sizes(&self, packages: &mut [BrewPackage], cask: bool) {
        let names: Vec<&str> = packages.iter().map(|package| package.name.as_str()).collect();
        let sizes = self.package_sizes(&names, cask);
        for (package, bytes) in packages.iter_mut().zip(sizes) {
            package.bytes = bytes;
        }
    }

    /// The expensive outdated query, kept separate from `installed` so the
    /// overview never pays for it. The Outdated screen asks for it explicitly.
    pub fn outdated(&self) -> Result<BrewList, String> {
        let text = self.run(&["outdated", "--json=v2"], SHORT)?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("could not read `brew outdated`: {error}"))?;
        let mut formulae = parse_outdated(value.get("formulae"), "formula");
        self.fill_sizes(&mut formulae, false);
        let mut casks = parse_outdated(value.get("casks"), "cask");
        self.fill_sizes(&mut casks, true);
        Ok(BrewList {
            brew_version: self.version(),
            prefix: self.prefix.to_string_lossy().into_owned(),
            formulae,
            casks,
        })
    }

    pub fn search(&self, query: &str) -> Result<BrewSearch, String> {
        let formulae = self.search_kind(query, false)?;
        let casks = self.search_kind(query, true)?;
        Ok(BrewSearch {
            query: query.to_string(),
            formulae,
            casks,
        })
    }

    fn search_kind(&self, query: &str, cask: bool) -> Result<Vec<BrewPackage>, String> {
        let mut arguments = vec!["search"];
        arguments.push(if cask { "--cask" } else { "--formula" });
        arguments.push(query);
        let text = self.run(&arguments, SHORT)?;
        Ok(parse_search_names(&text, if cask { "cask" } else { "formula" }))
    }

    pub fn info(&self, name: &str) -> Result<BrewInfo, String> {
        let text = self.run(&["info", "--json=v2", name], SHORT)?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("could not read `brew info`: {error}"))?;
        if let Some(item) = value.get("formulae").and_then(Value::as_array).and_then(|list| list.first()) {
            let items = Value::Array(vec![item.clone()]);
            let Some(mut package) = parse_formulae(Some(&items), &HashMap::new()).into_iter().next() else {
                return Err(format!("Homebrew returned no formula details for {name}."));
            };
            if package.bytes.is_none() {
                package.bytes = self.package_size(&package.name, false);
            }
            let required_by = item
                .get("required_by")
                .map(|value| match value {
                    Value::Array(names) => names.iter().filter_map(Value::as_str).map(str::to_string).collect(),
                    Value::Object(dependents) => dependents.keys().cloned().collect(),
                    _ => Vec::new(),
                })
                .unwrap_or_default();
            let installed_on_request = item
                .get("installed")
                .and_then(Value::as_array)
                .and_then(|list| list.first())
                .and_then(|entry| entry.get("installed_on_request"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return Ok(BrewInfo {
                package,
                homepage: item.get("homepage").and_then(Value::as_str).map(str::to_string),
                license: item.get("license").and_then(Value::as_str).map(str::to_string),
                caveats: item.get("caveats").and_then(Value::as_str).map(str::to_string),
                dependencies: string_list(item.get("dependencies")),
                required_by,
                artifacts: Vec::new(),
                installed_on_request,
            });
        }
        if let Some(item) = value.get("casks").and_then(Value::as_array).and_then(|list| list.first()) {
            let items = Value::Array(vec![item.clone()]);
            let Some(mut package) = parse_casks(Some(&items), &HashMap::new()).into_iter().next() else {
                return Err(format!("Homebrew returned no cask details for {name}."));
            };
            package.bytes = self.package_size(&package.name, true);
            return Ok(BrewInfo {
                package,
                homepage: item.get("homepage").and_then(Value::as_str).map(str::to_string),
                license: item.get("license").and_then(Value::as_str).map(str::to_string),
                caveats: item.get("caveats").and_then(Value::as_str).map(str::to_string),
                dependencies: Vec::new(),
                required_by: Vec::new(),
                artifacts: cask_artifacts(item.get("artifacts")),
                installed_on_request: false,
            });
        }
        Err(format!("No Homebrew package named {}.", name))
    }

    pub fn services(&self) -> Result<Vec<BrewService>, String> {
        if let Ok(text) = self.run(&["services", "list", "--json"], SHORT) {
            if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&text) {
                let services = items
                    .iter()
                    .filter_map(|item| {
                        let name = item.get("name")?.as_str()?.to_string();
                        Some(BrewService {
                            name,
                            status: item
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown")
                                .to_string(),
                            user: item.get("user").and_then(Value::as_str).map(str::to_string),
                            file: item.get("file").and_then(Value::as_str).map(str::to_string),
                        })
                    })
                    .collect();
                return Ok(services);
            }
        }
        let text = self.run(&["services", "list"], SHORT)?;
        Ok(parse_services_text(&text))
    }

    pub fn taps(&self) -> Result<Vec<BrewTap>, String> {
        let text = self.run(&["tap"], SHORT)?;
        Ok(text
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("==>"))
            .map(|name| {
                let (user, repo) = name.split_once('/').unwrap_or((name, "homebrew"));
                let repo = if repo.is_empty() { "homebrew" } else { repo };
                let path = self
                    .prefix
                    .join("Library/Taps")
                    .join(user)
                    .join(format!("homebrew-{}", repo));
                BrewTap {
                    name: name.to_string(),
                    path: Some(path.to_string_lossy().into_owned()),
                    formula_count: None,
                    cask_count: None,
                }
            })
            .collect())
    }

    fn action(
        &self,
        arguments: &[&str],
        apply: bool,
        timeout: Duration,
    ) -> Result<BrewAction, String> {
        let command = format!("brew {}", arguments.join(" "));
        if !apply {
            return Ok(BrewAction {
                apply: false,
                command,
                ok: true,
                output: String::new(),
            });
        }
        let output = self.run(arguments, timeout)?;
        Ok(BrewAction {
            apply: true,
            command,
            ok: true,
            output,
        })
    }

    pub fn install(&self, name: &str, cask: bool, apply: bool) -> Result<BrewAction, String> {
        let mut arguments = vec!["install"];
        arguments.push(if cask { "--cask" } else { "--formula" });
        arguments.push(name);
        self.action(&arguments, apply, LONG)
    }

    pub fn uninstall(
        &self,
        name: &str,
        cask: bool,
        zap: bool,
        apply: bool,
    ) -> Result<BrewAction, String> {
        let mut arguments = vec!["uninstall"];
        arguments.push(if cask { "--cask" } else { "--formula" });
        if cask && zap {
            arguments.push("--zap");
        }
        arguments.push(name);
        self.action(&arguments, apply, LONG)
    }

    pub fn upgrade(&self, name: &str, cask: bool, apply: bool) -> Result<BrewAction, String> {
        let mut arguments = vec!["upgrade"];
        arguments.push(if cask { "--cask" } else { "--formula" });
        arguments.push(name);
        self.action(&arguments, apply, LONG)
    }

    pub fn upgrade_all(&self, apply: bool) -> Result<BrewAction, String> {
        self.action(&["upgrade"], apply, LONG)
    }

    pub fn start_service(&self, name: &str, apply: bool) -> Result<BrewAction, String> {
        self.action(&["services", "start", name], apply, MAINTENANCE)
    }

    pub fn stop_service(&self, name: &str, apply: bool) -> Result<BrewAction, String> {
        self.action(&["services", "stop", name], apply, MAINTENANCE)
    }

    pub fn add_tap(&self, name: &str, apply: bool) -> Result<BrewAction, String> {
        self.action(&["tap", name], apply, MAINTENANCE)
    }

    pub fn remove_tap(&self, name: &str, apply: bool) -> Result<BrewAction, String> {
        self.action(&["untap", name], apply, MAINTENANCE)
    }

    pub fn cleanup(&self, apply: bool) -> Result<BrewAction, String> {
        self.action(&["cleanup", "--prune=all"], apply, crate::timeouts::package_cleanup(MAINTENANCE))
    }

    pub fn update(&self, apply: bool) -> Result<BrewAction, String> {
        self.action(&["update"], apply, MAINTENANCE)
    }

    pub fn doctor(&self) -> Result<BrewAction, String> {
        self.action(&["doctor"], true, MAINTENANCE)
    }
}

fn outdated_map(items: Option<&Value>) -> HashMap<String, OutdatedInfo> {
    let mut map = HashMap::new();
    for item in items.and_then(Value::as_array).into_iter().flatten() {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        map.insert(
            name.to_string(),
            OutdatedInfo {
                current: item
                    .get("current_version")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            },
        );
    }
    map
}

fn installed_versions(item: &Value) -> Vec<String> {
    match item.get("installed") {
        Some(Value::String(version)) => vec![version.clone()],
        Some(Value::Array(versions)) => versions
            .iter()
            .filter_map(|value| {
                value
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| value.get("version").and_then(Value::as_str).map(str::to_string))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_formulae(
    items: Option<&Value>,
    outdated: &HashMap<String, OutdatedInfo>,
) -> Vec<BrewPackage> {
    items
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            let installed = installed_versions(item);
            let stable = item
                .get("versions")
                .and_then(|versions| versions.get("stable"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let info = outdated.get(&name);
            Some(BrewPackage {
                display_name: Some(name.clone()),
                name,
                description: item.get("desc").and_then(Value::as_str).map(str::to_string),
                version: installed.first().cloned().or(stable),
                installed_versions: installed,
                kind: "formula".to_string(),
                tap: item.get("tap").and_then(Value::as_str).map(str::to_string),
                pinned: item.get("pinned").and_then(Value::as_bool).unwrap_or(false),
                outdated: info.is_some(),
                latest_version: info.map(|info| info.current.clone()),
                bytes: installed_size(item),
            })
        })
        .collect()
}

fn parse_casks(
    items: Option<&Value>,
    outdated: &HashMap<String, OutdatedInfo>,
) -> Vec<BrewPackage> {
    items
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item
                .get("token")
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| item.get("name").and_then(Value::as_str).map(str::to_string))?;
            let display = item
                .get("name")
                .and_then(Value::as_array)
                .and_then(|names| names.iter().filter_map(Value::as_str).next())
                .map(str::to_string)
                .or_else(|| Some(name.clone()));
            let installed = installed_versions(item);
            let info = outdated.get(&name);
            Some(BrewPackage {
                display_name: display,
                name,
                description: item.get("desc").and_then(Value::as_str).map(str::to_string),
                version: installed
                    .first()
                    .cloned()
                    .or_else(|| item.get("version").and_then(Value::as_str).map(str::to_string)),
                installed_versions: installed,
                kind: "cask".to_string(),
                tap: item.get("tap").and_then(Value::as_str).map(str::to_string),
                pinned: false,
                outdated: info.is_some(),
                latest_version: info.map(|info| info.current.clone()),
                bytes: None,
            })
        })
        .collect()
}

fn parse_outdated(items: Option<&Value>, kind: &str) -> Vec<BrewPackage> {
    items
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            let installed: Vec<String> = item
                .get("installed_versions")
                .and_then(Value::as_array)
                .map(|versions| {
                    versions
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            Some(BrewPackage {
                name: name.clone(),
                display_name: Some(name),
                description: None,
                version: installed.first().cloned(),
                installed_versions: installed,
                kind: kind.to_string(),
                tap: None,
                pinned: false,
                outdated: true,
                latest_version: item
                    .get("current_version")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                bytes: None,
            })
        })
        .collect()
}

fn parse_search_names(text: &str, kind: &str) -> Vec<BrewPackage> {
    text.lines()
        .map(str::trim)
        .filter(|line| {
            !line.is_empty()
                && !line.starts_with("==>")
                && !line.starts_with("No ")
                && !line.starts_with("Error")
        })
        .flat_map(str::split_whitespace)
        .filter(|name| !name.is_empty())
        .map(|name| BrewPackage {
            name: name.to_string(),
            display_name: None,
            description: None,
            version: None,
            installed_versions: Vec::new(),
            kind: kind.to_string(),
            tap: None,
            pinned: false,
            outdated: false,
            latest_version: None,
            bytes: None,
        })
        .collect()
}

fn parse_services_text(text: &str) -> Vec<BrewService> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 2 {
                return None;
            }
            Some(BrewService {
                name: parts[0].to_string(),
                status: parts[1].to_string(),
                user: parts.get(2).map(|value| value.to_string()),
                file: parts.get(3).map(|value| value.to_string()),
            })
        })
        .collect()
}

fn string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// The cask in `caskroom` with a link to `app_path`. See [`Brew::cask_for_app`].
fn cask_in(caskroom: &Path, app_path: &str) -> Option<String> {
    let wanted = crate::safety::resolve(app_path);
    let wanted_name = Path::new(&wanted).file_name()?.to_os_string();
    let room = std::fs::canonicalize(caskroom).ok()?;
    for cask in std::fs::read_dir(&room).ok()?.flatten() {
        let token = cask.file_name().to_string_lossy().into_owned();
        let folder = cask.path();
        if token.starts_with('.') || !folder.join(".metadata/INSTALL_RECEIPT.json").is_file() {
            continue;
        }
        let Ok(versions) = std::fs::read_dir(&folder) else { continue };
        for version in versions.flatten() {
            if version.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let link = version.path().join(&wanted_name);
            let Ok(target) = std::fs::read_link(&link) else { continue };
            let target = if target.is_absolute() { target } else { version.path().join(target) };
            if crate::safety::standardized(&target.to_string_lossy()) == wanted || crate::safety::resolve(&target.to_string_lossy()) == wanted {
                return Some(token);
            }
        }
    }
    None
}

fn cask_artifacts(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|artifact| match artifact {
            Value::String(text) => Some(text.clone()),
            Value::Object(fields) => fields.values().next().and_then(|value| match value {
                Value::String(text) => Some(text.clone()),
                Value::Array(items) => items.first().and_then(Value::as_str).map(str::to_string),
                _ => None,
            }),
            _ => None,
        })
        .collect()
}

fn installed_size(item: &Value) -> Option<u64> {
    item.get("installed")
        .and_then(Value::as_array)
        .and_then(|entries| entries.first())
        .and_then(|entry| entry.get("installed_size"))
        .and_then(Value::as_u64)
}

fn directory_size(path: &Path) -> std::io::Result<u64> {
    let metadata = std::fs::symlink_metadata(path)?;
    if metadata.file_type().is_symlink() {
        return Ok(0);
    }
    if metadata.is_file() {
        return Ok(metadata.len());
    }
    let mut total = 0u64;
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        total = total.saturating_add(directory_size(&entry.path()).unwrap_or(0));
    }
    Ok(total)
}

/// Version folders inside a keg (`Cellar/<name>/<version>`) with their
/// modification times; `None` when the package folder does not exist.
fn version_folders(keg: &Path) -> Option<Vec<(String, i64)>> {
    let entries = std::fs::read_dir(keg).ok()?;
    let mut versions = Vec::new();
    for entry in entries.flatten() {
        let Ok(metadata) = std::fs::symlink_metadata(entry.path()) else { continue };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(-1);
        versions.push((entry.path().to_string_lossy().into_owned(), mtime));
    }
    Some(versions)
}

/// Persistent `keg path -> (mtime, bytes)` map for Homebrew package sizes.
#[derive(Default, Serialize, Deserialize)]
struct SizeCache {
    entries: HashMap<String, (i64, u64)>,
}

impl SizeCache {
    fn path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
        Some(PathBuf::from(home).join("Library/Caches/maclean/brew-sizes.json"))
    }

    fn load() -> SizeCache {
        Self::path()
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default()
    }

    fn get(&self, path: &str, mtime: i64) -> Option<u64> {
        match self.entries.get(path) {
            Some((cached, bytes)) if *cached == mtime && mtime >= 0 => Some(*bytes),
            _ => None,
        }
    }

    fn put(&mut self, path: String, mtime: i64, bytes: u64) {
        self.entries.insert(path, (mtime, bytes));
    }

    /// Drops entries for versions that are gone from the packages just listed.
    fn retain_under(&mut self, root: &Path, kegs: &[Option<Vec<(String, i64)>>]) {
        let live: std::collections::HashSet<&str> = kegs
            .iter()
            .flatten()
            .flatten()
            .map(|(path, _)| path.as_str())
            .collect();
        let listed_packages: std::collections::HashSet<PathBuf> = live
            .iter()
            .filter_map(|path| Path::new(path).parent().map(Path::to_path_buf))
            .collect();
        self.entries.retain(|path, _| {
            let path_ref = Path::new(path);
            if !path_ref.starts_with(root) {
                return true;
            }
            let in_listed_package = path_ref
                .parent()
                .map(|parent| listed_packages.contains(parent))
                .unwrap_or(false);
            !in_listed_package || live.contains(path.as_str())
        });
    }

    fn save(&self) {
        let Some(path) = Self::path() else { return };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let Ok(data) = serde_json::to_vec(self) else { return };
        let temporary = path.with_extension(format!("json.{}", std::process::id()));
        if std::fs::write(&temporary, data).is_ok() && std::fs::rename(&temporary, &path).is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
    }
}

#[cfg(test)]
mod tests {

    /// An app is a cask's only through that cask's link in the Caskroom,
    /// and only when the cask has an install receipt.
    #[test]
    fn the_owning_cask_is_found_by_its_link_and_receipt() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let app = root.join("Applications/Probe.app");
        std::fs::create_dir_all(&app).unwrap();
        let room = root.join("Caskroom");
        std::fs::create_dir_all(room.join("probe/1.0")).unwrap();
        std::fs::create_dir_all(room.join("probe/.metadata")).unwrap();
        std::os::unix::fs::symlink(&app, room.join("probe/1.0/Probe.app")).unwrap();
        let app_text = app.to_string_lossy().into_owned();
        assert_eq!(cask_in(&room, &app_text), None, "no receipt yet");
        std::fs::write(room.join("probe/.metadata/INSTALL_RECEIPT.json"), "{}").unwrap();
        assert_eq!(cask_in(&room, &app_text).as_deref(), Some("probe"));
        let other = root.join("Applications/Other.app");
        std::fs::create_dir_all(&other).unwrap();
        assert_eq!(cask_in(&room, &other.to_string_lossy()), None);
        // A look-alike Caskroom somewhere else is not this Homebrew's.
        assert_eq!(cask_in(&root.join("Elsewhere"), &app_text), None);
    }
    use super::*;

    #[test]
    fn size_cache_reuses_unchanged_kegs_and_drops_removed_versions() {
        let root = tempfile::tempdir().unwrap();
        let cellar = root.path().join("Cellar");
        let keg = cellar.join("wget");
        std::fs::create_dir_all(keg.join("1.0/bin")).unwrap();
        std::fs::write(keg.join("1.0/bin/wget"), vec![0u8; 300]).unwrap();
        std::fs::create_dir_all(keg.join("1.1")).unwrap();
        std::fs::write(keg.join("1.1/README"), vec![0u8; 20]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(keg.join("1.1"), keg.join("latest")).unwrap();

        let mut versions = version_folders(&keg).unwrap();
        versions.sort();
        assert_eq!(versions.len(), 2, "symlinked version aliases are not counted twice");
        assert!(version_folders(&cellar.join("missing")).is_none());
        assert_eq!(directory_size(Path::new(&versions[0].0)).unwrap(), 300);

        let mut cache = SizeCache::default();
        let (path, mtime) = versions[0].clone();
        cache.put(path.clone(), mtime, 300);
        assert_eq!(cache.get(&path, mtime), Some(300));
        assert_eq!(cache.get(&path, mtime + 1), None, "a changed folder is walked again");
        cache.put("/elsewhere/kept".into(), 1, 9);

        let only_new = vec![Some(vec![versions[1].clone()])];
        cache.retain_under(&cellar, &only_new);
        assert_eq!(cache.get(&path, mtime), None, "a removed version is forgotten");
        assert_eq!(cache.get("/elsewhere/kept", 1), Some(9), "other roots are untouched");
    }

    #[test]
    fn reads_formulae_and_casks_with_outdated_versions() {
        let value: Value = serde_json::from_str(
            r#"{
                "formulae":[
                    {"name":"wget","desc":"Internet file retriever","versions":{"stable":"1.21.4"},
                     "installed":[{"version":"1.21.3"}],"pinned":false,"tap":"homebrew/core"},
                    {"name":"jq","desc":"JSON processor","versions":{"stable":"1.7.1"},
                     "installed":[{"version":"1.7.1"}],"pinned":true,"tap":"homebrew/core"}
                ],
                "casks":[
                    {"token":"firefox","name":["Mozilla Firefox"],"desc":"Web browser",
                     "version":"140.0","installed":"139.0","tap":"homebrew/cask"}
                ]
            }"#,
        )
        .unwrap();
        let mut outdated = HashMap::new();
        outdated.insert(
            "wget".to_string(),
            OutdatedInfo {
                current: "1.21.4".to_string(),
            },
        );
        outdated.insert(
            "firefox".to_string(),
            OutdatedInfo {
                current: "140.0".to_string(),
            },
        );
        let formulae = parse_formulae(value.get("formulae"), &outdated);
        assert_eq!(formulae.len(), 2);
        assert_eq!(formulae[0].name, "wget");
        assert_eq!(formulae[0].version.as_deref(), Some("1.21.3"));
        assert_eq!(formulae[0].latest_version.as_deref(), Some("1.21.4"));
        assert!(formulae[0].outdated);
        assert!(!formulae[1].outdated);
        assert!(formulae[1].pinned);

        let casks = parse_casks(value.get("casks"), &outdated);
        assert_eq!(casks.len(), 1);
        assert_eq!(casks[0].name, "firefox");
        assert_eq!(casks[0].display_name.as_deref(), Some("Mozilla Firefox"));
        assert!(casks[0].outdated);
    }

    #[test]
    fn outdated_output_is_parsed() {
        let value: Value = serde_json::from_str(
            r#"{
                "formulae":[{"name":"wget","installed_versions":["1.21.3"],"current_version":"1.21.4"}],
                "casks":[{"name":"firefox","installed_versions":["139.0"],"current_version":"140.0"}]
            }"#,
        )
        .unwrap();
        let formulae = parse_outdated(value.get("formulae"), "formula");
        assert_eq!(formulae.len(), 1);
        assert_eq!(formulae[0].name, "wget");
        assert_eq!(formulae[0].version.as_deref(), Some("1.21.3"));
        assert_eq!(formulae[0].latest_version.as_deref(), Some("1.21.4"));
        assert!(formulae[0].outdated);
        let casks = parse_outdated(value.get("casks"), "cask");
        assert_eq!(casks.len(), 1);
        assert_eq!(casks[0].kind, "cask");
    }

    #[test]
    fn search_output_ignores_section_and_empty_lines() {
        let names = parse_search_names(
            "==> Formulae\nwget\ncurl\n\n==> Casks\nfirefox\nNo formulae or casks found for nope\n",
            "formula",
        );
        assert_eq!(
            names.iter().map(|package| package.name.as_str()).collect::<Vec<_>>(),
            vec!["wget", "curl", "firefox"]
        );
    }

    #[test]
    fn services_text_is_read_after_the_header() {
        let services = parse_services_text(
            "Name Status User File\nredis started me ~/Library/LaunchAgents/homebrew.mxcl.redis.plist\n",
        );
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].name, "redis");
        assert_eq!(services[0].status, "started");
        assert_eq!(services[0].user.as_deref(), Some("me"));
    }
}
