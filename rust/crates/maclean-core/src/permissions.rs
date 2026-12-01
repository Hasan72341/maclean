use crate::date::Date;
use crate::process_runner::{self, ProcessResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGrant {
    pub service: String,
    pub client: String,
    pub auth_value: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<Date>,
}

impl PermissionGrant {
    pub fn allowed(&self) -> bool {
        self.auth_value == 2 || self.auth_value == 3
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionReport {
    pub database: String,
    pub grants: Vec<PermissionGrant>,
    pub full_disk_access: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl PermissionReport {
    pub fn empty() -> PermissionReport {
        PermissionReport::default()
    }
}

/// Whether this process has Full Disk Access, proven rather than assumed:
/// the person's privacy database opens only with that grant.
pub fn has_full_disk_access(home: &Path) -> bool {
    std::fs::File::open(database_url(home)).is_ok()
}

pub fn database_url(home: &Path) -> PathBuf {
    home.join("Library/Application Support/com.apple.TCC/TCC.db")
}

pub fn database_urls(home: &Path) -> Vec<PathBuf> {
    vec![
        database_url(home),
        PathBuf::from("/Library/Application Support/com.apple.TCC/TCC.db"),
    ]
}

pub fn scan(home: &Path, database: Option<&Path>) -> PermissionReport {
    let candidates: Vec<PathBuf> = match database {
        Some(path) => vec![path.to_path_buf()],
        None => database_urls(home),
    };
    let mut first_error: Option<String> = None;
    for path in &candidates {
        if !path.exists() {
            continue;
        }
        let report = query(path);
        if report.error.is_none() {
            return report;
        }
        if first_error.is_none() {
            first_error = report.error;
        }
    }
    let path = candidates
        .iter()
        .find(|path| path.exists())
        .cloned()
        .unwrap_or_else(|| candidates[0].clone());
    PermissionReport {
        database: path.to_string_lossy().into_owned(),
        grants: Vec::new(),
        full_disk_access: false,
        error: Some(first_error.unwrap_or_else(|| "TCC database not found.".to_string())),
    }
}

fn query(path: &Path) -> PermissionReport {
    let query =
        "SELECT service, client, auth_value, COALESCE(last_modified, 0) FROM access ORDER BY service, client;";
    let result = process_runner::run(
        "/usr/bin/sqlite3",
        &[
            "-separator".to_string(),
            "\t".to_string(),
            path.to_string_lossy().into_owned(),
            query.to_string(),
        ],
        Duration::from_secs(15),
    );
    if result.status != 0 {
        let message = result.stderr.trim().to_string();
        return PermissionReport {
            database: path.to_string_lossy().into_owned(),
            grants: Vec::new(),
            full_disk_access: false,
            error: Some(if message.is_empty() {
                "Could not read TCC. Grant Full Disk Access to maclean.".to_string()
            } else {
                message
            }),
        };
    }

    let mut grants = Vec::new();
    for line in result.stdout.split('\n').filter(|line| !line.is_empty()) {
        let parts: Vec<&str> = line.splitn(4, '\t').collect();
        if parts.len() < 4 {
            continue;
        }
        let timestamp: f64 = parts[3].parse().unwrap_or(0.0);
        grants.push(PermissionGrant {
            service: parts[0].to_string(),
            client: parts[1].to_string(),
            auth_value: parts[2].parse().unwrap_or(0),
            last_modified: if timestamp > 0.0 {
                Some(Date::from_unix(timestamp.floor() as i64))
            } else {
                None
            },
        });
    }
    PermissionReport {
        database: path.to_string_lossy().into_owned(),
        grants,
        full_disk_access: true,
        error: None,
    }
}

pub fn reset(service: &str, bundle: &str) -> ProcessResult {
    process_runner::run(
        "/usr/bin/tccutil",
        &[
            "reset".to_string(),
            tccutil_service_name(service),
            bundle.to_string(),
        ],
        Duration::from_secs(20),
    )
}

pub fn tccutil_service_name(service: &str) -> String {
    let prefix = "kTCCService";
    service
        .strip_prefix(prefix)
        .map(|value| value.to_string())
        .unwrap_or_else(|| service.to_string())
}
