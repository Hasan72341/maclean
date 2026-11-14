use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i32)]
pub enum ScanMode {
    Fast = 1,
    Standard = 2,
    Protected = 3,
    Paranoid = 4,
    Smart = 5,
}

impl Serialize for ScanMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i32(self.raw_value())
    }
}

impl<'de> Deserialize<'de> for ScanMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<ScanMode, D::Error> {
        let value = i32::deserialize(deserializer)?;
        match value {
            1 => Ok(ScanMode::Fast),
            2 => Ok(ScanMode::Standard),
            3 => Ok(ScanMode::Protected),
            4 => Ok(ScanMode::Paranoid),
            5 => Ok(ScanMode::Smart),
            _ => Err(serde::de::Error::custom("invalid scan mode")),
        }
    }
}

impl ScanMode {
    pub fn raw_value(self) -> i32 {
        self as i32
    }

    pub fn title(self) -> &'static str {
        match self {
            ScanMode::Fast => "Fast",
            ScanMode::Standard => "Default",
            ScanMode::Protected => "Protected",
            ScanMode::Paranoid => "Paranoid",
            ScanMode::Smart => "Smart",
        }
    }

    pub fn from_name(name: &str) -> Option<ScanMode> {
        match name.to_lowercase().as_str() {
            "fast" => Some(ScanMode::Fast),
            "default" | "standard" => Some(ScanMode::Standard),
            "protected" => Some(ScanMode::Protected),
            "paranoid" => Some(ScanMode::Paranoid),
            "smart" => Some(ScanMode::Smart),
            _ => None,
        }
    }

    pub fn can_ask_privileged_agent_authorization_on_scan(self) -> bool {
        (2..=4).contains(&self.raw_value())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScanOption {
    pub raw_value: u32,
}

impl Serialize for ScanOption {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.raw_value)
    }
}

impl<'de> Deserialize<'de> for ScanOption {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<ScanOption, D::Error> {
        Ok(ScanOption::from_bits(u32::deserialize(deserializer)?))
    }
}

fn serialize_compact_number<S: serde::Serializer>(
    value: &f64,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < i64::MAX as f64 {
        serializer.serialize_i64(*value as i64)
    } else {
        serializer.serialize_f64(*value)
    }
}

impl ScanOption {
    pub const LAUNCH_ITEMS: ScanOption = ScanOption { raw_value: 0x0001 };
    pub const PREDEFINED_PATHS: ScanOption = ScanOption { raw_value: 0x0002 };
    pub const DISK_URLS: ScanOption = ScanOption { raw_value: 0x0004 };
    pub const SAFARI_EXTENSIONS: ScanOption = ScanOption { raw_value: 0x0008 };
    pub const SECURITY_ISSUES: ScanOption = ScanOption { raw_value: 0x0010 };
    pub const CRON_JOBS: ScanOption = ScanOption { raw_value: 0x0020 };
    pub const CONFIGURATION_PROFILES: ScanOption = ScanOption { raw_value: 0x0040 };
    pub const RUNNING_PROCESSES: ScanOption = ScanOption { raw_value: 0x0080 };
    pub const SAFARI_HOMEPAGE: ScanOption = ScanOption { raw_value: 0x0100 };
    pub const PRIVILEGED_URLS: ScanOption = ScanOption { raw_value: 0x0200 };
    pub const EXTERNAL_DRIVES: ScanOption = ScanOption { raw_value: 0x0400 };
    pub const MAIL_ATTACHMENTS: ScanOption = ScanOption { raw_value: 0x0800 };
    pub const CHROME_EXTENSIONS: ScanOption = ScanOption { raw_value: 0x1000 };
    pub const ALL: ScanOption = ScanOption { raw_value: 0x1FFF };

    pub const fn empty() -> ScanOption {
        ScanOption { raw_value: 0 }
    }

    pub const fn from_bits(bits: u32) -> ScanOption {
        ScanOption { raw_value: bits }
    }

    pub fn insert(&mut self, other: ScanOption) {
        self.raw_value |= other.raw_value;
    }

