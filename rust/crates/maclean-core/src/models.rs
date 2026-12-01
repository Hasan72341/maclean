use crate::date::Date;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JunkCategory {
    System,
    Dev,
    Browser,
    Ai,
    Updates,
    Trash,
    Large,
}

impl JunkCategory {
    pub const ALL: [JunkCategory; 7] = [
        JunkCategory::System,
        JunkCategory::Dev,
        JunkCategory::Browser,
        JunkCategory::Ai,
        JunkCategory::Updates,
        JunkCategory::Trash,
        JunkCategory::Large,
    ];

    pub fn raw_value(self) -> &'static str {
        match self {
            JunkCategory::System => "system",
            JunkCategory::Dev => "dev",
            JunkCategory::Browser => "browser",
            JunkCategory::Ai => "ai",
            JunkCategory::Updates => "updates",
            JunkCategory::Trash => "trash",
            JunkCategory::Large => "large",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            JunkCategory::System => "System junk",
            JunkCategory::Dev => "Developer junk",
            JunkCategory::Browser => "Browser caches",
            JunkCategory::Ai => "AI tool data",
            JunkCategory::Updates => "Update leftovers",
            JunkCategory::Trash => "Trash bins",
            JunkCategory::Large => "Large files",
        }
    }

    pub fn order(self) -> usize {
        JunkCategory::ALL
            .iter()
            .position(|category| *category == self)
            .unwrap_or(0)
    }

    pub fn parse(value: &str) -> Option<JunkCategory> {
        JunkCategory::ALL
            .into_iter()
            .find(|category| category.raw_value() == value)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Risk {
    Safe,
    Caution,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JunkItem {
    pub path: String,
    pub bytes: i64,
    pub files: i64,
    #[serde(rename = "ruleID")]
    pub rule_id: String,
    pub rule_title: String,
    pub category: JunkCategory,
    pub risk: Risk,
    pub autoselect: bool,
    pub requires_root: bool,
    pub is_directory: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modified: Option<Date>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inode: Option<u64>,
    /// Some folders inside could not be read: `bytes` is at least this much.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ScanReport {
    pub items: Vec<JunkItem>,
    /// Titles of the rules that ran out of time, so their remaining items
    /// were left for the next scan (Mole: "time limit reached").
    pub timed_out: Vec<String>,
}

impl ScanReport {
    pub fn new(items: Vec<JunkItem>) -> ScanReport {
        ScanReport { items, timed_out: Vec::new() }
    }

    pub fn total_bytes(&self) -> i64 {
        self.items.iter().map(|item| item.bytes).sum()
    }

    pub fn total_files(&self) -> i64 {
        self.items.iter().map(|item| item.files).sum()
    }

    pub fn autoselected_items(&self) -> Vec<&JunkItem> {
        self.items.iter().filter(|item| item.autoselect).collect()
    }

    pub fn autoselected_bytes(&self) -> i64 {
        self.autoselected_items()
            .iter()
            .map(|item| item.bytes)
            .sum()
    }

    pub fn items_in(&self, category: JunkCategory) -> Vec<&JunkItem> {
        self.items
            .iter()
            .filter(|item| item.category == category)
            .collect()
    }
}
