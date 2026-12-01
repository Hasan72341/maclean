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
            // Broken only when the program is missing: one MacLean may not
            // read (a folder it has no access to) is not proof of anything.
            let broken = program.starts_with('/')
                && !program.contains('$')
                && matches!(std::fs::metadata(&program), Err(error) if error.kind() == std::io::ErrorKind::NotFound);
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

/// What `diskutil verifyVolume /` found.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase", tag = "result")]
pub enum DiskVerify {
    Ok,
    /// Errors were reported: `sudo diskutil repairVolume /` fixes them.
    Issues,
    TimedOut,
    Failed { status: i32 },
    Unrecognized,
}

/// Mole's opt-in disk check (`MOLE_ENABLE_DISK_VERIFY=1`). It is off by
/// default because a volume with APFS damage can keep the check in the
/// kernel, where it cannot be stopped, so it is bounded by
/// MOLE_TIMEOUT_DISK_VERIFY_SEC and only runs when asked for.
pub fn disk_verify_enabled() -> bool {
    std::env::var("MOLE_ENABLE_DISK_VERIFY").as_deref() == Ok("1")
}

pub fn verify_startup_volume() -> DiskVerify {
    run_disk_verify(
        "/usr/sbin/diskutil",
        &["verifyVolume".to_string(), "/".to_string()],
        crate::timeouts::disk_verify(Duration::from_secs(30)),
    )
}

fn run_disk_verify(program: &str, arguments: &[String], limit: Duration) -> DiskVerify {
    disk_verify_outcome(&process_runner::run(program, arguments, limit))
}

pub fn disk_verify_outcome(result: &process_runner::ProcessResult) -> DiskVerify {
    if result.timed_out {
        return DiskVerify::TimedOut;
    }
    if result.status != 0 {
        return DiskVerify::Failed { status: result.status };
    }
    let text = format!("{}\n{}", result.stdout, result.stderr).to_lowercase();
    if text.contains("appears to be ok") {
        DiskVerify::Ok
    } else if ["error", "corrupt", "invalid"].iter().any(|word| text.contains(word)) {
        DiskVerify::Issues
    } else {
        DiskVerify::Unrecognized
    }
}

pub fn local_snapshots() -> Vec<String> {
    let result = process_runner::run(
        "/usr/bin/tmutil",
        &["listlocalsnapshots".to_string(), "/".to_string()],
        crate::timeouts::short_query(Duration::from_secs(20)),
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

/// What `flush_dns` says when it leaves DNS alone because of a VPN.
pub const DNS_SKIPPED_FOR_VPN: &str =
    "Skipped: a VPN is connected, or MacLean could not tell, and flushing DNS can break the VPN's name lookups. Disconnect it and run again.";

/// mDNSResponder's pid, found by its program path rather than its name, so
/// no other process called that is ever signalled.
pub fn mdns_responder_pid() -> Option<i32> {
    crate::swap::all_pids()
        .into_iter()
        .find(|pid| crate::swap::process_path(*pid).as_deref() == Some("/usr/sbin/mDNSResponder"))
}

pub fn flush_dns() -> String {
    if crate::readings::vpn_active() != Some(false) {
        return DNS_SKIPPED_FOR_VPN.to_string();
    }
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

    match mdns_responder_pid() {
        Some(pid) => {
            let signalled = unsafe { libc::kill(pid, libc::SIGHUP) } == 0;
            lines.push(format!("mDNSResponder restart exit {}", if signalled { 0 } else { 1 }));
            if !signalled {
                lines.push(std::io::Error::last_os_error().to_string());
            }
        }
        None => lines.push("mDNSResponder restart exit 1\nmDNSResponder is not running".to_string()),
    }
    lines
        .into_iter()
        .filter(|line| !line.is_empty())
        .collect::<Vec<String>>()
        .join("\n")
}

#[cfg(test)]
mod disk_verify_tests {

    /// mDNSResponder is found by its program path, and the VPN check can read the interfaces.
    #[test]
    fn the_dns_service_is_found_by_path_and_vpn_state_is_known() {
        assert!(mdns_responder_pid().is_some());
        assert!(crate::readings::vpn_active().is_some());
    }
    use super::*;

    fn result(status: i32, stdout: &str, timed_out: bool) -> process_runner::ProcessResult {
        process_runner::ProcessResult { status, stdout: stdout.to_string(), stderr: String::new(), timed_out }
    }

    #[test]
    fn diskutil_output_is_read_as_mole_reads_it() {
        assert_eq!(disk_verify_outcome(&result(0, "The volume /dev/disk3s1 appears to be OK", false)), DiskVerify::Ok);
        assert_eq!(disk_verify_outcome(&result(0, "error: invalid object map", false)), DiskVerify::Issues);
        assert_eq!(disk_verify_outcome(&result(0, "", true)), DiskVerify::TimedOut);
        assert_eq!(disk_verify_outcome(&result(1, "", false)), DiskVerify::Failed { status: 1 });
        assert_eq!(disk_verify_outcome(&result(0, "Started file system verification", false)), DiskVerify::Unrecognized);
    }

    /// The run itself, with stand-ins for diskutil: a check that hangs is
    /// stopped at the limit, and one that passes reads as OK.
    #[test]
    fn a_hanging_check_stops_at_the_limit() {
        let started = std::time::Instant::now();
        let hung = run_disk_verify("/bin/sleep", &["30".to_string()], Duration::from_millis(300));
        assert_eq!(hung, DiskVerify::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        let passed = run_disk_verify("/bin/echo", &["The volume /dev/disk3s1 appears to be OK".to_string()], Duration::from_secs(5));
        assert_eq!(passed, DiskVerify::Ok);
    }
}