    pub fn contains(self, other: ScanOption) -> bool {
        self.raw_value & other.raw_value == other.raw_value
    }

    pub fn names(self) -> Vec<&'static str> {
        let mut result = Vec::new();
        if self.contains(ScanOption::LAUNCH_ITEMS) {
            result.push("launch agents/daemons");
        }
        if self.contains(ScanOption::PREDEFINED_PATHS) {
            result.push("predefined paths");
        }
        if self.contains(ScanOption::DISK_URLS) {
            result.push("disk URLs");
        }
        if self.contains(ScanOption::SAFARI_EXTENSIONS) {
            result.push("Safari extensions");
        }
        if self.contains(ScanOption::SECURITY_ISSUES) {
            result.push("security issues");
        }
        if self.contains(ScanOption::CRON_JOBS) {
            result.push("cron jobs");
        }
        if self.contains(ScanOption::CONFIGURATION_PROFILES) {
            result.push("configuration profiles");
        }
        if self.contains(ScanOption::RUNNING_PROCESSES) {
            result.push("running processes");
        }
        if self.contains(ScanOption::SAFARI_HOMEPAGE) {
            result.push("Safari homepage");
        }
        if self.contains(ScanOption::PRIVILEGED_URLS) {
            result.push("privileged URLs");
        }
        if self.contains(ScanOption::EXTERNAL_DRIVES) {
            result.push("external drives");
        }
        if self.contains(ScanOption::MAIL_ATTACHMENTS) {
            result.push("mail attachments");
        }
        if self.contains(ScanOption::CHROME_EXTENSIONS) {
            result.push("Chrome extensions");
        }
        result
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScanConfiguration {
    #[serde(rename = "scanMode")]
    pub scan_mode: ScanMode,
    #[serde(rename = "scanOption")]
    pub scan_option: ScanOption,
    #[serde(rename = "cloudFilesProcessMode")]
    pub cloud_files_process_mode: i64,
    #[serde(rename = "maxConcurrentOperationCount")]
    pub max_concurrent_operation_count: i64,
    #[serde(rename = "isDMGScanEnabled")]
    pub is_dmg_scan_enabled: bool,
    #[serde(rename = "isPKGScanEnabled")]
    pub is_pkg_scan_enabled: bool,
    #[serde(rename = "isArchiveScanEnabled")]
    pub is_archive_scan_enabled: bool,
    #[serde(rename = "isPUAScanEnabled")]
    pub is_pua_scan_enabled: bool,
    #[serde(rename = "isProgressEnabled")]
    pub is_progress_enabled: bool,
    #[serde(rename = "diskScanURLs")]
    pub disk_scan_urls: Vec<String>,
    #[serde(rename = "maxPKGFileSize")]
    pub max_pkg_file_size: i64,
    #[serde(rename = "maxArchiveFileSize")]
    pub max_archive_file_size: i64,
    #[serde(rename = "maxExternalDriveSize")]
    pub max_external_drive_size: i64,
    #[serde(rename = "maxEnumerationDepth")]
    pub max_enumeration_depth: i64,
    #[serde(rename = "maxPackageEnumerationDepth")]
    pub max_package_enumeration_depth: i64,
    #[serde(rename = "maxContainerEnumerationDepth")]
    pub max_container_enumeration_depth: i64,
    #[serde(rename = "maxArchiveNestingDepth")]
    pub max_archive_nesting_depth: i64,
    #[serde(rename = "maxFileURLsChunkSize")]
    pub max_file_urls_chunk_size: i64,
    #[serde(
        rename = "userConsentWaitingTimeout",
        serialize_with = "serialize_compact_number"
    )]
    pub user_consent_waiting_timeout: f64,
    #[serde(
        rename = "externalUtilityExecutionTimeout",
        serialize_with = "serialize_compact_number"
    )]
    pub external_utility_execution_timeout: f64,
    #[serde(rename = "shouldIncludeIgnoredMalwares")]
    pub should_include_ignored_malwares: bool,
    #[serde(rename = "enumerationSpecialMode")]
    pub enumeration_special_mode: i64,
    #[serde(rename = "extendedRulesUsageEnabled")]
    pub extended_rules_usage_enabled: bool,
    #[serde(rename = "isLicensedDmgSupportEnabled")]
    pub is_licensed_dmg_support_enabled: bool,
    #[serde(rename = "maxArchiveTotalUncompressedSize")]
    pub max_archive_total_uncompressed_size: i64,
    #[serde(rename = "maxArchiveExtractedFilesCount")]
    pub max_archive_extracted_files_count: i64,
    #[serde(
        rename = "maxArchiveCompressionRatio",
        serialize_with = "serialize_compact_number"
    )]
    pub max_archive_compression_ratio: f64,
}

