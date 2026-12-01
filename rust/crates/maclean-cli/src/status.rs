//! One-shot system health, matching the fields of Mole's `status --json`.
//!
//! Everything comes from syscalls and sysctl: no process is spawned to learn
//! CPU, memory, disk or uptime, so the command answers in milliseconds. The
//! numeric keys are camelCase for the CLI's own `--json` consumers; the
//! snake_case keys mole-compatible consumers read are documented per field.

use maclean_core::date::Date;
use maclean_core::process_runner;
use maclean_core::readings;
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
    /// Busy percent of each logical core, in core order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub per_core: Vec<f64>,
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
    /// "disk3s1s1"; empty when diskutil does not say.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub device: String,
    /// SMART: "Verified", "Failing", or empty when the disk does not report it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub smart_status: String,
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
    /// Maximum capacity as a share of the design capacity.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity_percent: Option<i64>,
}

/// One network interface with its speed over the sampling window.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Interface {
    pub name: String,
    pub ip: String,
    pub received_per_second: f64,
    pub sent_per_second: f64,
    pub received_bytes: u64,
    pub sent_bytes: u64,
    pub default_route: bool,
}

/// Temperatures in °C, fan speeds and power in watts; 0 where the Mac does
/// not report one.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Thermal {
    pub cpu_celsius: f64,
    pub gpu_celsius: f64,
    pub battery_celsius: f64,
    pub fan_rpm: Vec<f64>,
    pub system_watts: f64,
    pub adapter_watts: f64,
    /// Positive while the battery discharges.
    pub battery_watts: f64,
}

/// The hardware readings beyond CPU, memory and disk space.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Readings {
    pub model: String,
    pub chip: String,
    pub refresh_rate: String,
    pub physical_cores: usize,
    pub performance_cores: usize,
    pub efficiency_cores: usize,
    pub gpus: Vec<readings::Gpu>,
    pub thermal: Thermal,
    pub sensors: Vec<readings::Sensor>,
    /// Wi-Fi, Ethernet and the routed interface, busiest first (at most 3).
    pub interfaces: Vec<Interface>,
    pub disk_read_per_second: f64,
    pub disk_write_per_second: f64,
    pub proxy: readings::Proxy,
    pub bluetooth: Vec<readings::BluetoothDevice>,
    pub trash_bytes: u64,
    /// True when the Trash was too big to add up in time.
    pub trash_approximate: bool,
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
    pub readings: Readings,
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

pub(crate) fn sysctl_string(name: &str) -> Option<String> {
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

/// Busy and total ticks of each logical core since boot.
fn core_ticks() -> Vec<(u64, u64)> {
    let mut count: libc::natural_t = 0;
    let mut info: libc::processor_info_array_t = std::ptr::null_mut();
    let mut info_count: libc::mach_msg_type_number_t = 0;
    let status = unsafe {
        libc::host_processor_info(mach_host_port(), libc::PROCESSOR_CPU_LOAD_INFO, &mut count, &mut info, &mut info_count)
    };
    if status != libc::KERN_SUCCESS || info.is_null() {
        return Vec::new();
    }
    let states = libc::CPU_STATE_MAX as usize;
    let ticks = unsafe { std::slice::from_raw_parts(info, info_count as usize) };
    let cores = (0..count as usize)
        .filter_map(|core| ticks.get(core * states..(core + 1) * states))
        .map(|state| {
            let value = |index: libc::c_int| state[index as usize] as u32 as u64;
            let busy = value(libc::CPU_STATE_USER) + value(libc::CPU_STATE_SYSTEM) + value(libc::CPU_STATE_NICE);
            (busy, busy + value(libc::CPU_STATE_IDLE))
        })
        .collect();
    #[allow(deprecated)]
    unsafe {
        libc::vm_deallocate(
            libc::mach_task_self(),
            info as libc::vm_address_t,
            (info_count as usize * std::mem::size_of::<libc::integer_t>()) as libc::vm_size_t,
        );
    }
    cores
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
    let first_cores = core_ticks();
    std::thread::sleep(max_wait.min(Duration::from_millis(250)));
    let per_core: Vec<f64> = first_cores
        .iter()
        .zip(core_ticks())
        .map(|((busy, total), (busy_now, total_now))| {
            let elapsed = total_now.saturating_sub(*total) as f64;
            if elapsed > 0.0 { (busy_now.saturating_sub(*busy) as f64 / elapsed * 100.0).min(100.0) } else { 0.0 }
        })
        .collect();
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
        per_core,
    }
}

