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
    ("HOMEBREW_COLOR", "0"),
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
        let output = self.run(&["list", kind, "--versions"], SHORT)?;
        let kind_name = if kind == "--cask" { "cask" } else { "formula" };
        Ok(output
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
                })
            })
            .collect())
    }

    /// The expensive outdated query, kept separate from `installed` so the
    /// overview never pays for it. The Outdated screen asks for it explicitly.
    pub fn outdated(&self) -> Result<BrewList, String> {
        let text = self.run(&["outdated", "--json=v2"], SHORT)?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| format!("could not read `brew outdated`: {error}"))?;
        Ok(BrewList {
            brew_version: self.version(),
            prefix: self.prefix.to_string_lossy().into_owned(),
            formulae: parse_outdated(value.get("formulae"), "formula"),
            casks: parse_outdated(value.get("casks"), "cask"),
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
            let Some(package) = parse_formulae(Some(&items), &HashMap::new()).into_iter().next() else {
                return Err(format!("Homebrew returned no formula details for {name}."));
            };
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
            let Some(package) = parse_casks(Some(&items), &HashMap::new()).into_iter().next() else {
                return Err(format!("Homebrew returned no cask details for {name}."));
            };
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
        self.action(&["cleanup", "--prune=all"], apply, MAINTENANCE)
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

#[cfg(test)]
mod tests {
    use super::*;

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
