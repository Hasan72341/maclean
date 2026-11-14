use crate::bundled_rules;
use crate::process_runner;
use crate::protection_scanner::{ProtectionFinding, Severity};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize)]
pub struct YaraSummary {
    #[serde(rename = "rulesPath", skip_serializing_if = "Option::is_none")]
    pub rules_path: Option<String>,
    #[serde(rename = "enginePath", skip_serializing_if = "Option::is_none")]
    pub engine_path: Option<String>,
    pub matches: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl YaraSummary {
    pub fn new(
        rules_path: Option<String>,
        engine_path: Option<String>,
        matches: usize,
        note: Option<String>,
    ) -> YaraSummary {
        YaraSummary {
            rules_path,
            engine_path,
            matches,
            note,
        }
    }
}

#[derive(Clone, Debug)]
pub struct YaraRunResult {
    pub findings: Vec<ProtectionFinding>,
    pub scanned_files: usize,
    pub summary: YaraSummary,
}

pub fn rule_files(path: &Path) -> Vec<PathBuf> {
    let Ok(metadata) = fs::metadata(path) else {
        return Vec::new();
    };
    if !metadata.is_dir() {
        let Some(extension) = bundled_rules::rule_file_extension(path) else {
            return Vec::new();
        };
        return if ["yar", "yara", "yarac", "yarc"].contains(&extension.as_str()) {
            vec![path.to_path_buf()]
        } else {
            Vec::new()
        };
    }

    let mut files = Vec::new();
    collect_rule_files(path, &mut files);
    files.sort_by(|lhs, rhs| lhs.to_string_lossy().cmp(&rhs.to_string_lossy()));
    files.truncate(1000);
    files
}

fn collect_rule_files(directory: &Path, files: &mut Vec<PathBuf>) {
    if files.len() >= 1000 {
        return;
    }
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            collect_rule_files(&path, files);
        } else if metadata.is_file() {
            let extension = bundled_rules::rule_file_extension(&path).unwrap_or_default();
            if extension == "yar" || extension == "yara" {
                files.push(path);
                if files.len() >= 1000 {
                    return;
                }
            }
        }
    }
}

