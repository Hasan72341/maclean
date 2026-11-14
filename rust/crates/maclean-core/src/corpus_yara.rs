use crate::bundled_rules;
use crate::panther_corpus::PantherCorpus;
use crate::process_runner;
use crate::protection_scanner::{ProtectionFinding, Severity};
use crate::yara::YaraSummary;
use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct RuleRef {
    pub rule_id: String,
    pub malware_id: i64,
}

#[derive(Clone, Debug)]
pub struct CorpusYaraBundle {
    pub rules_url: PathBuf,
    pub references: HashMap<String, RuleRef>,
}

#[derive(Clone, Debug)]
pub struct CorpusYaraRunResult {
    pub findings: Vec<ProtectionFinding>,
    pub scanned_files: usize,
    pub summary: YaraSummary,
}

fn rule_pattern() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?m)^\s*(?:private\s+|global\s+)?rule\s+([A-Za-z_][A-Za-z0-9_]*)").unwrap()
    })
}

fn ensure_directory(override_directory: Option<&Path>) -> Result<PathBuf, String> {
    let base = override_directory
        .map(Path::to_path_buf)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Library/Caches")
        });
    let directory = base.join("maclean/yara");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("could not export corpus YARA rules: {}", error))?;
    let _ = fs::set_permissions(&directory, fs::Permissions::from_mode(0o700));
    Ok(directory)
}

pub fn export(
    corpus: &PantherCorpus,
    cache_directory: Option<&Path>,
) -> Result<CorpusYaraBundle, String> {
    if corpus.yara_rules.is_empty() {
        return Err(
            "could not export corpus YARA rules: corpus has no YARA rules".to_string(),
        );
    }

    let directory = ensure_directory(cache_directory)?;
    let mut used_names: HashSet<String> = HashSet::new();
    for dependency in &corpus.yara_dependencies {
        used_names.extend(rule_names(dependency));
    }

    let mut references = HashMap::new();
    let mut exported: Vec<String> = Vec::new();

    for rule in &corpus.yara_rules {
        let Some((name, start, end)) = first_rule(&rule.text) else {
            continue;
        };
        let mut final_name = name.clone();
        if used_names.contains(&final_name) {
            let mut suffix = 2;
            while used_names.contains(&format!("{}__{}", name, suffix)) {
                suffix += 1;
            }
            final_name = format!("{}__{}", name, suffix);
        }
        used_names.insert(final_name.clone());

        let rewritten = format!(
            "{}{}{}",
            &rule.text[..start],
            final_name,
            &rule.text[end..]
        );
        exported.push(rewritten);
        references.insert(
            final_name,
            RuleRef {
                rule_id: rule.rule_id.clone(),
                malware_id: rule.malware_id,
            },
        );
    }

    if exported.is_empty() {
        return Err(
            "could not export corpus YARA rules: no valid rule declarations".to_string(),
        );
    }

    let dependencies: Vec<String> = corpus
        .yara_dependencies
        .iter()
        .map(|dependency| dependency.trim().to_string())
        .filter(|dependency| !dependency.is_empty())
        .collect();
    let mut parts = dependencies;
    parts.extend(exported);
    let combined = format!("{}\n", parts.join("\n\n"));

    let digest = Sha256::digest(combined.as_bytes());
    let mut hex = String::with_capacity(64);
    for byte in digest {
        hex.push_str(&format!("{:02x}", byte));
    }
    let rules_url = directory.join(format!("{}.yar", hex));

    if !rules_url.exists() {
        fs::write(&rules_url, combined.as_bytes())
            .map_err(|error| format!("could not export corpus YARA rules: {}", error))?;
        let _ = fs::set_permissions(&rules_url, fs::Permissions::from_mode(0o600));
    }

    Ok(CorpusYaraBundle {
        rules_url,
        references,
    })
}

