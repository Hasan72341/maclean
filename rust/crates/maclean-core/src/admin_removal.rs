use crate::process_runner;
use crate::process_runner::ProcessResult;
use crate::rule_book::RuleBook;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// A retry with administrator rights may succeed.
    Elevate,
    /// MacLean refuses this path on purpose; the reason says why.
    Refused(String),
    /// Already gone (removed by something else).
    Gone,
    /// Not a file path (a process, a service name…).
    NotAPath,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ItemResult {
    pub path: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub results: Vec<ItemResult>,
    pub cancelled: bool,
    pub error: Option<String>,
}

impl Outcome {
    pub fn removed(&self) -> Vec<&str> {
        self.results
            .iter()
            .filter(|result| result.ok)
            .map(|result| result.path.as_str())
            .collect()
    }

    pub fn failed(&self) -> Vec<&ItemResult> {
        self.results.iter().filter(|result| !result.ok).collect()
    }
}

/// System locations root may never touch from MacLean (SIP-protected or vital).
const SYSTEM_DENIED: [&str; 11] = [
    "/System",
    "/bin",
    "/sbin",
    "/usr",
    "/private/var/db",
    "/private/etc",
    "/etc",
    "/dev",
    "/cores",
    "/Volumes",
    "/private/var/vm",
];

/// …except these subtrees.
const SYSTEM_ALLOWED: [&str; 3] = [
    "/usr/local",
    "/private/var/db/receipts",
    "/private/var/folders",
];

/// Folders that must never be removed themselves (their contents may be).
const KEEP_FOLDERS: [&str; 21] = [
    "/",
    "/Applications",
    "/Library",
    "/Users",
    "/private",
    "/private/var",
    "/private/tmp",
    "/tmp",
    "/var",
    "/Library/Application Support",
    "/Library/Caches",
    "/Library/Preferences",
    "/Library/Logs",
    "/Library/LaunchAgents",
    "/Library/LaunchDaemons",
    "/Library/PrivilegedHelperTools",
    "/Library/Extensions",
    "/usr/local",
    "/usr/local/bin",
    "/usr/local/lib",
    "/private/var/folders",
];

/// Reasons that mean MacLean's own safety rules refused the item.
const POLICY_MARKERS: [&str; 7] = [
    "refused:",
    "refusing",
    "outside the locations",
    "not a known",
    "quit it first",
    "outside the quarantine",
    "is running",
];

pub fn verdict(path: &str, reason: &str, home: &str) -> Verdict {
    if !path.starts_with('/') {
        return Verdict::NotAPath;
    }
    let lower_reason = reason.to_lowercase();
    if let Some(marker) = POLICY_MARKERS
        .iter()
        .find(|marker| lower_reason.contains(*marker))
    {
        return Verdict::Refused(if *marker == "quit it first" || *marker == "is running" {
            "the app is running — quit it first".to_string()
        } else {
            "refused by MacLean's safety rules".to_string()
        });
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return Verdict::Gone,
    };
    let mode = metadata.mode();
    if (mode & libc::S_IFMT as u32) == libc::S_IFLNK as u32 {
        return Verdict::Refused("symbolic link".to_string());
    }
    let clean = crate::safety::standardized(path);
    if clean.contains("/../") {
        return Verdict::Refused("unusual path".to_string());
    }
    let resolved = if clean.starts_with("/var/") || clean.starts_with("/tmp/") {
        format!("/private{}", clean)
    } else {
        clean
    };
    if KEEP_FOLDERS.contains(&resolved.as_str()) {
        return Verdict::Refused("a system folder".to_string());
    }
    if SYSTEM_DENIED
        .iter()
        .any(|denied| resolved == *denied || resolved.starts_with(&format!("{}/", denied)))
        && !SYSTEM_ALLOWED
            .iter()
            .any(|allowed| resolved == *allowed || resolved.starts_with(&format!("{}/", allowed)))
    {
        return Verdict::Refused("protected by macOS".to_string());
    }
    if resolved == "/Users"
        || (resolved.starts_with("/Users/")
            && resolved.split('/').filter(|part| !part.is_empty()).count() <= 2)
    {
        return Verdict::Refused("a home folder".to_string());
    }
    if resolved.starts_with(&format!("{}/", home)) || resolved == home {
        let relative = if resolved == home {
            String::new()
        } else {
            resolved[home.len() + 1..].to_string()
        };
        let lower = relative.to_lowercase();
        if RuleBook::PROTECTED_EXACT
            .iter()
            .any(|exact| exact.to_lowercase() == lower)
        {
            return Verdict::Refused("a protected folder in your home".to_string());
        }
        if RuleBook::PROTECTED_PREFIXES.iter().any(|prefix| {
            let prefix = prefix.to_lowercase();
            lower == prefix || lower.starts_with(&format!("{}/", prefix))
        }) && !lower.starts_with("library/preferences/")
        {
            return Verdict::Refused("protected personal data".to_string());
        }
    }
    Verdict::Elevate
}