/// Mole's `cpu_cores` in ~/.config/mole/status_prefs: how many of the busiest
/// cores the status card lists (2, 4, 8, or 0 for all). None when unset.
pub fn core_rows_preference() -> Option<usize> {
    let text = std::fs::read_to_string(crate::config::ConfigPaths::from_environment().directory.join("status_prefs")).ok()?;
    text.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .find_map(|line| line.split_once('=').filter(|(key, _)| key.trim() == "cpu_cores"))
        .map(|(_, value)| value.trim().parse::<i64>().ok().filter(|count| *count >= 0).unwrap_or(2) as usize)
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

pub(crate) fn disk(path: &str) -> Option<Disk> {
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
        device: String::new(),
        smart_status: String::new(),
    })
}

/// Bytes since boot over every interface but loopback and tunnels (a VPN's
/// traffic is already counted on the Wi-Fi or Ethernet it rides on).
fn network(counters: &[readings::InterfaceCounters]) -> Network {
    let carriers = counters.iter().filter(|interface| !readings::is_tunnel(&interface.name));
    let (received, sent) = carriers.fold((0, 0), |(received, sent), interface| (received + interface.received, sent + interface.sent));
    Network {
        received_bytes: received,
        sent_bytes: sent,
        interfaces: counters.iter().map(|interface| interface.name.clone()).collect(),
    }
}

/// Wi-Fi, Ethernet and the routed interface with their speed between two
/// samples `seconds` apart: busiest first, at most three, the routed one
/// always kept.
fn interface_rates(
    before: &[readings::InterfaceCounters],
    after: &[readings::InterfaceCounters],
    seconds: f64,
    routed: &str,
) -> Vec<Interface> {
    let seconds = seconds.max(0.05);
    let mut rows: Vec<Interface> = after
        .iter()
        .filter(|interface| interface.name == routed || !(readings::is_internal(&interface.name) || readings::is_tunnel(&interface.name)))
        .filter(|interface| interface.up || interface.name == routed)
        .filter_map(|now| {
            let then = before.iter().find(|then| then.name == now.name)?;
            Some(Interface {
                name: now.name.clone(),
                ip: now.address.clone(),
                received_per_second: now.received.saturating_sub(then.received) as f64 / seconds,
                sent_per_second: now.sent.saturating_sub(then.sent) as f64 / seconds,
                received_bytes: now.received,
                sent_bytes: now.sent,
                default_route: now.name == routed,
            })
        })
        // An idle interface with no address and no traffic is a spare port.
        .filter(|row| row.default_route || !row.ip.is_empty() || row.received_bytes + row.sent_bytes > 0)
        .collect();
    rows.sort_by(|left, right| {
        right
            .default_route
            .cmp(&left.default_route)
            .then((right.received_per_second + right.sent_per_second).total_cmp(&(left.received_per_second + left.sent_per_second)))
            .then(left.name.cmp(&right.name))
    });
    rows.truncate(3);
    rows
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
        capacity_percent: None,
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
    // How full memory is; macOS's own pressure reading is the next check.
    let memory_used = format!("memory is {:.0}% used", memory.used_percent);
    if memory.used_percent > 70.0 {
        value -= (memory.used_percent - 70.0) * 1.2;
        reasons.push(&memory_used);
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
        let mut text = reasons.join(", ");
        // "Memory is…", but "macOS reports…" keeps its spelling.
        if !text.starts_with("macOS") {
            if let Some(first) = text.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
        }
        format!("{}.", text)
    };
    (score, message)
}

/// The readings that come from other tools or IOKit, gathered on their own
/// thread while the CPU is being sampled. Empty if that thread fails.
#[derive(Default)]
struct Slow {
    hardware: readings::Hardware,
    gpus: Vec<readings::Gpu>,
    sensors: Vec<readings::Sensor>,
    thermal: Thermal,
    battery: Option<readings::BatteryDetails>,
    proxy: readings::Proxy,
    bluetooth: Vec<readings::BluetoothDevice>,
    root_disk: (String, String),
    trash: (u64, bool),
    routed: String,
}