impl Default for ScanConfiguration {
    fn default() -> ScanConfiguration {
        ScanConfiguration {
            scan_mode: ScanMode::Standard,
            scan_option: ScanOption::ALL,
            cloud_files_process_mode: 0,
            max_concurrent_operation_count: -1,
            is_dmg_scan_enabled: true,
            is_pkg_scan_enabled: true,
            is_archive_scan_enabled: false,
            is_pua_scan_enabled: false,
            is_progress_enabled: false,
            disk_scan_urls: Vec::new(),
            max_pkg_file_size: 100 * 1024 * 1024,
            max_archive_file_size: 100 * 1024 * 1024,
            max_external_drive_size: -1,
            max_enumeration_depth: 3,
            max_package_enumeration_depth: 3,
            max_container_enumeration_depth: -1,
            max_archive_nesting_depth: 10,
            max_file_urls_chunk_size: 500,
            user_consent_waiting_timeout: 300.0,
            external_utility_execution_timeout: 30.0,
            should_include_ignored_malwares: false,
            enumeration_special_mode: 0,
            extended_rules_usage_enabled: false,
            is_licensed_dmg_support_enabled: false,
            max_archive_total_uncompressed_size: 10 * 1024 * 1024 * 1024,
            max_archive_extracted_files_count: 10_000,
            max_archive_compression_ratio: 500.0,
        }
    }
}

impl ScanConfiguration {
    pub fn fast() -> ScanConfiguration {
        let mut configuration = ScanConfiguration {
            scan_mode: ScanMode::Fast,
            scan_option: ScanOption::from_bits(
                ScanOption::LAUNCH_ITEMS.raw_value
                    | ScanOption::PREDEFINED_PATHS.raw_value
                    | ScanOption::DISK_URLS.raw_value,
            ),
            ..ScanConfiguration::default()
        };
        configuration.is_dmg_scan_enabled = true;
        configuration.is_pkg_scan_enabled = false;
        configuration.is_archive_scan_enabled = false;
        configuration.max_enumeration_depth = 2;
        configuration.extended_rules_usage_enabled = false;
        configuration
    }

    pub fn standard() -> ScanConfiguration {
        let mut configuration = ScanConfiguration {
            scan_mode: ScanMode::Standard,
            scan_option: ScanOption::from_bits(
                ScanOption::LAUNCH_ITEMS.raw_value
                    | ScanOption::PREDEFINED_PATHS.raw_value
                    | ScanOption::DISK_URLS.raw_value
                    | ScanOption::SAFARI_EXTENSIONS.raw_value
                    | ScanOption::CRON_JOBS.raw_value
                    | ScanOption::CONFIGURATION_PROFILES.raw_value
                    | ScanOption::RUNNING_PROCESSES.raw_value
                    | ScanOption::SAFARI_HOMEPAGE.raw_value,
            ),
            ..ScanConfiguration::default()
        };
        configuration.is_dmg_scan_enabled = true;
        configuration.is_pkg_scan_enabled = true;
        configuration.is_archive_scan_enabled = false;
        configuration.max_enumeration_depth = 3;
        configuration.extended_rules_usage_enabled = false;
        configuration
    }

    pub fn smart() -> ScanConfiguration {
        let mut configuration = ScanConfiguration::standard();
        configuration.scan_mode = ScanMode::Smart;
        configuration
    }