pub fn run(rules: &Path, paths: &[PathBuf], max_file_size: i64) -> YaraRunResult {
    if !rules.exists() {
        return YaraRunResult {
            findings: Vec::new(),
            scanned_files: 0,
            summary: YaraSummary::new(
                Some(rules.to_string_lossy().into_owned()),
                None,
                0,
                Some("YARA rules file not found.".to_string()),
            ),
        };
    }

    let Some(engine) = bundled_rules::binary("yara") else {
        return YaraRunResult {
            findings: Vec::new(),
            scanned_files: 0,
            summary: YaraSummary::new(
                Some(rules.to_string_lossy().into_owned()),
                None,
                0,
                Some("yara binary not found.".to_string()),
            ),
        };
    };

    if paths.is_empty() {
        return YaraRunResult {
            findings: Vec::new(),
            scanned_files: 0,
            summary: YaraSummary::new(
                Some(rules.to_string_lossy().into_owned()),
                Some(engine),
                0,
                Some("No scan paths provided; pass --path with --yara-rules.".to_string()),
            ),
        };
    }

    let mut active_rule_files = rule_files(rules);
    if active_rule_files.is_empty() {
        return YaraRunResult {
            findings: Vec::new(),
            scanned_files: 0,
            summary: YaraSummary::new(
                Some(rules.to_string_lossy().into_owned()),
                Some(engine),
                0,
                Some("No .yar/.yara rule files found.".to_string()),
            ),
        };
    }

    let mut rule_arguments: Vec<String> = active_rule_files
        .iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect();
    let external_arguments = [
        "-d", "file_path=", "-d", "file_name=", "-d", "file_extension=", "-d", "filename=",
        "-d", "filepath=", "-d", "filetype=", "-d", "extension=", "-d", "owner=",
    ]
    .map(str::to_string);

    let mut compiled_rules: Option<PathBuf> = None;
    let mut compile_note: Option<String> = None;
    let mut skipped_count = 0usize;

    if let Some(compiler) = bundled_rules::binary("yarac") {
        for _ in 0..3 {
            let output = std::env::temp_dir().join(format!("maclean-yara-{}.yarc", crate::uuid::v4()));
            let mut arguments = external_arguments.to_vec();
            arguments.extend(active_rule_files.iter().map(|file| {
                file.to_string_lossy().into_owned()
            }));
            arguments.push(output.to_string_lossy().into_owned());
            let compile = process_runner::run(&compiler, &arguments, Duration::from_secs(180));
            if compile.status == 0 {
                let _ = fs::set_permissions(&output, fs::Permissions::from_mode(0o600));
                compiled_rules = Some(output);
                rule_arguments = vec![compiled_rules
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_default()];
                break;
            }

            let failed = failed_rule_files(&compile.stderr, &active_rule_files);
            if failed.is_empty() {
                let message = compile.stderr.trim().to_string();
                let mut note =
                    "yarac could not compile the rule set; scanning uncompiled files.".to_string();
                if !message.is_empty() {
                    note = format!("{} {}", note, &message[..message.len().min(300)]);
                }
                compile_note = Some(note);
                break;
            }
            let skipped: Vec<PathBuf> = active_rule_files
                .iter()
                .filter(|file| failed.contains(&file.to_string_lossy().into_owned()))
                .cloned()
                .collect();
            skipped_count += skipped.len();
            compile_note = Some(format!(
                "Skipped {} open-source rule file(s) with unsupported features.",
                skipped_count
            ));
            active_rule_files.retain(|file| !failed.contains(&file.to_string_lossy().into_owned()));
            rule_arguments = active_rule_files
                .iter()
                .map(|file| file.to_string_lossy().into_owned())
                .collect();
            if active_rule_files.is_empty() {
                break;
            }
        }
    }

    let cleanup = compiled_rules.clone();

    let result = (|| {
        if rule_arguments.is_empty() {
            return YaraRunResult {
                findings: Vec::new(),
                scanned_files: 0,
                summary: YaraSummary::new(
                    Some(rules.to_string_lossy().into_owned()),
                    Some(engine),
                    0,
                    Some(
                        compile_note
                            .clone()
                            .unwrap_or_else(|| {
                                "No compatible rules remained after compilation.".to_string()
                            }),
                    ),
                ),
            };
        }

        let mut candidates: Vec<PathBuf> = Vec::new();
        for root in paths {
            let remaining = 20_000usize.saturating_sub(candidates.len());
            candidates.extend(files_under(root, max_file_size, remaining));
            if candidates.len() >= 20_000 {
                break;
            }
        }

        if candidates.is_empty() {
            return YaraRunResult {
                findings: Vec::new(),
                scanned_files: 0,
                summary: YaraSummary::new(
                    Some(rules.to_string_lossy().into_owned()),
                    Some(engine),
                    0,
                    Some("No files under the size cap were found.".to_string()),
                ),
            };
        }

        if let Some(helper) = bundled_rules::binary("maclean-yara") {
            if uses_per_file_aliases(&active_rule_files) {
                if let Some(result) = scan_with_per_file_aliases(
                    &helper,
                    &active_rule_files,
                    &candidates,
                    max_file_size,
                    compile_note.clone(),
                ) {
                    return result;
                }
            }
        }

        let mut findings = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();

        for start in (0..candidates.len()).step_by(200) {
            let end = (start + 200).min(candidates.len());
            let chunk = &candidates[start..end];
            let mut arguments: Vec<String> = vec!["-w".to_string(), "-m".to_string()];
            arguments.extend(external_arguments.to_vec());
            if compiled_rules.is_some() {
                arguments.push("-C".to_string());
            }
            arguments.extend(rule_arguments.clone());
            arguments.extend(
                chunk
                    .iter()
                    .map(|file| file.to_string_lossy().into_owned()),
            );
            let run_result = process_runner::run(&engine, &arguments, Duration::from_secs(300));
            if run_result.status != 0 {
                continue;
            }

            for raw_line in run_result.stdout.split('\n') {
                let Some((rule, metadata, path)) = parse_match_line(raw_line) else {
                    continue;
                };
                if !seen.insert(format!("{}\u{0}{}", rule, path)) {
                    continue;
                }
                let detail = if metadata.is_empty() {
                    format!("rules: {}", rules.to_string_lossy())
                } else {
                    format!("{} — rules: {}", metadata, rules.to_string_lossy())
                };
                findings.push(ProtectionFinding::new(
                    path,
                    "yara",
                    format!("YARA rule matched: {}", rule),
                    detail,
                    Severity::High,
                    false,
                ));
                if findings.len() >= 500 {
                    break;
                }
            }
            if findings.len() >= 500 {
                break;
            }
        }

        YaraRunResult {
            findings: findings.clone(),
            scanned_files: candidates.len(),
            summary: YaraSummary::new(
                Some(rules.to_string_lossy().into_owned()),
                Some(engine.clone()),
                findings.len(),
                compile_note.clone(),
            ),
        }
    })();

    if let Some(path) = cleanup {
        let _ = fs::remove_file(path);
    }
    result
}

