use crate::plist_reader;
use crate::process_runner;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartupItem {
    pub label: String,
    pub path: String,
    pub program: String,
    pub kind: String,
    pub scope: String,
    pub requires_root: bool,
    pub broken: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStats {
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub wired_bytes: u64,
    pub compressed_bytes: u64,
    pub page_size: u64,
}

pub fn startup_items(home: &Path, include_system_paths: bool) -> Vec<StartupItem> {
    let mut directories: Vec<(PathBuf, &'static str, &'static str, bool)> = vec![(
        home.join("Library/LaunchAgents"),
        "Login item",
        "user",
        false,
    )];
    if include_system_paths {
        directories.push((
            PathBuf::from("/Library/LaunchAgents"),
            "Launch agent",
            "system",
            false,
        ));
        directories.push((
            home.join("Library/LaunchDaemons"),
            "Launch daemon",
            "user",
            true,
        ));
        directories.push((
            PathBuf::from("/Library/LaunchDaemons"),
            "Launch daemon",
            "system",
            true,
        ));
    }

    let mut items: Vec<StartupItem> = Vec::new();
    for (directory, kind, scope, requires_root) in directories {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .map(|value| value != "plist")
                .unwrap_or(true)
            {
                continue;
            }
            let plist = plist_reader::dictionary(&path).unwrap_or_default();
            let label = plist_reader::string("Label", &plist).unwrap_or_else(|| {
                path.file_stem()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_default()
            });
            let program = plist_reader::string("Program", &plist)
                .or_else(|| plist_reader::strings("ProgramArguments", &plist).into_iter().next())
                .unwrap_or_default();
            let broken = program.starts_with('/')
                && !program.contains('$')
                && !Path::new(&program).exists();
            items.push(StartupItem {
                label,
                path: path.to_string_lossy().into_owned(),
                program,
                kind: kind.to_string(),
                scope: scope.to_string(),
                requires_root,
                broken,
            });
        }
    }

    items.sort_by(|lhs, rhs| {
        rhs.broken
            .cmp(&lhs.broken)
            .then_with(|| lhs.label.to_lowercase().cmp(&rhs.label.to_lowercase()))
            .then_with(|| lhs.path.cmp(&rhs.path))
    });
    items
}

pub fn local_snapshots() -> Vec<String> {
    let result = process_runner::run(
        "/usr/bin/tmutil",
        &["listlocalsnapshots".to_string(), "/".to_string()],
        Duration::from_secs(20),
    );
    result
        .stdout
        .split('\n')
        .map(|line| line.trim().to_string())
        .filter(|line| line.contains("com.apple.TimeMachine."))
        .collect()
}

pub fn memory() -> Option<MemoryStats> {
    let result = process_runner::run(
        "/usr/bin/vm_stat",
        &[],
        Duration::from_secs(10),
    );
    if result.status != 0 {
        return None;
    }

    let mut page_size: u64 = 4096;
    let mut values: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for line in result.stdout.split('\n') {
        if line.contains("page size of") {
            let parts: Vec<&str> = line.split(' ').collect();
            if let Some(index) = parts.iter().position(|part| *part == "of") {
                if let Some(size) = parts.get(index + 1).and_then(|value| value.parse().ok()) {
                    page_size = size;
                }
            }
            continue;
        }
        let Some(colon) = line.find(':') else {
            continue;
        };
        let key = line[..colon].trim().to_string();
        let value_text = line[colon + 1..].trim().replace('.', "");
        if let Ok(value) = value_text.parse::<u64>() {
            values.insert(key, value);
        }
    }

    let free_pages = values.get("Pages free").copied().unwrap_or(0)
        + values.get("Pages inactive").copied().unwrap_or(0)
        + values.get("Pages speculative").copied().unwrap_or(0);
    let wired_pages = values.get("Pages wired down").copied().unwrap_or(0);
    let compressed_pages = values
        .get("Pages occupied by compressor")
        .copied()
        .unwrap_or(0);

    let total = process_runner::run(
        "/usr/sbin/sysctl",
        &["-n".to_string(), "hw.memsize".to_string()],
        Duration::from_secs(5),
    );
    let total_bytes = total.stdout.trim().parse().unwrap_or(0);

    Some(MemoryStats {
        total_bytes,
        free_bytes: free_pages * page_size,
        wired_bytes: wired_pages * page_size,
        compressed_bytes: compressed_pages * page_size,
        page_size,
    })
}

pub fn flush_dns() -> String {
    let mut lines: Vec<String> = Vec::new();
    let flush = process_runner::run(
        "/usr/bin/dscacheutil",
        &["-flushcache".to_string()],
        Duration::from_secs(20),
    );
    lines.push(format!("dscacheutil exit {}", flush.status));
    if !flush.stderr.is_empty() {
        lines.push(flush.stderr.trim().to_string());
    }

    let restart = process_runner::run(
        "/usr/bin/killall",
        &["-HUP".to_string(), "mDNSResponder".to_string()],
        Duration::from_secs(20),
    );
    lines.push(format!("mDNSResponder restart exit {}", restart.status));
    if restart.status != 0 {
        lines.push(restart.stderr.trim().to_string());
    }
    lines
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<String>>()
        .join("\n")
}
