use crate::process_runner;
use crate::protection_scanner::{ProtectionFinding, Severity};
use serde::Serialize;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize)]
pub struct ClamAVSummary {
    #[serde(rename = "enginePath", skip_serializing_if = "Option::is_none")]
    pub engine_path: Option<String>,
    #[serde(rename = "databasePath", skip_serializing_if = "Option::is_none")]
    pub database_path: Option<String>,
    pub matches: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl ClamAVSummary {
    pub fn new(
        engine_path: Option<String>,
        database_path: Option<String>,
        matches: usize,
        note: Option<String>,
    ) -> ClamAVSummary {
        ClamAVSummary {
            engine_path,
            database_path,
            matches,
            note,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ClamAVRunResult {
    pub findings: Vec<ProtectionFinding>,
    pub summary: ClamAVSummary,
}

const ENGINE_CANDIDATES: [&str; 3] = [
    "/opt/homebrew/bin/clamscan",
    "/usr/local/bin/clamscan",
    "/usr/bin/clamscan",
];

fn is_executable(path: &str) -> bool {
    fs::metadata(path)
        .map(|metadata| {
            metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
        })
        .unwrap_or(false)
}

pub fn run(paths: &[PathBuf], database: Option<&Path>, max_file_size: i64) -> ClamAVRunResult {
    if paths.is_empty() {
        return ClamAVRunResult {
            findings: Vec::new(),
            summary: ClamAVSummary::new(
                None,
                database.map(|path| path.to_string_lossy().into_owned()),
                0,
                Some("No scan paths provided; pass --path with --clamav.".to_string()),
            ),
        };
    }

    let Some(engine) = ENGINE_CANDIDATES.iter().find(|path| is_executable(path)) else {
        return ClamAVRunResult {
            findings: Vec::new(),
            summary: ClamAVSummary::new(
                None,
                database.map(|path| path.to_string_lossy().into_owned()),
                0,
                Some(
                    "clamscan not found. Install ClamAV with `brew install clamav` and run `freshclam`."
                        .to_string(),
                ),
            ),
        };
    };

    if let Some(database) = database {
        if !database.exists() {
            return ClamAVRunResult {
                findings: Vec::new(),
                summary: ClamAVSummary::new(
                    Some(engine.to_string()),
                    Some(database.to_string_lossy().into_owned()),
                    0,
                    Some("ClamAV database path does not exist.".to_string()),
                ),
            };
        }
    }

    let mut arguments = vec![
        "-r".to_string(),
        "--infected".to_string(),
        "--no-summary".to_string(),
        format!("--max-filesize={}", max_file_size),
    ];
    if let Some(database) = database {
        arguments.push("-d".to_string());
        arguments.push(database.to_string_lossy().into_owned());
    }
    arguments.extend(
        paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned()),
    );

    let result = process_runner::run(engine, &arguments, Duration::from_secs(600));
    let findings = parse(&result.stdout, engine);

    let mut note = None;
    if result.status == 2 {
        let error = result.stderr.trim().to_string();
        note = Some(if error.is_empty() {
            "clamscan failed (exit 2).".to_string()
        } else {
            error[..error.len().min(500)].to_string()
        });
    } else if result.status == 1 && findings.is_empty() {
        note = Some("clamscan reported an infection but the output could not be parsed.".to_string());
    }

    ClamAVRunResult {
        findings: findings.clone(),
        summary: ClamAVSummary::new(
            Some(engine.to_string()),
            database.map(|path| path.to_string_lossy().into_owned()),
            findings.len(),
            note,
        ),
    }
}

pub fn parse(output: &str, engine: &str) -> Vec<ProtectionFinding> {
    let mut findings = Vec::new();
    let mut seen = std::collections::HashSet::new();

    for raw_line in output.split('\n') {
        let line = raw_line.trim();
        if !line.ends_with("FOUND") {
            continue;
        }
        let Some(separator) = line.rfind(": ") else {
            continue;
        };
        let path = &line[..separator];
        let mut signature = &line[separator + 2..];
        if let Some(stripped) = signature.strip_suffix(" FOUND") {
            signature = stripped;
        }
        if path.is_empty() || signature.is_empty() {
            continue;
        }
        if !seen.insert(format!("{}\u{0}{}", path, signature)) {
            continue;
        }
        findings.push(ProtectionFinding::new(
            path.to_string(),
            "clamav",
            format!("ClamAV detection: {}", signature),
            format!("engine: {}", engine),
            Severity::High,
            false,
        ));
        if findings.len() >= 1000 {
            break;
        }
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_detection_lines() {
        let output = "/tmp/evil.bin: Osx.Trojan.Test FOUND\n/tmp/clean.bin: OK\n/tmp/other.bin: Unix.Malware.Example-1 FOUND";
        let findings = parse(output, "/usr/bin/clamscan");
        assert_eq!(findings.len(), 2);
        assert_eq!(findings[0].path, "/tmp/evil.bin");
        assert!(findings[0].title.contains("Osx.Trojan.Test"));
        assert_eq!(findings[0].severity, Severity::High);
        assert_eq!(findings[1].path, "/tmp/other.bin");
    }

    #[test]
    fn no_paths_produces_note() {
        let result = run(&[], None, 1024);
        assert!(result.findings.is_empty());
        assert!(result.summary.note.is_some());
    }
}