pub fn failed_rule_files(stderr: &str, candidates: &[PathBuf]) -> HashSet<String> {
    let mut failed = HashSet::new();
    for line in stderr.split('\n') {
        for candidate in candidates {
            let path = candidate.to_string_lossy();
            let name = candidate
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .unwrap_or_default();
            if line.contains(path.as_ref()) || (!name.is_empty() && line.contains(&name)) {
                failed.insert(path.into_owned());
            }
        }
    }
    failed
}

fn uses_per_file_aliases(files: &[PathBuf]) -> bool {
    let aliases = ["filename", "filepath", "filetype", "extension"];
    for file in files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        if aliases.iter().any(|alias| text.contains(alias)) {
            return true;
        }
    }
    false
}

fn scan_with_per_file_aliases(
    helper: &str,
    rules: &[PathBuf],
    candidates: &[PathBuf],
    max_file_size: i64,
    note: Option<String>,
) -> Option<YaraRunResult> {
    let directory =
        std::env::temp_dir().join(format!("maclean-yara-alias-{}", crate::uuid::v4()));
    fs::create_dir_all(&directory).ok()?;

    let outcome = (|| {
        let combined = directory.join("combined.yar");
        let mut text = String::new();
        for file in rules {
            let contents = fs::read_to_string(file).ok()?;
            text.push_str(&contents);
            text.push('\n');
        }
        if text.is_empty() {
            return None;
        }
        fs::write(&combined, text).ok()?;

        let list = directory.join("files.list");
        let mut data = Vec::new();
        for file in candidates {
            data.extend_from_slice(file.to_string_lossy().as_bytes());
            data.push(0);
        }
        fs::write(&list, data).ok()?;

        let result = process_runner::run(
            helper,
            &[
                combined.to_string_lossy().into_owned(),
                list.to_string_lossy().into_owned(),
                max_file_size.to_string(),
            ],
            Duration::from_secs(300),
        );
        if result.status != 0 {
            return None;
        }

        let mut findings = Vec::new();
        let mut seen = HashSet::new();
        for record in result.stdout.split('\0') {
            let Some((rule, path)) = record.split_once('\t') else {
                continue;
            };
            if !seen.insert(format!("{}\u{0}{}", rule, path)) {
                continue;
            }
            findings.push(ProtectionFinding::new(
                path.to_string(),
                "yara",
                format!("YARA rule matched: {}", rule),
                format!(
                    "rules: {}",
                    rules
                        .first()
                        .and_then(|file| file.parent())
                        .map(|path| path.to_string_lossy().into_owned())
                        .unwrap_or_default()
                ),
                Severity::High,
                false,
            ));
            if findings.len() >= 500 {
                break;
            }
        }

        Some(YaraRunResult {
            findings: findings.clone(),
            scanned_files: candidates.len(),
            summary: YaraSummary::new(
                rules
                    .first()
                    .and_then(|file| file.parent())
                    .map(|path| path.to_string_lossy().into_owned()),
                Some(helper.to_string()),
                findings.len(),
                Some(
                    note.unwrap_or_else(|| {
                        "Scanned with per-file filename/filepath/filetype/extension aliases."
                            .to_string()
                    }),
                ),
            ),
        })
    })();

    let _ = fs::remove_dir_all(&directory);
    outcome
}

pub fn parse_match_line(raw_line: &str) -> Option<(String, String, String)> {
    let line = raw_line.trim();
    let separator = line
        .char_indices()
        .find(|(_, ch)| *ch == '\t' || *ch == ' ')?;
    let rule = line[..separator.0].to_string();
    let mut rest = line[separator.0 + separator.1.len_utf8()..].trim().to_string();
    let mut metadata = String::new();

    if rest.starts_with('[') {
        if let Some(close) = rest.find(']') {
            metadata = rest[1..close].to_string();
            rest = rest[close + 1..].trim().to_string();
        }
    }
    if rule.is_empty() || rest.is_empty() {
        return None;
    }
    Some((rule, metadata, rest))
}