fn slow_readings() -> Slow {
    let sensors = readings::temperature_sensors();
    let (hid_cpu, hid_gpu, hid_battery) = readings::summarize_temperatures(&sensors);
    let battery = readings::battery_details();
    let mut thermal = Thermal {
        cpu_celsius: hid_cpu,
        gpu_celsius: hid_gpu,
        battery_celsius: hid_battery,
        ..Thermal::default()
    };
    if let Some(smc) = readings::Smc::open() {
        let (cpu, gpu) = readings::smc_temperatures(&smc);
        if cpu > 0.0 {
            thermal.cpu_celsius = cpu;
        }
        if gpu > 0.0 {
            thermal.gpu_celsius = gpu;
        }
        thermal.fan_rpm = readings::fan_speeds(&smc);
        thermal.system_watts = readings::system_watts(&smc).unwrap_or(0.0);
    }
    if let Some(details) = &battery {
        if thermal.battery_celsius == 0.0 {
            thermal.battery_celsius = details.celsius;
        }
        if thermal.system_watts == 0.0 {
            thermal.system_watts = details.system_watts;
        }
        thermal.adapter_watts = details.adapter_watts;
        thermal.battery_watts = details.battery_watts;
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    Slow {
        hardware: readings::hardware(),
        gpus: readings::gpus(),
        sensors,
        thermal,
        battery,
        proxy: readings::proxy(),
        bluetooth: readings::bluetooth(),
        root_disk: readings::disk_health("/"),
        trash: readings::folder_size(&home.join(".Trash"), Instant::now() + Duration::from_secs(2)),
        routed: readings::default_route_interface(),
    }
}

pub fn collect() -> Status {
    let slow = std::thread::spawn(slow_readings);
    let net_before = readings::interfaces();
    let net_started = Instant::now();
    let io_before = readings::disk_bytes();
    let io_started = Instant::now();
    let cpu = cpu(Duration::from_millis(120));
    let net_after = readings::interfaces();
    let net_seconds = net_started.elapsed().as_secs_f64();
    let io_after = readings::disk_bytes();
    let io_seconds = io_started.elapsed().as_secs_f64().max(0.05);
    let memory = memory();
    let mut disks: Vec<Disk> = ["/"]
        .into_iter()
        .filter_map(disk)
        .collect();
    let network = network(&net_after);
    let (health_score, health_message) = score(&cpu, &memory, &disks);
    let slow = slow.join().unwrap_or_default();

    if let Some(root) = disks.first_mut() {
        (root.smart_status, root.device) = slow.root_disk.clone();
    }
    let mut battery = battery();
    if let (Some(battery), Some(details)) = (battery.as_mut(), slow.battery.as_ref()) {
        battery.cycle_count = Some(details.cycle_count);
        battery.capacity_percent = Some(details.capacity_percent).filter(|percent| *percent > 0);
        if battery.condition.is_none() && !details.condition.is_empty() {
            battery.condition = Some(details.condition.clone());
        }
        if battery.minutes_remaining.is_none() {
            battery.minutes_remaining = details.minutes_to_empty;
        }
    }
    let readings = Readings {
        model: slow.hardware.model,
        chip: slow.hardware.chip,
        refresh_rate: slow.hardware.refresh_rate,
        physical_cores: sysctl_u64("hw.physicalcpu").unwrap_or(0) as usize,
        performance_cores: sysctl_u64("hw.perflevel0.physicalcpu").unwrap_or(0) as usize,
        efficiency_cores: sysctl_u64("hw.perflevel1.physicalcpu").unwrap_or(0) as usize,
        gpus: slow.gpus,
        thermal: slow.thermal,
        sensors: slow.sensors,
        interfaces: interface_rates(&net_before, &net_after, net_seconds, &slow.routed),
        disk_read_per_second: io_after.0.saturating_sub(io_before.0) as f64 / io_seconds,
        disk_write_per_second: io_after.1.saturating_sub(io_before.1) as f64 / io_seconds,
        proxy: slow.proxy,
        bluetooth: slow.bluetooth,
        trash_bytes: slow.trash.0,
        trash_approximate: slow.trash.1,
    };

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
        battery,
        top_processes: top_processes(5),
        readings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full memory is reported as how full it is; "pressure" is left to
    /// macOS's own reading, which the Memory row shows.
    #[test]
    fn full_memory_is_not_called_pressure() {
        let memory = Memory { used_percent: 71.0, pressure: "normal".to_string(), ..Memory::default() };
        let (score, message) = score(&Cpu::default(), &memory, &[]);
        assert_eq!(message, "Memory is 71% used.");
        assert!(score < 100);
        let memory = Memory { used_percent: 40.0, pressure: "warning".to_string(), ..Memory::default() };
        assert_eq!(score_message(&memory), "macOS reports memory pressure.");
    }

    fn score_message(memory: &Memory) -> String {
        score(&Cpu::default(), memory, &[]).1
    }

    fn counters(name: &str, received: u64, sent: u64, address: &str) -> readings::InterfaceCounters {
        readings::InterfaceCounters { name: name.to_string(), received, sent, address: address.to_string(), up: true }
    }

    /// Speeds over the window; AirDrop, bridges and idle spare ports are
    /// left out, the routed tunnel is kept and listed first.
    #[test]
    fn interface_speeds_keep_the_routed_one_first() {
        let before = vec![counters("en0", 1_000, 500, "10.0.0.2"), counters("awdl0", 0, 0, ""), counters("en3", 0, 0, ""), counters("utun4", 0, 0, "")];
        let after = vec![counters("en0", 3_000, 1_500, "10.0.0.2"), counters("awdl0", 900, 900, ""), counters("en3", 0, 0, ""), counters("utun4", 100, 100, "")];
        let rows = interface_rates(&before, &after, 2.0, "utun4");
        let names: Vec<&str> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, vec!["utun4", "en0"]);
        assert_eq!(rows[1].received_per_second, 1_000.0);
        assert_eq!(rows[1].sent_per_second, 500.0);
        assert!(rows[0].default_route);
    }

    #[test]
    fn mole_json_carries_the_readings() {
        let mut report = Status::default();
        report.readings.model = "MacBook Air".into();
        report.readings.thermal.gpu_celsius = 60.0;
        report.readings.thermal.fan_rpm = vec![1200.0, 1300.0];
        report.readings.interfaces = vec![Interface { name: "en0".into(), received_per_second: 1_048_576.0, ..Interface::default() }];
        report.readings.bluetooth = vec![readings::BluetoothDevice { name: "Mouse".into(), connected: true, battery: "55%".into(), kind: String::new() }];
        let json = mole_json(&report, 100.0, "5m", true);
        assert_eq!(json["hardware"]["model"], "MacBook Air");
        assert_eq!(json["thermal"]["gpu_temp"], 60.0);
        assert_eq!(json["thermal"]["fan_count"], 2);
        assert_eq!(json["thermal"]["fan_speed"], 1200);
        assert_eq!(json["network"][0]["rx_rate_mbs"], 1.0);
        assert_eq!(json["bluetooth"][0]["battery"], "55%");
        assert_eq!(network_totals(&report), (1.0, 0.0));
    }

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
            ..Disk::default()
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

/// Mole's uptime wording: "3d 4h", "5h 12m", "42m".
fn uptime_text(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86_400, (seconds % 86_400) / 3_600, (seconds % 3_600) / 60);
    if days > 0 {
        format!("{}d {}h", days, hours)
    } else if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m", minutes)
    }
}

