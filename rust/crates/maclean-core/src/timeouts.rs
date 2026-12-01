//! How long outside commands may take, under Mole's names: each
//! `MOLE_TIMEOUT_*_SEC` variable sets one kind of step. Unset, each step
//! keeps MacLean's own limit, given by the caller. Raise one only when a
//! step is reported as timed out.

use std::time::Duration;

fn seconds(name: &str, default: Duration) -> Duration {
    std::env::var(name)
        .ok()
        .and_then(|raw| raw.trim().parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .map(|value| Duration::from_secs_f64(value.min(86_400.0)))
        .unwrap_or(default)
}

/// Is a command there at all (`xcode-select -p`, `which`) (Mole: 2 s).
pub fn quick_detect(default: Duration) -> Duration {
    seconds("MOLE_TIMEOUT_QUICK_DETECT_SEC", default)
}

/// Light queries such as `df` and `tmutil status` (Mole: 3 s).
pub fn short_query(default: Duration) -> Duration {
    seconds("MOLE_TIMEOUT_SHORT_QUERY_SEC", default)
}

/// Probes that walk a folder or reach the network (Mole: 5 s).
pub fn medium_probe(default: Duration) -> Duration {
    seconds("MOLE_TIMEOUT_MEDIUM_PROBE_SEC", default)
}

/// Package manager listings such as `brew list` (Mole: 10 s).
pub fn package_list(default: Duration) -> Duration {
    seconds("MOLE_TIMEOUT_PKG_LIST_SEC", default)
}

/// Package manager cleanups that walk the disk (Mole: 20 s).
pub fn package_cleanup(default: Duration) -> Duration {
    seconds("MOLE_TIMEOUT_PKG_CLEANUP_SEC", default)
}

/// Open-ended scans of the person's folders (Mole: 15 s).
pub fn hint_scan(default: Duration) -> Duration {
    seconds("MOLE_TIMEOUT_HINT_SCAN_SEC", default)
}

/// Long checks of the disk: `diskutil verifyVolume`, sizing a large folder
/// before it is removed, finding an app's leftovers (Mole: 30 s).
pub fn disk_verify(default: Duration) -> Duration {
    seconds("MOLE_TIMEOUT_DISK_VERIFY_SEC", default)
}

/// The whole scan of the Cloud & Office caches (Mole: 300 s).
pub fn cloud_office_budget(default: Duration) -> Duration {
    seconds("MOLE_CLOUD_OFFICE_SECTION_BUDGET_SEC", default)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unset_or_bad_values_keep_the_callers_limit() {
        let two = Duration::from_secs(2);
        assert_eq!(seconds("MACLEAN_TEST_UNSET_TIMEOUT", two), two);
        std::env::set_var("MACLEAN_TEST_TIMEOUT_A", "60");
        assert_eq!(seconds("MACLEAN_TEST_TIMEOUT_A", two), Duration::from_secs(60));
        std::env::set_var("MACLEAN_TEST_TIMEOUT_B", "-1");
        assert_eq!(seconds("MACLEAN_TEST_TIMEOUT_B", two), two);
        std::env::set_var("MACLEAN_TEST_TIMEOUT_C", "soon");
        assert_eq!(seconds("MACLEAN_TEST_TIMEOUT_C", two), two);
    }
}