const PACKAGE_EXTENSIONS: [&str; 8] = [
    "app", "bundle", "framework", "plugin", "appex", "xpc", "kext", "scptd",
];

fn files_under(root: &Path, max_file_size: i64, limit: usize) -> Vec<PathBuf> {
    let mut results = Vec::new();
    if limit == 0 {
        return results;
    }
    walk_files(root, max_file_size, limit, &mut results);
    results
}

fn walk_files(root: &Path, max_file_size: i64, limit: usize, results: &mut Vec<PathBuf>) {
    if results.len() >= limit {
        return;
    }
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        if results.len() >= limit {
            return;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            let extension = path
                .extension()
                .map(|value| value.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if PACKAGE_EXTENSIONS.contains(&extension.as_str()) {
                continue;
            }
            walk_files(&path, max_file_size, limit, results);
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        if metadata.len() as i64 > max_file_size {
            continue;
        }
        results.push(path);
    }
}

/// Writes the NUL-separated file list the helper expects. Used by corpus YARA.
pub fn write_file_list(path: &Path, files: &[PathBuf]) -> std::io::Result<()> {
    let mut data = Vec::new();
    for file in files {
        data.extend_from_slice(file.to_string_lossy().as_bytes());
        data.push(0);
    }
    let mut file = fs::File::create(path)?;
    file.write_all(&data)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn missing_rules_file_is_reported() {
        let result = run(Path::new("/nonexistent/rules.yar"), &[PathBuf::from("/tmp")], 1024);
        assert!(result.findings.is_empty());
        assert_eq!(result.summary.matches, 0);
        assert!(result.summary.note.is_some());
    }

    #[test]
    fn rule_directory_enumeration() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("a.yar"), b"rule a {}").unwrap();
        fs::write(directory.path().join("b.yara"), b"rule b {}").unwrap();
        fs::write(directory.path().join("c.txt"), b"not a rule").unwrap();
        let files = rule_files(directory.path());
        let names: Vec<String> = files
            .iter()
            .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.yar", "b.yara"]);
    }

    #[test]
    fn match_line_retains_metadata() {
        let (rule, metadata, path) = parse_match_line(
            "OsxRule [author=\"Florian Roth\",description=\"tests\"] /tmp/sample.bin",
        )
        .unwrap();
        assert_eq!(rule, "OsxRule");
        assert_eq!(path, "/tmp/sample.bin");
        assert!(metadata.contains("author="));
    }

    #[test]
    fn per_file_aliases_are_applied() {
        let resources = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Sources/MacLeanCore/Resources");
        let Some(helper) =
            bundled_rules::binary_in_roots("maclean-yara", std::slice::from_ref(&resources))
        else {
            return;
        };
        let directory = tempfile::tempdir().unwrap();
        let rules = directory.path().join("rules.yar");
        let sample = directory.path().join("sample.needle");
        fs::write(
            &rules,
            "rule AliasName {\n  condition: filename == \"sample.needle\"\n}\n\
             rule AliasPath {\n  condition: filepath matches /sample.needle/\n}\n\
             rule AliasType {\n  condition: filetype == \"needle\" and extension == \"needle\"\n}\n",
        )
        .unwrap();
        fs::write(&sample, b"sample").unwrap();

        let candidates = vec![sample.clone()];
        let result =
            scan_with_per_file_aliases(&helper, &[rules], &candidates, 0, None).unwrap();
        assert!(result.findings.iter().any(|finding| finding.title.contains("AliasName")));
        assert!(result.findings.iter().any(|finding| finding.title.contains("AliasPath")));
        assert!(result.findings.iter().any(|finding| finding.title.contains("AliasType")));
    }

    #[test]
    fn writes_nul_separated_list() {
        let directory = tempfile::tempdir().unwrap();
        let list = directory.path().join("files.list");
        write_file_list(&list, &[directory.path().join("a"), directory.path().join("b")]).unwrap();
        let data = fs::read(&list).unwrap();
        assert!(data.contains(&0));
        assert_eq!(data.iter().filter(|byte| **byte == 0).count(), 2);
        let mut file = fs::File::create(directory.path().join("unused")).unwrap();
        file.write_all(b"x").unwrap();
    }
}
