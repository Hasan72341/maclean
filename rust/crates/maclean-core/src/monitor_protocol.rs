use crate::date::Date;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MACH_SERVICE_NAME: &str = "xyz.nyora.maclean.monitor";
pub const CORPUS_URL: &str = "https://corpus.nyora.xyz/panther_corpus.sqlite";
pub const LAUNCH_AGENT_LABEL: &str = "xyz.nyora.maclean.monitor";

pub fn support_directory() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
        .join("Library/Application Support/MacLean")
}

pub fn alerts_url() -> PathBuf {
    support_directory().join("alerts.json")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Low,
    Medium,
    High,
}

impl Severity {
    pub fn rank(self) -> i32 {
        match self {
            Severity::Info => 0,
            Severity::Low => 1,
            Severity::Medium => 2,
            Severity::High => 3,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorAlert {
    pub id: String,
    pub date: Date,
    pub path: String,
    pub title: String,
    pub detail: String,
    pub severity: Severity,
    pub kind: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorStatus {
    pub running: bool,
    pub watched_paths: Vec<String>,
    pub alert_count: i64,
    pub sentinel_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub corpus_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_scan: Option<Date>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

pub fn default_watch_paths() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    [
        home.join("Downloads"),
        home.join("Desktop"),
        home.join("Documents"),
        home.join("Library/LaunchAgents"),
        home.join("Library/Application Support"),
        PathBuf::from("/Library/LaunchAgents"),
        PathBuf::from("/Library/LaunchDaemons"),
        PathBuf::from("/Applications"),
    ]
    .into_iter()
    .filter(|path| path.exists())
    .collect()
}
