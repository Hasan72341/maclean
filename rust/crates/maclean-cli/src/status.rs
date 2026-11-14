//! One-shot system health, matching the fields of Mole's `status --json`.
//!
//! Everything comes from syscalls and sysctl: no process is spawned to learn
//! CPU, memory, disk or uptime, so the command answers in milliseconds. The
//! numeric keys are camelCase for the CLI's own `--json` consumers; the
//! snake_case keys mole-compatible consumers read are documented per field.

use maclean_core::date::Date;
use maclean_core::process_runner;
use serde::Serialize;
use std::ffi::CString;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cpu {
    pub usage_percent: f64,
    pub user_percent: f64,
    pub system_percent: f64,
    pub idle_percent: f64,
    pub cores: usize,
    pub load_average: [f64; 3],
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub wired_bytes: u64,
    pub compressed_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub pressure: String,
    pub used_percent: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disk {
    pub mount: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub used_bytes: u64,
    pub used_percent: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Network {
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub interfaces: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Battery {
    pub present: bool,
    pub percent: i64,
    pub charging: bool,
    pub on_ac: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes_remaining: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cycle_count: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub collected_at: String,
    pub hostname: String,
    pub platform: String,
    pub uptime_seconds: u64,
    pub processes: u64,
    pub health_score: i64,
    pub health_message: String,
    pub cpu: Cpu,
    pub memory: Memory,
    pub disks: Vec<Disk>,
    pub network: Network,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub battery: Option<Battery>,
    pub top_processes: Vec<Process>,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Process {
    pub pid: i32,
    pub cpu: f64,
    pub memory_bytes: u64,
    pub name: String,
}

/// `mach_host_self` is deprecated in libc in favour of a whole extra crate; the
/// syscall wrapper it wraps is stable, so call it directly.
fn mach_host_port() -> libc::mach_port_t {
    unsafe { mach_host_self() }
}

#[link(name = "System")]
extern "C" {
    fn mach_host_self() -> libc::mach_port_t;
}

fn sysctl_string(name: &str) -> Option<String> {
    let key = CString::new(name).ok()?;
    let mut size: libc::size_t = 0;
    if unsafe { libc::sysctlbyname(key.as_ptr(), std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return None;
    }
    if size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    if unsafe {
        libc::sysctlbyname(
            key.as_ptr(),
            buffer.as_mut_ptr() as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    buffer.truncate(size.saturating_sub(1));
    Some(String::from_utf8_lossy(&buffer).into_owned())
}

fn sysctl_u64(name: &str) -> Option<u64> {
    let key = CString::new(name).ok()?;
    let mut value: u64 = 0;
    let mut size = std::mem::size_of::<u64>() as libc::size_t;
    let status = unsafe {
        libc::sysctlbyname(
            key.as_ptr(),
            &mut value as *mut u64 as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status == 0 {
        Some(value)
    } else {
        None
    }
}

fn cpu_ticks() -> Option<[u64; 4]> {
    let mut info: libc::host_cpu_load_info = unsafe { std::mem::zeroed() };
    let mut count = (std::mem::size_of::<libc::host_cpu_load_info>() / std::mem::size_of::<libc::integer_t>())
        as libc::mach_msg_type_number_t;
    let status = unsafe {
        libc::host_statistics(
            mach_host_port(),
            libc::HOST_CPU_LOAD_INFO,
            &mut info as *mut libc::host_cpu_load_info as libc::host_info_t,
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS {
        return None;
    }
    let ticks = info.cpu_ticks;
    Some([
        ticks[libc::CPU_STATE_USER as usize] as u64,
        ticks[libc::CPU_STATE_SYSTEM as usize] as u64,
        ticks[libc::CPU_STATE_IDLE as usize] as u64,
        ticks[libc::CPU_STATE_NICE as usize] as u64,
    ])
}

/// Samples CPU twice, a short moment apart, to get a usage figure rather than
/// totals since boot.
fn cpu(max_wait: Duration) -> Cpu {
    let cores = sysctl_u64("hw.logicalcpu").unwrap_or(0) as usize;
    let mut loads = [0f64; 3];
    if unsafe { libc::getloadavg(loads.as_mut_ptr(), 3) } != 3 {
        loads = [0.0; 3];
    }
    let Some(first) = cpu_ticks() else {
        return Cpu {
            cores,
            load_average: loads,
            ..Cpu::default()
        };
    };
    std::thread::sleep(max_wait.min(Duration::from_millis(250)));
    let Some(second) = cpu_ticks() else {
        return Cpu {
            cores,
            load_average: loads,
            ..Cpu::default()
        };
    };

    let delta = |index: usize| second[index].saturating_sub(first[index]) as f64;
    let user = delta(libc::CPU_STATE_USER as usize) + delta(libc::CPU_STATE_NICE as usize);
    let system = delta(libc::CPU_STATE_SYSTEM as usize);
    let idle = delta(libc::CPU_STATE_IDLE as usize);
    let total = user + system + idle;
    let (user_percent, system_percent, idle_percent) = if total > 0.0 {
        (
            user / total * 100.0,
            system / total * 100.0,
            idle / total * 100.0,
        )
    } else {
        (0.0, 0.0, 100.0)
    };
    Cpu {
        usage_percent: (user_percent + system_percent).min(100.0),
        user_percent,
        system_percent,
        idle_percent,
        cores,
        load_average: loads,
    }
}

fn memory() -> Memory {
    let total = sysctl_u64("hw.memsize").unwrap_or(0);
    let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64;

    let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
    let mut count = (std::mem::size_of::<libc::vm_statistics64>()
        / std::mem::size_of::<libc::integer_t>()) as libc::mach_msg_type_number_t;
    let status = unsafe {
        libc::host_statistics64(
            mach_host_port(),
            libc::HOST_VM_INFO64,
            &mut stats as *mut libc::vm_statistics64 as libc::host_info64_t,
            &mut count,
        )
    };

    let (free, wired, compressed, used) = if status == libc::KERN_SUCCESS {
        let free = stats.free_count as u64 * page_size;
        let wired = stats.wire_count as u64 * page_size;
        let compressed = stats.compressor_page_count as u64 * page_size;
        let app = (stats.internal_page_count as i64 - stats.purgeable_count as i64).max(0) as u64
            * page_size;
        (free, wired, compressed, app + wired + compressed)
    } else {
        (0, 0, 0, 0)
    };

    let mut swap: libc::xsw_usage = unsafe { std::mem::zeroed() };
    let mut swap_size = std::mem::size_of::<libc::xsw_usage>() as libc::size_t;
    let key = CString::new("vm.swapusage").unwrap();
    let swap_ok = unsafe {
        libc::sysctlbyname(
            key.as_ptr(),
            &mut swap as *mut libc::xsw_usage as *mut libc::c_void,
            &mut swap_size,
            std::ptr::null_mut(),
            0,
        ) == 0
    };

    let pressure = sysctl_u64("kern.memorystatus_vm_pressure_level").unwrap_or(1);
    Memory {
        total_bytes: total,
        used_bytes: used.min(total),
        free_bytes: free,
        wired_bytes: wired,
        compressed_bytes: compressed,
        swap_used_bytes: if swap_ok { swap.xsu_used } else { 0 },
        swap_total_bytes: if swap_ok { swap.xsu_total } else { 0 },
        pressure: match pressure {
            4 => "critical".to_string(),
            2 => "warning".to_string(),
            _ => "normal".to_string(),
        },
        used_percent: if total > 0 {
            (used.min(total) as f64) / (total as f64) * 100.0
        } else {
            0.0
        },
    }
}

fn disk(path: &str) -> Option<Disk> {
    let text = CString::new(path).ok()?;
    let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(text.as_ptr(), &mut stats) } != 0 {
        return None;
    }
    let block = stats.f_bsize as u64;
    let total = stats.f_blocks as u64 * block;
    let available = stats.f_bavail as u64 * block;
    let used = total.saturating_sub(available);
    Some(Disk {
        mount: path.to_string(),
        total_bytes: total,
        available_bytes: available,
        used_bytes: used,
        used_percent: if total > 0 {
            used as f64 / total as f64 * 100.0
        } else {
            0.0
        },
    })
}

fn network() -> Network {
    let mut pointer: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut pointer) } != 0 {
        return Network::default();
    }
    let mut received = 0u64;
    let mut sent = 0u64;
    let mut interfaces: Vec<String> = Vec::new();
    let mut cursor = pointer;
    while !cursor.is_null() {
        let entry = unsafe { &*cursor };
        if !entry.ifa_addr.is_null()
            && unsafe { (*entry.ifa_addr).sa_family } as i32 == libc::AF_LINK
            && !entry.ifa_data.is_null()
        {
            let name = unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) }
                .to_string_lossy()
                .into_owned();
            if !name.starts_with("lo") {
                let data = unsafe { &*(entry.ifa_data as *const libc::if_data) };
                received += data.ifi_ibytes as u64;
                sent += data.ifi_obytes as u64;
                interfaces.push(name);
            }
        }
        cursor = entry.ifa_next;
    }
    unsafe { libc::freeifaddrs(pointer) };
    interfaces.sort();
    Network {
        received_bytes: received,
        sent_bytes: sent,
        interfaces,
    }
}

fn uptime_seconds() -> u64 {
    let mut boot: libc::timeval = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::timeval>() as libc::size_t;
    let key = CString::new("kern.boottime").unwrap();
    let ok = unsafe {
        libc::sysctlbyname(
            key.as_ptr(),
            &mut boot as *mut libc::timeval as *mut libc::c_void,
            &mut size,
            std::ptr::null_mut(),
            0,
        ) == 0
    };
    if !ok {
        return 0;
    }
    let now = Date::now().secs;
    (now - boot.tv_sec).max(0) as u64
}

#[link(name = "proc")]
extern "C" {
    fn proc_listpids(process_type: u32, typeinfo: u32, buffer: *mut libc::c_void, size: i32) -> i32;
}

const PROC_ALL_PIDS: u32 = 1;

fn process_count() -> u64 {
    let bytes = unsafe { proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if bytes <= 0 {
        return 0;
    }
    // The buffer holds pid_t values, so the byte count is a pid count.
    bytes as u64 / std::mem::size_of::<libc::pid_t>() as u64
}

fn battery() -> Option<Battery> {
    let result = process_runner::run(
        "/usr/bin/pmset",
        &["-g".to_string(), "batt".to_string()],
        Duration::from_secs(10),
    );
    if result.status != 0 {
        return None;
    }
    let text = result.stdout;
    if !text.contains("InternalBattery") {
        return None;
    }
    let percent = text
        .split('%')
        .next()
        .and_then(|head| head.split_whitespace().last())
        .and_then(|value| value.parse::<i64>().ok())
        .unwrap_or(0);
    let charging = text.contains("charging") && !text.contains("not charging");
    let on_ac = text.contains("AC Power");
    let minutes = text
        .split("remaining present:")
        .nth(1)
        .map(|tail| tail.split_whitespace().next().unwrap_or(""))
        .and_then(|value| value.split(':').next())
        .and_then(|value| value.parse::<i64>().ok());
    let condition = text
        .split("Condition:")
        .nth(1)
        .map(|tail| tail.split_whitespace().next().unwrap_or("").to_string());

    Some(Battery {
        present: true,
        percent,
        charging,
        on_ac,
        minutes_remaining: minutes,
        cycle_count: None,
        condition,
    })
}

fn top_processes(limit: usize) -> Vec<Process> {
    let result = process_runner::run(
        "/bin/ps",
        &[
            "-Aceo".to_string(),
            "pid=,pcpu=,rss=,comm=".to_string(),
        ],
        Duration::from_secs(10),
    );
    if result.status != 0 {
        return Vec::new();
    }
    let mut rows: Vec<Process> = result
        .stdout
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() < 4 {
                return None;
            }
            Some(Process {
                pid: parts[0].parse().ok()?,
                cpu: parts[1].parse().ok()?,
                memory_bytes: parts[2].parse::<u64>().ok()? * 1024,
                name: parts[3..].join(" "),
            })
        })
        .collect();
    rows.sort_by(|lhs, rhs| {
        rhs.cpu
            .partial_cmp(&lhs.cpu)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| rhs.memory_bytes.cmp(&lhs.memory_bytes))
    });
    rows.truncate(limit);
    rows
}

fn score(cpu: &Cpu, memory: &Memory, disks: &[Disk]) -> (i64, String) {
    let mut value = 100.0f64;
    let mut reasons: Vec<&str> = Vec::new();
    if cpu.usage_percent > 50.0 {
        value -= (cpu.usage_percent - 50.0) * 0.8;
        reasons.push("CPU is busy");
    }
    if memory.used_percent > 70.0 {
        value -= (memory.used_percent - 70.0) * 1.2;
        reasons.push("memory is under pressure");
    }
    if memory.pressure == "warning" {
        value -= 8.0;
        reasons.push("macOS reports memory pressure");
    } else if memory.pressure == "critical" {
        value -= 15.0;
        reasons.push("macOS reports critical memory pressure");
    }
    if let Some(root) = disks.first() {
        if root.used_percent > 85.0 {
            value -= (root.used_percent - 85.0) * 2.0;
            reasons.push("the disk is almost full");
        }
    }
    let score = value.round().clamp(0.0, 100.0) as i64;
    let message = if reasons.is_empty() {
        "Everything looks healthy.".to_string()
    } else {
        format!("{} — {}.", reasons.join(", "), greeting(score))
    };
    (score, message)
}

fn greeting(score: i64) -> &'static str {
    if score >= 80 {
        "still fine"
    } else if score >= 60 {
        "worth a clean"
    } else {
        "clean soon"
    }
}

pub fn collect() -> Status {
    let started = Instant::now();
    let cpu = cpu(Duration::from_millis(120));
    let memory = memory();
    let disks: Vec<Disk> = ["/"]
        .into_iter()
        .filter_map(disk)
        .collect();
    let network = network();
    let (health_score, health_message) = score(&cpu, &memory, &disks);
    let _ = started;

    Status {
        collected_at: Date::now().iso8601(),
        hostname: sysctl_string("kern.hostname").unwrap_or_default(),
        platform: format!(
            "macOS {} ({})",
            sysctl_string("kern.osproductversion").unwrap_or_else(|| "unknown".to_string()),
            std::env::consts::ARCH
        ),
        uptime_seconds: uptime_seconds(),
        processes: process_count(),
        health_score,
        health_message,
        cpu,
        memory,
        disks,
        network,
        battery: battery(),
        top_processes: top_processes(5),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_positive_hardware_figures() {
        let status = collect();
        assert!(!status.hostname.is_empty());
        assert!(status.cpu.cores > 0);
        assert!(status.memory.total_bytes > 0);
        assert!(!status.disks.is_empty());
        assert!(status.health_score >= 0 && status.health_score <= 100);
    }

    #[test]
    fn health_score_drops_with_pressure() {
        let cpu = Cpu {
            usage_percent: 5.0,
            ..Cpu::default()
        };
        let memory = Memory {
            total_bytes: 100,
            used_bytes: 10,
            used_percent: 10.0,
            pressure: "normal".to_string(),
            ..Memory::default()
        };
        let disk = Disk {
            total_bytes: 100,
            available_bytes: 60,
            used_bytes: 40,
            used_percent: 40.0,
            mount: "/".to_string(),
        };
        let (healthy, message) = score(&cpu, &memory, std::slice::from_ref(&disk));
        assert_eq!(healthy, 100);
        assert!(message.contains("healthy"));

        let busy = Memory {
            used_percent: 95.0,
            pressure: "critical".to_string(),
            ..memory
        };
        let (unhealthy, reason) = score(&cpu, &busy, &[disk]);
        assert!(unhealthy < healthy);
        assert!(reason.contains("memory"));
    }
}