    pub fn protected_scan() -> ScanConfiguration {
        let mut configuration = ScanConfiguration {
            scan_mode: ScanMode::Protected,
            scan_option: ScanOption::ALL,
            ..ScanConfiguration::default()
        };
        configuration.is_dmg_scan_enabled = true;
        configuration.is_pkg_scan_enabled = true;
        configuration.is_archive_scan_enabled = true;
        configuration.max_enumeration_depth = 5;
        configuration.extended_rules_usage_enabled = false;
        configuration
    }

    pub fn protected_with_directories(urls: &[String]) -> ScanConfiguration {
        let mut configuration = ScanConfiguration {
            scan_mode: ScanMode::Protected,
            scan_option: ScanOption::DISK_URLS,
            disk_scan_urls: urls.to_vec(),
            ..ScanConfiguration::default()
        };
        configuration.is_dmg_scan_enabled = true;
        configuration.is_pkg_scan_enabled = true;
        configuration.is_archive_scan_enabled = true;
        configuration.max_enumeration_depth = 5;
        configuration.extended_rules_usage_enabled = false;
        configuration.max_archive_compression_ratio = 1000.0;
        configuration.max_archive_extracted_files_count = 30_000;
        configuration
    }

    pub fn paranoid() -> ScanConfiguration {
        let mut configuration = ScanConfiguration::protected_scan();
        configuration.scan_mode = ScanMode::Paranoid;
        configuration.max_archive_nesting_depth = 20;
        configuration.max_archive_file_size = 512 * 1024 * 1024;
        configuration.max_enumeration_depth = -1;
        configuration.max_package_enumeration_depth = -1;
        configuration.enumeration_special_mode = 1;
        configuration.extended_rules_usage_enabled = true;
        configuration.is_licensed_dmg_support_enabled = true;
        configuration
    }

    pub fn paranoid_with_directories(urls: &[String]) -> ScanConfiguration {
        let mut configuration = ScanConfiguration::paranoid();
        configuration.scan_option = ScanOption::DISK_URLS;
        configuration.disk_scan_urls = urls.to_vec();
        configuration
    }

