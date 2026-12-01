//! PKG receipt manager: list the receipts registered with `pkgutil`, show the
//! files a receipt claims, and forget a receipt. Forgetting a receipt never
//! deletes the installed files; it only removes the package database entry.
use crate::process_runner::run;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(60);
const PKGUTIL: &str = "/usr/sbin/pkgutil";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgReceipt {
    pub id: String,
    pub version: Option<String>,
    pub volume: Option<String>,
    pub location: Option<String>,
    pub install_time: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgAction {
    pub apply: bool,
    pub command: String,
    pub ok: bool,
    pub output: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PkgFiles {
    pub files: Vec<String>,
    pub bytes: u64,
}

pub fn list() -> Result<Vec<PkgReceipt>, String> {
    let output = run_pkgutil(&["--pkgs"])?;
    let mut receipts = Vec::new();
    for id in output.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let info = run_pkgutil(&["--pkg-info", id])?;
        receipts.push(parse_info(id, &info));
    }
    receipts.sort_by(|a, b| a.id.to_lowercase().cmp(&b.id.to_lowercase()));
    Ok(receipts)
}

pub fn files(id: &str) -> Result<PkgFiles, String> {
    let info = run_pkgutil(&["--pkg-info", id])?;
    let receipt = parse_info(id, &info);
    let base = Path::new(receipt.volume.as_deref().unwrap_or("/"))
        .join(receipt.location.as_deref().unwrap_or("/").trim_start_matches('/'));
    let output = run_pkgutil(&["--files", id])?;
    let files: Vec<String> = output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    let bytes = files
        .iter()
        .filter_map(|file| std::fs::symlink_metadata(base.join(file)).ok())
        .map(|metadata| metadata.len())
        .sum();
    Ok(PkgFiles { files, bytes })
}

/// Where a receipt's files are on disk: its volume and install location
/// joined to each path `pkgutil --files` lists.
pub fn payload(id: &str) -> Result<Vec<std::path::PathBuf>, String> {
    let info = run_pkgutil(&["--pkg-info", id])?;
    let receipt = parse_info(id, &info);
    let base = Path::new(receipt.volume.as_deref().unwrap_or("/"))
        .join(receipt.location.as_deref().unwrap_or("/").trim_start_matches('/'));
    let output = run_pkgutil(&["--files", id])?;
    Ok(output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.split('/').any(|part| part == ".."))
        .map(|line| base.join(line))
        .collect())
}

pub fn forget(id: &str, apply: bool) -> Result<PkgAction, String> {
    let command = format!("pkgutil --forget {id}");
    if !apply {
        return Ok(PkgAction {
            apply: false,
            command,
            ok: true,
            output: String::new(),
        });
    }
    let output = run_pkgutil(&["--forget", id])?;
    Ok(PkgAction {
        apply: true,
        command,
        ok: true,
        output,
    })
}

fn run_pkgutil(arguments: &[&str]) -> Result<String, String> {
    let arguments: Vec<String> = arguments.iter().map(|argument| argument.to_string()).collect();
    let result = run(PKGUTIL, &arguments, TIMEOUT);
    if result.timed_out {
        return Err("pkgutil timed out".to_string());
    }
    if result.status != 0 {
        let message = result.stderr.trim();
        return Err(if message.is_empty() {
            format!("pkgutil exited with status {}", result.status)
        } else {
            message.to_string()
        });
    }
    Ok(result.stdout)
}

fn parse_info(id: &str, text: &str) -> PkgReceipt {
    let mut receipt = PkgReceipt {
        id: id.to_string(),
        version: None,
        volume: None,
        location: None,
        install_time: None,
    };
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if value.is_empty() {
            continue;
        }
        match key.trim() {
            "version" => receipt.version = Some(value.to_string()),
            "volume" => receipt.volume = Some(value.to_string()),
            "location" => receipt.location = Some(value.to_string()),
            "install-time" => receipt.install_time = Some(value.to_string()),
            _ => {}
        }
    }
    receipt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn package_info_is_parsed() {
        let text = "package-id: com.example.installer\nversion: 2.3.4\nvolume: /\nlocation: /Applications\ninstall-time: 1700000000\n";
        let receipt = parse_info("com.example.installer", text);
        assert_eq!(receipt.id, "com.example.installer");
        assert_eq!(receipt.version.as_deref(), Some("2.3.4"));
        assert_eq!(receipt.volume.as_deref(), Some("/"));
        assert_eq!(receipt.location.as_deref(), Some("/Applications"));
        assert_eq!(receipt.install_time.as_deref(), Some("1700000000"));
    }

    #[test]
    fn missing_fields_stay_empty() {
        let receipt = parse_info("com.example.empty", "package-id: com.example.empty\n");
        assert!(receipt.version.is_none());
        assert!(receipt.volume.is_none());
    }
}