pub fn scan(
    corpus: &PantherCorpus,
    bundle: &CorpusYaraBundle,
    files: &[PathBuf],
    max_file_size: i64,
) -> CorpusYaraRunResult {
    let Some(helper) = bundled_rules::binary("maclean-yara") else {
        return CorpusYaraRunResult {
            findings: Vec::new(),
            scanned_files: 0,
            summary: YaraSummary::new(
                Some(bundle.rules_url.to_string_lossy().into_owned()),
                None,
                0,
                Some("bundled YARA engine not found".to_string()),
            ),
        };
    };

    if files.is_empty() {
        return CorpusYaraRunResult {
            findings: Vec::new(),
            scanned_files: 0,
            summary: YaraSummary::new(
                Some(bundle.rules_url.to_string_lossy().into_owned()),
                Some(helper),
                0,
                Some("No files to scan.".to_string()),
            ),
        };
    }

    let list_url = std::env::temp_dir().join(format!("maclean-yara-{}.list", crate::uuid::v4()));
    if let Err(error) = crate::yara::write_file_list(&list_url, files) {
        return CorpusYaraRunResult {
            findings: Vec::new(),
            scanned_files: 0,
            summary: YaraSummary::new(
                Some(bundle.rules_url.to_string_lossy().into_owned()),
                Some(helper),
                0,
                Some(format!("corpus YARA scan failed: {}", error)),
            ),
        };
    }

    let result = process_runner::run(
        &helper,
        &[
            bundle.rules_url.to_string_lossy().into_owned(),
            list_url.to_string_lossy().into_owned(),
            max_file_size.to_string(),
        ],
        Duration::from_secs(900),
    );
    let _ = fs::remove_file(&list_url);

    if result.status != 0 {
        let message = result.stderr.trim().to_string();
        return CorpusYaraRunResult {
            findings: Vec::new(),
            scanned_files: files.len(),
            summary: YaraSummary::new(
                Some(bundle.rules_url.to_string_lossy().into_owned()),
                Some(helper),
                0,
                Some(if message.is_empty() {
                    format!("YARA helper exited {}", result.status)
                } else {
                    message[..message.len().min(500)].to_string()
                }),
            ),
        };
    }

    let mut findings = Vec::new();
    let mut seen = HashSet::new();

    for record in result.stdout.split('\0') {
        let Some((rule_name, path)) = record.split_once('\t') else {
            continue;
        };
        let Some(reference) = bundle.references.get(rule_name) else {
            continue;
        };
        if path.is_empty() {
            continue;
        }
        if !seen.insert(format!(
            "{}|{}|{}",
            path, reference.rule_id, reference.malware_id
        )) {
            continue;
        }

        let malware = corpus.malware.get(&reference.malware_id);
        let title = malware
            .map(|info| format!("{} ({})", info.name, info.kind))
            .unwrap_or_else(|| format!("Unknown malware (rule {})", reference.rule_id));
        let mut detail = format!("YARA {} · rule {}", rule_name, reference.rule_id);
        if let Some(link) = malware.and_then(|info| info.info_link.as_ref()) {
            if !link.is_empty() {
                detail.push_str(&format!(" · {}", link));
            }
        }

        findings.push(ProtectionFinding::new(
            path.to_string(),
            "malware-yara",
            title,
            detail,
            Severity::High,
            false,
        ));
        if findings.len() >= 5_000 {
            break;
        }
    }

    CorpusYaraRunResult {
        findings: findings.clone(),
        scanned_files: files.len(),
        summary: YaraSummary::new(
            Some(bundle.rules_url.to_string_lossy().into_owned()),
            Some(helper),
            findings.len(),
            None,
        ),
    }
}

fn rule_names(text: &str) -> Vec<String> {
    rule_pattern()
        .captures_iter(text)
        .filter_map(|captures| captures.get(1).map(|value| value.as_str().to_string()))
        .collect()
}

fn first_rule(text: &str) -> Option<(String, usize, usize)> {
    let captures = rule_pattern().captures(text)?;
    let value = captures.get(1)?;
    Some((value.as_str().to_string(), value.start(), value.end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_rule_names() {
        let text = "private rule A { condition: true }\nrule B : tag { condition: true }";
        assert_eq!(rule_names(text), vec!["A", "B"]);
        let (name, _, _) = first_rule(text).unwrap();
        assert_eq!(name, "A");
    }
}