    pub fn options_description(&self) -> String {
        self.scan_option.names().join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_profile_matches_reference() {
        let configuration = ScanConfiguration::fast();
        assert_eq!(configuration.scan_mode, ScanMode::Fast);
        assert_eq!(configuration.scan_option.raw_value, 0x7);
        assert_eq!(configuration.cloud_files_process_mode, 0);
        assert!(configuration.is_dmg_scan_enabled);
        assert!(!configuration.is_pkg_scan_enabled);
        assert!(!configuration.is_archive_scan_enabled);
        assert_eq!(configuration.max_enumeration_depth, 2);
        assert!(!configuration.extended_rules_usage_enabled);
    }

    #[test]
    fn standard_and_smart_match_reference() {
        for configuration in [ScanConfiguration::standard(), ScanConfiguration::smart()] {
            assert_eq!(configuration.scan_option.raw_value, 0x1EF);
            assert!(configuration.is_dmg_scan_enabled);
            assert!(configuration.is_pkg_scan_enabled);
            assert!(!configuration.is_archive_scan_enabled);
            assert_eq!(configuration.max_enumeration_depth, 3);
            assert!(!configuration.extended_rules_usage_enabled);
        }
        assert_eq!(ScanConfiguration::standard().scan_mode, ScanMode::Standard);
        assert_eq!(ScanConfiguration::smart().scan_mode, ScanMode::Smart);
    }

    #[test]
    fn protected_and_paranoid_match_reference() {
        let protected = ScanConfiguration::protected_scan();
        assert_eq!(protected.scan_mode, ScanMode::Protected);
        assert_eq!(protected.scan_option.raw_value, 0x1FFF);
        assert!(protected.is_dmg_scan_enabled);
        assert!(protected.is_pkg_scan_enabled);
        assert!(protected.is_archive_scan_enabled);
        assert_eq!(protected.max_enumeration_depth, 5);

        let paranoid = ScanConfiguration::paranoid();
        assert_eq!(paranoid.scan_mode, ScanMode::Paranoid);
        assert_eq!(paranoid.max_archive_nesting_depth, 20);
        assert_eq!(paranoid.max_archive_file_size, 512 * 1024 * 1024);
        assert_eq!(paranoid.max_enumeration_depth, -1);
        assert_eq!(paranoid.max_package_enumeration_depth, -1);
        assert_eq!(paranoid.enumeration_special_mode, 1);
        assert!(paranoid.extended_rules_usage_enabled);
        assert!(paranoid.is_licensed_dmg_support_enabled);
    }

    #[test]
    fn protected_with_directories_matches_reference() {
        let urls = vec!["/tmp/a".to_string(), "/tmp/b".to_string()];
        let configuration = ScanConfiguration::protected_with_directories(&urls);
        assert_eq!(configuration.scan_mode, ScanMode::Protected);
        assert_eq!(configuration.scan_option.raw_value, 0x4);
        assert_eq!(configuration.disk_scan_urls, urls);
        assert_eq!(configuration.max_enumeration_depth, 5);
        assert_eq!(configuration.max_archive_compression_ratio, 1000.0);
        assert_eq!(configuration.max_archive_extracted_files_count, 30_000);
        assert_eq!(configuration.max_archive_nesting_depth, 10);
    }

    #[test]
    fn privileged_authorization_gate() {
        assert!(!ScanMode::Fast.can_ask_privileged_agent_authorization_on_scan());
        assert!(ScanMode::Standard.can_ask_privileged_agent_authorization_on_scan());
        assert!(ScanMode::Protected.can_ask_privileged_agent_authorization_on_scan());
        assert!(ScanMode::Paranoid.can_ask_privileged_agent_authorization_on_scan());
        assert!(!ScanMode::Smart.can_ask_privileged_agent_authorization_on_scan());
    }

    #[test]
    fn option_bits_match_reference() {
        assert_eq!(ScanOption::LAUNCH_ITEMS.raw_value, 0x0001);
        assert_eq!(ScanOption::PREDEFINED_PATHS.raw_value, 0x0002);
        assert_eq!(ScanOption::DISK_URLS.raw_value, 0x0004);
        assert_eq!(ScanOption::SAFARI_EXTENSIONS.raw_value, 0x0008);
        assert_eq!(ScanOption::SECURITY_ISSUES.raw_value, 0x0010);
        assert_eq!(ScanOption::CRON_JOBS.raw_value, 0x0020);
        assert_eq!(ScanOption::CONFIGURATION_PROFILES.raw_value, 0x0040);
        assert_eq!(ScanOption::RUNNING_PROCESSES.raw_value, 0x0080);
        assert_eq!(ScanOption::SAFARI_HOMEPAGE.raw_value, 0x0100);
        assert_eq!(ScanOption::PRIVILEGED_URLS.raw_value, 0x0200);
        assert_eq!(ScanOption::EXTERNAL_DRIVES.raw_value, 0x0400);
        assert_eq!(ScanOption::MAIL_ATTACHMENTS.raw_value, 0x0800);
        assert_eq!(ScanOption::CHROME_EXTENSIONS.raw_value, 0x1000);
        assert_eq!(ScanOption::ALL.raw_value, 0x1FFF);
    }

    #[test]
    fn configuration_json_uses_swift_keys() {
        let value = serde_json::to_value(ScanConfiguration::fast()).unwrap();
        assert_eq!(value["scanMode"], 1);
        assert_eq!(value["scanOption"], 7);
        assert_eq!(value["userConsentWaitingTimeout"], 300);
        assert_eq!(value["maxArchiveCompressionRatio"], 500);
        assert_eq!(value["isDMGScanEnabled"], true);
        assert_eq!(value["maxPKGFileSize"], 100 * 1024 * 1024);
        assert_eq!(value["diskScanURLs"], serde_json::json!([]));
    }
}