const SCRIPT: &str = r#"#!/bin/bash
LIST="$1"; TRASH="$2"; OWNER="$3"; STAMP="$(date +%s)"
while IFS= read -r -d '' p; do
  if [ ! -e "$p" ] && [ ! -L "$p" ]; then printf 'OK\t%s\talready gone\n' "$p"; continue; fi
  if [ -L "$p" ]; then printf 'FAIL\t%s\tsymbolic link\n' "$p"; continue; fi
  case "$p" in
    /Library/LaunchDaemons/*.plist) launchctl bootout system "$p" >/dev/null 2>&1 ;;
    /Library/LaunchAgents/*.plist) launchctl bootout "gui/${OWNER%%:*}" "$p" >/dev/null 2>&1 ;;
  esac
  chflags -R nouchg "$p" 2>/dev/null
  dest="$TRASH/$(basename "$p")"
  [ -e "$dest" ] && dest="$TRASH/$STAMP-$(basename "$p")"
  if err=$(mv "$p" "$dest" 2>&1); then
    chown -R "$OWNER" "$dest" 2>/dev/null
    printf 'OK\t%s\tmoved to Trash\n' "$p"
  elif err2=$(rm -rf "$p" 2>&1) && [ ! -e "$p" ]; then
    printf 'OK\t%s\tdeleted\n' "$p"
  else
    msg="${err2:-$err}"; msg="${msg##*: }"
    printf 'FAIL\t%s\t%s\n' "$p" "$(printf '%s' "$msg" | tr '\n\t' '  ')"
  fi
done < "$LIST"
"#;

fn unique_work_directory() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("maclean-admin-{}-{}", std::process::id(), nanos))
}

/// Runs the removal, as the user or behind the macOS administrator prompt.
/// `owner` is the invoking user's `uid:gid`, so an already-root engine still
/// moves items into that user's Trash and hands them back owned by them.
pub fn run(paths: &[String], elevated: bool, home: &str, owner: &str) -> Outcome {
    let work = unique_work_directory();
    if fs::create_dir_all(&work).is_err() {
        return Outcome {
            results: Vec::new(),
            cancelled: false,
            error: Some(format!("could not create {}", work.to_string_lossy())),
        };
    }
    let _ = fs::set_permissions(&work, fs::Permissions::from_mode(0o700));

    let list = work.join("paths");
    let script_url = work.join("remove.sh");

    let mut data: Vec<u8> = Vec::new();
    for path in paths {
        data.extend_from_slice(path.as_bytes());
        data.push(0);
    }

    let writable = fs::write(&list, &data).is_ok()
        && fs::write(&script_url, SCRIPT).is_ok()
        && fs::set_permissions(&script_url, fs::Permissions::from_mode(0o700)).is_ok();
    if !writable {
        let _ = fs::remove_dir_all(&work);
        return Outcome {
            results: Vec::new(),
            cancelled: false,
            error: Some(format!("could not write {}", work.to_string_lossy())),
        };
    }

    let trash = format!("{}/.Trash", home);
    let owner = owner.to_string();
    let command = [
        "/bin/bash".to_string(),
        script_url.to_string_lossy().into_owned(),
        list.to_string_lossy().into_owned(),
        trash,
        owner,
    ]
    .iter()
    .map(|value| quote(value))
    .collect::<Vec<String>>()
    .join(" ");

    let result: ProcessResult = if elevated {
        let escaped = command.replace('\\', "\\\\").replace('"', "\\\"");
        process_runner::run(
            "/usr/bin/osascript",
            &[
                "-e".to_string(),
                format!(
                    "do shell script \"{}\" with administrator privileges",
                    escaped
                ),
            ],
            Duration::from_secs(600),
        )
    } else {
        process_runner::run(
            "/bin/bash",
            &["-c".to_string(), command],
            Duration::from_secs(600),
        )
    };

    let _ = fs::remove_dir_all(&work);

    if result.status != 0 && result.stdout.is_empty() {
        let cancelled = result.stderr.contains("-128")
            || result.stderr.to_lowercase().contains("user canceled");
        return Outcome {
            results: Vec::new(),
            cancelled,
            error: if cancelled {
                None
            } else {
                Some(result.stderr.trim().to_string())
            },
        };
    }

    // osascript returns the script's output with \r line endings.
    let mut results = parse(&result.stdout);
    let reported: std::collections::HashSet<String> =
        results.iter().map(|entry| entry.path.clone()).collect();
    for path in paths {
        if !reported.contains(path) {
            results.push(ItemResult {
                path: path.clone(),
                ok: false,
                message: "no result reported".to_string(),
            });
        }
    }
    Outcome {
        results,
        cancelled: false,
        error: None,
    }
}

pub fn parse(output: &str) -> Vec<ItemResult> {
    output
        .replace('\r', "\n")
        .split('\n')
        .filter_map(|line| {
            let parts: Vec<&str> = line.splitn(3, '\t').collect();
            if parts.len() < 2 || (parts[0] != "OK" && parts[0] != "FAIL") {
                return None;
            }
            Some(ItemResult {
                path: parts[1].to_string(),
                ok: parts[0] == "OK",
                message: parts
                    .get(2)
                    .map(|value| value.to_string())
                    .unwrap_or_default(),
            })
        })
        .collect()
}

pub fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Commands a person can paste into Terminal to remove the items themselves.
pub fn terminal_commands(paths: &[String]) -> String {
    paths
        .iter()
        .map(|path| format!("sudo rm -rf {}", quote(path)))
        .collect::<Vec<String>>()
        .join("\n")
}

/// A plain-language hint for an error that even root could not overcome.
pub fn hint(message: &str, path: &str) -> Option<String> {
    let lower = message.to_lowercase();
    if lower.contains("operation not permitted") {
        if path.starts_with("/System")
            || path.starts_with("/usr/")
            || path.starts_with("/bin")
            || path.starts_with("/sbin")
        {
            return Some(
                "Protected by System Integrity Protection; macOS does not allow removing it."
                    .to_string(),
            );
        }
        return Some(
            "macOS privacy protection blocked it. Give MacLean Full Disk Access (System Settings › Privacy & Security), or quit the app that owns it, then try again."
                .to_string(),
        );
    }
    if lower.contains("resource busy") || lower.contains("in use") {
        return Some("The file is in use. Quit the app using it and try again.".to_string());
    }
    if lower.contains("read-only file system") {
        return Some(
            "It is on a read-only volume (for example the sealed system volume or a disk image)."
                .to_string(),
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osascript_output() {
        let results = parse("OK\t/tmp/a\tmoved to Trash\rFAIL\t/tmp/b\tsymbolic link\r");
        assert_eq!(results.len(), 2);
        assert!(results[0].ok);
        assert_eq!(results[0].message, "moved to Trash");
        assert!(!results[1].ok);
    }

    #[test]
    fn quotes_single_quotes() {
        assert_eq!(quote("a'b"), "'a'\\''b'");
    }

    #[test]
    fn refuses_system_folders() {
        assert_eq!(
            verdict("/System", "", "/Users/someone"),
            Verdict::Refused("protected by macOS".to_string())
        );
        assert_eq!(verdict("relative", "", "/Users/someone"), Verdict::NotAPath);
    }
}