/// The report in Mole's `mo status --json` shape, so scripts written for
/// Mole read it unchanged. Rates are Mole's MB/s (MiB per second); the CPU
/// and GPU temperatures, which Mole leaves at 0, are filled when the Mac
/// reports them. `window` and `threshold` are the process watch settings.
/// Total network speed in MB/s for Mole's `network_history`: the routed
/// tunnel's alone when traffic leaves through a VPN, else every interface's.
pub fn network_totals(report: &Status) -> (f64, f64) {
    const MIB: f64 = 1_048_576.0;
    let interfaces = &report.readings.interfaces;
    let tunnel = interfaces.iter().find(|interface| interface.default_route && readings::is_tunnel(&interface.name));
    let (received, sent) = match tunnel {
        Some(interface) => (interface.received_per_second, interface.sent_per_second),
        None => interfaces.iter().fold((0.0, 0.0), |(received, sent), interface| (received + interface.received_per_second, sent + interface.sent_per_second)),
    };
    (received / MIB, sent / MIB)
}

pub fn mole_json(report: &Status, threshold: f64, window: &str, alerts_on: bool) -> serde_json::Value {
    const MIB: f64 = 1_048_576.0;
    let memory = &report.memory;
    let readings = &report.readings;
    let thermal = &readings.thermal;
    let total_ram = memory.total_bytes as f64 / 1_073_741_824.0;
    let battery = report.battery.as_ref().filter(|battery| battery.present).map(|battery| {
        serde_json::json!({
            "percent": battery.percent as f64,
            "status": if battery.charging { "charging" } else if battery.on_ac { "charged" } else { "discharging" },
            "time_left": battery.minutes_remaining.map(|minutes| format!("{}:{:02}", minutes / 60, minutes % 60)).unwrap_or_default(),
            "health": battery.condition.clone().unwrap_or_default(),
            "cycle_count": battery.cycle_count.unwrap_or(0),
            "capacity": battery.capacity_percent.unwrap_or(0),
        })
    });
    serde_json::json!({
        "collected_at": report.collected_at,
        "host": report.hostname,
        "platform": report.platform,
        "uptime": uptime_text(report.uptime_seconds),
        "uptime_seconds": report.uptime_seconds,
        "procs": report.processes,
        "hardware": {
            "model": readings.model,
            "cpu_model": readings.chip,
            "total_ram": format!("{:.0}GB", total_ram),
            "disk_size": report.disks.first().map(|disk| format!("{:.0}GB", disk.total_bytes as f64 / 1e9)).unwrap_or_default(),
            "os_version": report.platform,
            "refresh_rate": readings.refresh_rate,
        },
        "health_score": report.health_score,
        "health_score_msg": report.health_message,
        "cpu": {
            "usage": report.cpu.usage_percent,
            "per_core": report.cpu.per_core,
            "per_core_estimated": false,
            "load1": report.cpu.load_average[0],
            "load5": report.cpu.load_average[1],
            "load15": report.cpu.load_average[2],
            "core_count": if readings.physical_cores > 0 { readings.physical_cores } else { report.cpu.cores },
            "logical_cpu": report.cpu.cores,
            "p_core_count": readings.performance_cores,
            "e_core_count": readings.efficiency_cores,
        },
        "gpu": readings.gpus.iter().map(|gpu| serde_json::json!({
            "name": gpu.name,
            "usage": gpu.usage_percent,
            "memory_used": gpu.memory_used_bytes as f64 / MIB,
            "memory_total": gpu.memory_total_bytes as f64 / MIB,
            "core_count": gpu.cores,
            "note": gpu.kind_text(),
        })).collect::<Vec<_>>(),
        "memory": {
            "used": memory.used_bytes,
            "total": memory.total_bytes,
            "available": memory.free_bytes,
            "used_percent": memory.used_percent,
            "swap_used": memory.swap_used_bytes,
            "swap_total": memory.swap_total_bytes,
            "cached": 0,
            "pressure": memory.pressure.to_lowercase(),
        },
        "disks": report.disks.iter().map(|disk| serde_json::json!({
            "mount": disk.mount,
            "device": disk.device,
            "used": disk.used_bytes,
            "total": disk.total_bytes,
            "used_percent": disk.used_percent,
            "fstype": "apfs",
            "external": disk.mount.starts_with("/Volumes/"),
            "smart_status": disk.smart_status,
        })).collect::<Vec<_>>(),
        "trash_size": readings.trash_bytes,
        "trash_approx": readings.trash_approximate,
        "disk_io": { "read_rate": readings.disk_read_per_second / MIB, "write_rate": readings.disk_write_per_second / MIB },
        "network": readings.interfaces.iter().map(|interface| serde_json::json!({
            "name": interface.name,
            "rx_rate_mbs": interface.received_per_second / MIB,
            "tx_rate_mbs": interface.sent_per_second / MIB,
            "ip": interface.ip,
        })).collect::<Vec<_>>(),
        "network_history": { "rx_history": [], "tx_history": [] },
        "proxy": { "enabled": readings.proxy.enabled, "type": readings.proxy.kind, "host": readings.proxy.host },
        "batteries": battery.into_iter().collect::<Vec<_>>(),
        "thermal": {
            "cpu_temp": thermal.cpu_celsius,
            "gpu_temp": thermal.gpu_celsius,
            "battery_temp": thermal.battery_celsius,
            "fan_speed": thermal.fan_rpm.first().copied().unwrap_or(0.0).round() as i64,
            "fan_count": thermal.fan_rpm.len(),
            "system_power": thermal.system_watts,
            "adapter_power": thermal.adapter_watts,
            "battery_power": thermal.battery_watts,
        },
        "sensors": readings.sensors.iter().map(|sensor| serde_json::json!({
            "label": sensor.name, "value": sensor.celsius, "unit": "°C", "note": "",
        })).collect::<Vec<_>>(),
        "bluetooth": readings.bluetooth.iter().map(|device| serde_json::json!({
            "name": device.name, "connected": device.connected, "battery": device.battery,
        })).collect::<Vec<_>>(),
        "top_processes": report.top_processes.iter().map(|process| serde_json::json!({
            "pid": process.pid,
            "ppid": 0,
            "name": process.name,
            "command": process.name,
            "cpu": process.cpu,
            "memory": if memory.total_bytes > 0 { process.memory_bytes as f64 * 100.0 / memory.total_bytes as f64 } else { 0.0 },
            "memory_bytes": process.memory_bytes,
        })).collect::<Vec<_>>(),
        "zombie_parents": [],
        "process_watch": { "enabled": alerts_on, "cpu_threshold": threshold, "window": window },
        "process_alerts": [],
    })
}
