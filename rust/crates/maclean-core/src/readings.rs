//! Hardware readings for `status`: temperature sensors, fans and power, GPU
//! use, per-interface network and disk counters, Bluetooth devices, the
//! proxy, battery health and the Mac's model. Each reading is read-only and
//! needs no administrator rights; one that is not available is empty.
//!
//! The quick ones come straight from IOKit and sysctl. The slow ones
//! (`system_profiler` for the model, displays and Bluetooth, `diskutil` for
//! SMART) are kept in a small cache file, so a repeated or watched `status`
//! does not run them every time.

use crate::process_runner;
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::time::Duration;

// MARK: - CoreFoundation and IOKit

type CFTypeRef = *const c_void;
type CFIndex = isize;

#[repr(C)]
struct CFDictionaryCallBacks {
    _private: [u8; 0],
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeDictionaryKeyCallBacks: CFDictionaryCallBacks;
    static kCFTypeDictionaryValueCallBacks: CFDictionaryCallBacks;
    fn CFRelease(value: CFTypeRef);
    fn CFStringCreateWithCString(allocator: CFTypeRef, text: *const c_char, encoding: u32) -> CFTypeRef;
    fn CFStringGetCString(value: CFTypeRef, buffer: *mut c_char, size: CFIndex, encoding: u32) -> bool;
    fn CFStringGetTypeID() -> usize;
    fn CFGetTypeID(value: CFTypeRef) -> usize;
    // Declared as in duplicates.rs, which links the same symbols.
    fn CFNumberCreate(allocator: *const c_void, kind: i32, value: *const c_void) -> *const c_void;
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        count: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> *const c_void;
    fn CFArrayGetCount(array: CFTypeRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(array: CFTypeRef, index: CFIndex) -> CFTypeRef;
}

const UTF8: u32 = 0x0800_0100;
const CF_NUMBER_SINT32: i32 = 3;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    // The HID event system: how macOS's own tools read temperature sensors
    // without administrator rights.
    fn IOHIDEventSystemClientCreate(allocator: CFTypeRef) -> CFTypeRef;
    fn IOHIDEventSystemClientSetMatching(client: CFTypeRef, matching: CFTypeRef) -> i32;
    fn IOHIDEventSystemClientCopyServices(client: CFTypeRef) -> CFTypeRef;
    fn IOHIDServiceClientCopyProperty(service: CFTypeRef, key: CFTypeRef) -> CFTypeRef;
    fn IOHIDServiceClientCopyEvent(service: CFTypeRef, kind: i64, options: i32, timestamp: i64) -> CFTypeRef;
    fn IOHIDEventGetFloatValue(event: CFTypeRef, field: i32) -> f64;

    fn IOServiceMatching(name: *const c_char) -> CFTypeRef;
    fn IOServiceGetMatchingService(main_port: u32, matching: CFTypeRef) -> u32;
    fn IOServiceOpen(service: u32, task: u32, kind: u32, connection: *mut u32) -> i32;
    fn IOServiceClose(connection: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOConnectCallStructMethod(
        connection: u32,
        selector: u32,
        input: *const c_void,
        input_size: usize,
        output: *mut c_void,
        output_size: *mut usize,
    ) -> i32;
}

struct Owned(CFTypeRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn cf_string(text: &str) -> Owned {
    let text = CString::new(text).unwrap_or_default();
    Owned(unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF8) })
}

fn cf_number(value: i32) -> Owned {
    Owned(unsafe { CFNumberCreate(std::ptr::null(), CF_NUMBER_SINT32, &value as *const i32 as *const c_void) })
}

fn rust_string(value: CFTypeRef) -> Option<String> {
    if value.is_null() || unsafe { CFGetTypeID(value) != CFStringGetTypeID() } {
        return None;
    }
    let mut buffer = [0 as c_char; 256];
    unsafe { CFStringGetCString(value, buffer.as_mut_ptr(), buffer.len() as CFIndex, UTF8) }
        .then(|| unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy().into_owned())
}

// MARK: - Temperature sensors

/// One temperature sensor, as macOS names it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sensor {
    pub name: String,
    pub celsius: f64,
}

/// Every temperature sensor the HID event system lists, with a plausible
/// reading. Apple silicon names them ("PMU tdie3", "gas gauge battery");
/// Intel Macs list fewer.
pub fn temperature_sensors() -> Vec<Sensor> {
    const TEMPERATURE_EVENT: i64 = 15;
    let mut sensors = Vec::new();
    unsafe {
        let client = Owned(IOHIDEventSystemClientCreate(std::ptr::null()));
        if client.0.is_null() {
            return sensors;
        }
        // Apple's vendor page and its temperature usage.
        let keys = [cf_string("PrimaryUsagePage"), cf_string("PrimaryUsage")];
        let values = [cf_number(0xff00), cf_number(5)];
        let key_refs: Vec<CFTypeRef> = keys.iter().map(|key| key.0).collect();
        let value_refs: Vec<CFTypeRef> = values.iter().map(|value| value.0).collect();
        let matching = Owned(CFDictionaryCreate(
            std::ptr::null(),
            key_refs.as_ptr(),
            value_refs.as_ptr(),
            2,
            &kCFTypeDictionaryKeyCallBacks as *const CFDictionaryCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const CFDictionaryCallBacks as *const c_void,
        ));
        IOHIDEventSystemClientSetMatching(client.0, matching.0);
        let services = Owned(IOHIDEventSystemClientCopyServices(client.0));
        if services.0.is_null() {
            return sensors;
        }
        let product = cf_string("Product");
        for index in 0..CFArrayGetCount(services.0) {
            let service = CFArrayGetValueAtIndex(services.0, index);
            let name = Owned(IOHIDServiceClientCopyProperty(service, product.0));
            let Some(name) = rust_string(name.0) else { continue };
            let event = Owned(IOHIDServiceClientCopyEvent(service, TEMPERATURE_EVENT, 0, 0));
            if event.0.is_null() {
                continue;
            }
            let celsius = IOHIDEventGetFloatValue(event.0, (TEMPERATURE_EVENT << 16) as i32);
            if celsius.is_finite() && celsius > 0.0 && celsius < 150.0 {
                sensors.push(Sensor { name, celsius });
            }
        }
    }
    sensors.sort_by(|left, right| left.name.cmp(&right.name));
    sensors.dedup_by(|left, right| left.name == right.name);
    sensors
}

fn average(values: impl Iterator<Item = f64>) -> f64 {
    let (sum, count) = values.fold((0.0, 0usize), |(sum, count), value| (sum + value, count + 1));
    if count == 0 { 0.0 } else { sum / count as f64 }
}

/// CPU, GPU and battery temperatures from the sensor list: the CPU is the
/// average of its die or cluster sensors, the hottest when only one kind
/// is there.
pub fn summarize_temperatures(sensors: &[Sensor]) -> (f64, f64, f64) {
    let named = |patterns: &[&str]| {
        sensors
            .iter()
            .filter(|sensor| {
                let lower = sensor.name.to_lowercase();
                patterns.iter().any(|pattern| lower.contains(pattern))
            })
            .map(|sensor| sensor.celsius)
            .collect::<Vec<f64>>()
    };
    let mut cpu = named(&["tdie", "pacc", "eacc", "cpu"]);
    if cpu.is_empty() {
        cpu = named(&["soc", "tdev"]);
    }
    let gpu = named(&["gpu"]);
    let battery = named(&["battery", "gas gauge"]);
    (average(cpu.into_iter()), average(gpu.into_iter()), average(battery.into_iter()))
}

// MARK: - SMC: fans and system power

/// The AppleSMC parameter block for a read-only key query (80 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct SmcParameters {
    key: u32,
    version: [u8; 6],
    _pad0: [u8; 2],
    power_limits: [u8; 16],
    data_size: u32,
    data_type: u32,
    attributes: u8,
    _pad1: [u8; 3],
    result: u8,
    status: u8,
    command: u8,
    _pad2: u8,
    data32: u32,
    bytes: [u8; 32],
}

const _: () = assert!(std::mem::size_of::<SmcParameters>() == 80);

impl SmcParameters {
    fn empty() -> SmcParameters {
        unsafe { std::mem::zeroed() }
    }
}

fn four_cc(text: &str) -> u32 {
    text.bytes().take(4).fold(0u32, |value, byte| (value << 8) | byte as u32)
}

/// A read-only connection to the System Management Controller.
pub struct Smc {
    connection: u32,
}

impl Smc {
    pub fn open() -> Option<Smc> {
        let name = CString::new("AppleSMC").ok()?;
        // IOServiceMatching's dictionary is consumed by the lookup.
        unsafe {
            let service = IOServiceGetMatchingService(0, IOServiceMatching(name.as_ptr()));
            if service == 0 {
                return None;
            }
            let mut connection = 0u32;
            let status = IOServiceOpen(service, libc_mach_task_self(), 0, &mut connection);
            IOObjectRelease(service);
            (status == 0).then_some(Smc { connection })
        }
    }

    fn call(&self, input: &SmcParameters) -> Option<SmcParameters> {
        let mut output = SmcParameters::empty();
        let mut size = std::mem::size_of::<SmcParameters>();
        let status = unsafe {
            IOConnectCallStructMethod(
                self.connection,
                2,
                input as *const SmcParameters as *const c_void,
                std::mem::size_of::<SmcParameters>(),
                &mut output as *mut SmcParameters as *mut c_void,
                &mut size,
            )
        };
        (status == 0 && output.result == 0).then_some(output)
    }

    /// A key's value as a number, for the types fans and power use.
    pub fn read(&self, key: &str) -> Option<f64> {
        let mut input = SmcParameters::empty();
        input.key = four_cc(key);
        input.command = 9; // key information
        let info = self.call(&input)?;
        input.data_size = info.data_size;
        input.command = 5; // read
        let value = self.call(&input)?;
        decode(&info.data_type.to_be_bytes(), &value.bytes[..(info.data_size as usize).min(32)])
    }
}

impl Smc {
    /// Every key whose name starts with `prefix` ("Tg" for GPU temperatures).
    pub fn keys_with_prefix(&self, prefix: &str) -> Vec<String> {
        let mut input = SmcParameters::empty();
        input.key = four_cc("#KEY");
        input.command = 9;
        let Some(info) = self.call(&input) else { return Vec::new() };
        input.data_size = info.data_size;
        input.command = 5;
        let Some(count) = self.call(&input).map(|value| u32::from_be_bytes([value.bytes[0], value.bytes[1], value.bytes[2], value.bytes[3]])) else {
            return Vec::new();
        };
        let mut keys = Vec::new();
        for index in 0..count.min(4_096) {
            let mut by_index = SmcParameters::empty();
            by_index.command = 8; // key at index
            by_index.data32 = index;
            if let Some(found) = self.call(&by_index) {
                let name = String::from_utf8_lossy(&found.key.to_be_bytes()).into_owned();
                if name.starts_with(prefix) {
                    keys.push(name);
                }
            }
        }
        keys
    }
}

impl Drop for Smc {
    fn drop(&mut self) {
        unsafe { IOServiceClose(self.connection) };
    }
}

fn libc_mach_task_self() -> u32 {
    extern "C" {
        static mach_task_self_: u32;
    }
    unsafe { mach_task_self_ }
}

/// SMC values by their four-letter type.
fn decode(kind: &[u8; 4], bytes: &[u8]) -> Option<f64> {
    let be16 = || bytes.get(..2).map(|raw| u16::from_be_bytes([raw[0], raw[1]]));
    match kind {
        b"flt " => bytes.get(..4).map(|raw| f32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as f64),
        b"fpe2" => be16().map(|raw| raw as f64 / 4.0),
        b"sp78" => be16().map(|raw| raw as i16 as f64 / 256.0),
        b"ui8 " => bytes.first().map(|raw| *raw as f64),
        b"ui16" => be16().map(|raw| raw as f64),
        b"ui32" => bytes.get(..4).map(|raw| u32::from_be_bytes([raw[0], raw[1], raw[2], raw[3]]) as f64),
        _ => None,
    }
}

/// CPU and GPU temperatures from the SMC: the average of the CPU core
/// (`Tp…` performance, `Te…` efficiency, `TC…` on Intel) and GPU (`Tg…`)
/// sensors. Listing the keys walks the whole
/// SMC, so the names are kept for a day and each run only reads them.
pub fn smc_temperatures(smc: &Smc) -> (f64, f64) {
    let names: (Vec<String>, Vec<String>) = cached("smc-cpu-gpu-keys", 86_400, || {
        let mut cpu = smc.keys_with_prefix("Tp");
        cpu.extend(smc.keys_with_prefix("Te"));
        cpu.extend(smc.keys_with_prefix("TC").into_iter().filter(|key| key.as_bytes().get(2).map_or(false, u8::is_ascii_digit)));
        (cpu, smc.keys_with_prefix("Tg"))
    });
    let read = |keys: &[String]| average(keys.iter().filter_map(|key| smc.read(key)).filter(|celsius| *celsius > 5.0 && *celsius < 150.0));
    (read(&names.0), read(&names.1))
}

/// Fan speeds in RPM, one per fan; empty on a fanless Mac.
pub fn fan_speeds(smc: &Smc) -> Vec<f64> {
    let count = smc.read("FNum").unwrap_or(0.0).clamp(0.0, 8.0) as usize;
    (0..count).filter_map(|index| smc.read(&format!("F{}Ac", index))).filter(|rpm| rpm.is_finite() && *rpm >= 0.0).collect()
}

/// The whole Mac's power draw in watts, when the SMC reports it.
pub fn system_watts(smc: &Smc) -> Option<f64> {
    smc.read("PSTR").filter(|watts| watts.is_finite() && *watts > 0.0 && *watts < 2_000.0)
}

// MARK: - Network interfaces

/// Byte counters and the IPv4 address of one network interface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InterfaceCounters {
    pub name: String,
    pub received: u64,
    pub sent: u64,
    pub address: String,
    pub up: bool,
}

/// Every interface but loopback, with 64-bit counters (the 32-bit ones in
/// `getifaddrs` wrap at 4 GB).
pub fn interfaces() -> Vec<InterfaceCounters> {
    let mut mib = [libc::CTL_NET, libc::PF_ROUTE, 0, 0, libc::NET_RT_IFLIST2, 0];
    let mut size: libc::size_t = 0;
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 6, std::ptr::null_mut(), &mut size, std::ptr::null_mut(), 0) } != 0 {
        return Vec::new();
    }
    let mut buffer = vec![0u8; size];
    if unsafe { libc::sysctl(mib.as_mut_ptr(), 6, buffer.as_mut_ptr() as *mut c_void, &mut size, std::ptr::null_mut(), 0) } != 0 {
        return Vec::new();
    }
    buffer.truncate(size);
    let addresses = ipv4_addresses();
    let mut found = Vec::new();
    let mut offset = 0usize;
    while offset + std::mem::size_of::<libc::if_msghdr>() <= buffer.len() {
        let header = unsafe { std::ptr::read_unaligned(buffer.as_ptr().add(offset) as *const libc::if_msghdr) };
        let length = header.ifm_msglen as usize;
        if length == 0 {
            break;
        }
        if header.ifm_type as i32 == libc::RTM_IFINFO2 && offset + std::mem::size_of::<libc::if_msghdr2>() <= buffer.len() {
            let message = unsafe { std::ptr::read_unaligned(buffer.as_ptr().add(offset) as *const libc::if_msghdr2) };
            let mut name = [0 as c_char; libc::IF_NAMESIZE];
            let named = unsafe { !libc::if_indextoname(message.ifm_index as u32, name.as_mut_ptr()).is_null() };
            if named {
                let name = unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy().into_owned();
                if !name.starts_with("lo") {
                    found.push(InterfaceCounters {
                        address: addresses.get(&name).cloned().unwrap_or_default(),
                        received: message.ifm_data.ifi_ibytes,
                        sent: message.ifm_data.ifi_obytes,
                        up: message.ifm_flags & libc::IFF_UP != 0,
                        name,
                    });
                }
            }
        }
        offset += length;
    }
    found.sort_by(|left, right| left.name.cmp(&right.name));
    found
}

fn ipv4_addresses() -> HashMap<String, String> {
    let mut addresses = HashMap::new();
    let mut pointer: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut pointer) } != 0 {
        return addresses;
    }
    let mut cursor = pointer;
    while !cursor.is_null() {
        let entry = unsafe { &*cursor };
        if !entry.ifa_addr.is_null() && unsafe { (*entry.ifa_addr).sa_family } as i32 == libc::AF_INET {
            let name = unsafe { CStr::from_ptr(entry.ifa_name) }.to_string_lossy().into_owned();
            let address = unsafe { &*(entry.ifa_addr as *const libc::sockaddr_in) };
            let ip = std::net::Ipv4Addr::from(u32::from_be(address.sin_addr.s_addr));
            addresses.entry(name).or_insert_with(|| ip.to_string());
        }
        cursor = entry.ifa_next;
    }
    unsafe { libc::freeifaddrs(pointer) };
    addresses
}

/// Whether a VPN is connected: a tunnel interface with an IPv4 address.
/// macOS keeps several `utun` interfaces of its own, but without addresses.
/// None when the interfaces cannot be read.
pub fn vpn_active() -> Option<bool> {
    let mut pointer: *mut libc::ifaddrs = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut pointer) } != 0 {
        return None;
    }
    let mut active = false;
    let mut cursor = pointer;
    while !cursor.is_null() {
        let entry = unsafe { &*cursor };
        let up = entry.ifa_flags & libc::IFF_UP as u32 != 0;
        if up && !entry.ifa_addr.is_null() && unsafe { (*entry.ifa_addr).sa_family } as i32 == libc::AF_INET {
            let name = unsafe { CStr::from_ptr(entry.ifa_name) }.to_string_lossy();
            active |= is_tunnel(&name);
        }
        cursor = entry.ifa_next;
    }
    unsafe { libc::freeifaddrs(pointer) };
    Some(active)
}

/// VPN and tunnel interfaces, which carry traffic already counted on Wi-Fi
/// or Ethernet.
pub fn is_tunnel(name: &str) -> bool {
    ["utun", "ipsec", "ppp", "tun", "tap"].iter().any(|prefix| name.starts_with(prefix))
}

/// Interfaces macOS keeps for itself (AirDrop, Thunderbolt bridges, USB
/// host ports, the 6to4 and gif stubs): listed only when they carry the
/// default route.
pub fn is_internal(name: &str) -> bool {
    ["lo", "awdl", "llw", "bridge", "gif", "stf", "XHC", "xhc", "anpi", "ap", "nan"].iter().any(|prefix| name.starts_with(prefix))
}

/// The interface the default route leaves by ("en0"), or empty offline.
pub fn default_route_interface() -> String {
    let arguments: Vec<String> = ["-n", "get", "default"].iter().map(|argument| argument.to_string()).collect();
    let result = process_runner::run("/sbin/route", &arguments, crate::timeouts::quick_detect(Duration::from_secs(2)));
    result
        .stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("interface:").map(|name| name.trim().to_string()))
        .unwrap_or_default()
}

// MARK: - Trash

/// The size of the files in `folder`, stopping at `deadline`; the flag is
/// true when the walk ran out of time and the size is a lower bound.
pub fn folder_size(folder: &std::path::Path, deadline: std::time::Instant) -> (u64, bool) {
    let mut total = 0u64;
    let mut pending = vec![folder.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else { continue };
        for entry in entries.flatten() {
            if std::time::Instant::now() >= deadline {
                return (total, true);
            }
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                total += entry.metadata().map(|metadata| metadata.len()).unwrap_or(0);
            }
        }
    }
    (total, false)
}

// MARK: - Registry readings through ioreg

fn ioreg(arguments: &[&str]) -> Vec<plist::Dictionary> {
    let mut all = vec!["-a".to_string()];
    all.extend(arguments.iter().map(|argument| argument.to_string()));
    let result = process_runner::run("/usr/sbin/ioreg", &all, crate::timeouts::short_query(Duration::from_secs(3)));
    if result.status != 0 {
        return Vec::new();
    }
    match plist::Value::from_reader_xml(result.stdout.as_bytes()) {
        Ok(plist::Value::Array(items)) => items.into_iter().filter_map(|item| item.into_dictionary()).collect(),
        _ => Vec::new(),
    }
}

fn number(dictionary: &plist::Dictionary, key: &str) -> Option<f64> {
    match dictionary.get(key)? {
        plist::Value::Integer(value) => value.as_signed().map(|value| value as f64).or_else(|| value.as_unsigned().map(|value| value as f64)),
        plist::Value::Real(value) => Some(*value),
        _ => None,
    }
}

/// Where a GPU's memory lives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GpuMemory {
    /// Apple silicon: CPU and GPU share one pool, the Mac's RAM.
    Unified,
    /// An Intel graphics chip borrowing part of the RAM.
    Shared,
    /// A graphics card with its own VRAM.
    Dedicated,
    #[default]
    Unknown,
}

/// One GPU's use from its accelerator's registry entry.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub name: String,
    pub usage_percent: f64,
    /// Memory the GPU is using now ("In use system memory").
    pub memory_used_bytes: u64,
    /// Memory the GPU has set aside, used or not ("Alloc system memory").
    pub memory_allocated_bytes: u64,
    /// The pool it draws from: the RAM for unified and shared memory, the
    /// card's VRAM for a dedicated one; 0 when unknown.
    pub memory_total_bytes: u64,
    pub cores: u32,
    /// Built into the chip rather than a separate card.
    pub integrated: bool,
    pub memory: GpuMemory,
}

/// The RAM installed, from `hw.memsize`.
fn installed_memory() -> u64 {
    let mut value: u64 = 0;
    let mut size = std::mem::size_of::<u64>();
    let name = std::ffi::CString::new("hw.memsize").expect("no NUL");
    let status = unsafe { libc::sysctlbyname(name.as_ptr(), &mut value as *mut u64 as *mut libc::c_void, &mut size, std::ptr::null_mut(), 0) };
    if status == 0 { value } else { 0 }
}

/// Reads the kind of GPU from its accelerator driver's class: Apple's AGX
/// drivers run the GPU built into Apple silicon, Intel's run a graphics chip
/// in the CPU, and anything else (AMD, NVIDIA) is a card with its own VRAM.
fn gpu_memory_kind(io_class: &str) -> GpuMemory {
    if io_class.starts_with("AGX") {
        GpuMemory::Unified
    } else if io_class.contains("Intel") {
        GpuMemory::Shared
    } else if io_class.is_empty() {
        GpuMemory::Unknown
    } else {
        GpuMemory::Dedicated
    }
}

pub fn gpus() -> Vec<Gpu> {
    let ram = installed_memory();
    ioreg(&["-r", "-d", "1", "-c", "IOAccelerator"])
        .iter()
        .map(|entry| gpu_from_entry(entry, ram))
        .collect()
}

fn gpu_from_entry(entry: &plist::Dictionary, ram: u64) -> Gpu {
    let statistics = entry.get("PerformanceStatistics").and_then(|value| value.as_dictionary());
    let stat = |key: &str| statistics.and_then(|statistics| number(statistics, key)).unwrap_or(0.0).max(0.0) as u64;
    let memory = gpu_memory_kind(entry.get("IOClass").and_then(|value| value.as_string()).unwrap_or(""));
    let vram = number(entry, "VRAM,totalMB").map(|megabytes| megabytes.max(0.0) as u64 * 1_048_576).unwrap_or(0);
    Gpu {
        name: entry
            .get("model")
            .and_then(|value| value.as_string().map(str::to_string).or_else(|| value.as_data().map(|data| String::from_utf8_lossy(data).trim_end_matches('\0').to_string())))
            .unwrap_or_else(|| "GPU".to_string()),
        usage_percent: statistics.and_then(|statistics| number(statistics, "Device Utilization %")).unwrap_or(0.0).clamp(0.0, 100.0),
        memory_used_bytes: stat("In use system memory"),
        memory_allocated_bytes: stat("Alloc system memory"),
        memory_total_bytes: match memory {
            GpuMemory::Unified | GpuMemory::Shared => ram,
            GpuMemory::Dedicated => vram,
            GpuMemory::Unknown => 0,
        },
        cores: number(entry, "gpu-core-count").unwrap_or(0.0) as u32,
        integrated: matches!(memory, GpuMemory::Unified | GpuMemory::Shared),
        memory,
    }
}

impl Gpu {
    /// "integrated · unified memory", for Mole's `note` field and the screens.
    pub fn kind_text(&self) -> &'static str {
        match self.memory {
            GpuMemory::Unified => "integrated · unified memory",
            GpuMemory::Shared => "integrated · shared memory",
            GpuMemory::Dedicated => "dedicated",
            GpuMemory::Unknown => "",
        }
    }
}

/// Bytes read and written by every disk since boot.
pub fn disk_bytes() -> (u64, u64) {
    ioreg(&["-r", "-c", "IOBlockStorageDriver", "-d", "1"]).iter().fold((0, 0), |(read, written), entry| {
        let statistics = entry.get("Statistics").and_then(|value| value.as_dictionary());
        let stat = |key: &str| statistics.and_then(|statistics| number(statistics, key)).unwrap_or(0.0) as u64;
        (read + stat("Bytes (Read)"), written + stat("Bytes (Write)"))
    })
}

/// Battery health and power from the smart battery's registry entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatteryDetails {
    pub cycle_count: i64,
    /// Full charge now as a share of the design capacity.
    pub capacity_percent: i64,
    pub minutes_to_empty: Option<i64>,
    /// "Good", "Service Recommended", …; empty when unknown.
    pub condition: String,
    pub system_watts: f64,
    pub adapter_watts: f64,
    /// Positive while the battery discharges.
    pub battery_watts: f64,
    pub celsius: f64,
}

pub fn battery_details() -> Option<BatteryDetails> {
    let entry = ioreg(&["-r", "-n", "AppleSmartBattery"]).into_iter().next()?;
    if entry.get("BatteryInstalled").and_then(|value| value.as_boolean()) == Some(false) {
        return None;
    }
    // macOS's own "Maximum Capacity" first; the registry's charge figures
    // (kept under BatteryData) when System Information has none.
    let data = entry.get("BatteryData").and_then(|value| value.as_dictionary());
    let either = |key: &str| number(&entry, key).or_else(|| data.and_then(|data| number(data, key)));
    let design = either("DesignCapacity").filter(|value| *value > 0.0);
    let (health_capacity, condition) = battery_health();
    let capacity = health_capacity.unwrap_or_else(|| match (either("NominalChargeCapacity").or_else(|| either("AppleRawMaxCapacity")), design) {
        (Some(max), Some(design)) => (max / design * 100.0).round().clamp(0.0, 200.0) as i64,
        _ => either("MaxCapacity").unwrap_or(0.0) as i64,
    });
    let telemetry = entry.get("PowerTelemetryData").and_then(|value| value.as_dictionary());
    let milliwatts = |key: &str| telemetry.and_then(|telemetry| number(telemetry, key)).unwrap_or(0.0) / 1000.0;
    let adapter = entry
        .get("AdapterDetails")
        .and_then(|value| value.as_dictionary())
        .and_then(|details| number(details, "Watts"))
        .unwrap_or(0.0);
    let minutes = number(&entry, "AvgTimeToEmpty").filter(|value| *value > 0.0 && *value < 65_535.0).map(|value| value as i64);
    let temperature = number(&entry, "Temperature").map(|raw| if raw > 1000.0 { raw / 100.0 } else { raw }).unwrap_or(0.0);
    Some(BatteryDetails {
        cycle_count: either("CycleCount").unwrap_or(0.0) as i64,
        capacity_percent: capacity,
        condition,
        minutes_to_empty: minutes,
        system_watts: milliwatts("SystemPowerIn"),
        adapter_watts: adapter,
        battery_watts: milliwatts("BatteryPower"),
        celsius: temperature,
    })
}

/// The battery's maximum capacity and condition as System Information shows
/// them; refreshed hourly.
fn battery_health() -> (Option<i64>, String) {
    cached("battery-health", 3_600, || parse_battery_health(&system_profiler(&["SPPowerDataType"])))
}

pub fn parse_battery_health(json: &serde_json::Value) -> (Option<i64>, String) {
    let info = json["SPPowerDataType"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|section| &section["sppower_battery_health_info"])
        .find(|info| info.is_object());
    let Some(info) = info else { return (None, String::new()) };
    let capacity = info["sppower_battery_health_maximum_capacity"].as_str().and_then(|text| text.trim_end_matches('%').trim().parse().ok());
    (capacity, info["sppower_battery_health"].as_str().unwrap_or_default().to_string())
}

// MARK: - Proxy

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Proxy {
    pub enabled: bool,
    pub kind: String,
    pub host: String,
}

/// The system proxy (`scutil --proxy`): HTTP, HTTPS, SOCKS or a PAC file.
pub fn proxy() -> Proxy {
    let result = process_runner::run("/usr/sbin/scutil", &["--proxy".to_string()], crate::timeouts::short_query(Duration::from_secs(3)));
    parse_proxy(&result.stdout)
}

pub fn parse_proxy(text: &str) -> Proxy {
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.trim().strip_prefix(key).and_then(|rest| rest.trim_start().strip_prefix(':')).map(|rest| rest.trim().to_string()))
    };
    let on = |key: &str| value(key).as_deref() == Some("1");
    for (enable, kind, host) in [("HTTPSEnable", "HTTPS", "HTTPSProxy"), ("HTTPEnable", "HTTP", "HTTPProxy"), ("SOCKSEnable", "SOCKS", "SOCKSProxy")] {
        if on(enable) {
            let port = value(&host.replace("Proxy", "Port")).map(|port| format!(":{}", port)).unwrap_or_default();
            return Proxy { enabled: true, kind: kind.to_string(), host: format!("{}{}", value(host).unwrap_or_default(), port) };
        }
    }
    // A PAC URL that is only the macOS default (http://wpad/wpad.dat) with
    // auto-discovery is not a configured proxy.
    if on("ProxyAutoConfigEnable") {
        let url = value("ProxyAutoConfigURLString").unwrap_or_default();
        if !url.is_empty() && url != "http://wpad/wpad.dat" {
            return Proxy { enabled: true, kind: "PAC".to_string(), host: url };
        }
    }
    Proxy::default()
}

// MARK: - Cached slow readings

/// The Mac's model, chip and displays; they only change with hardware.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hardware {
    pub model: String,
    pub chip: String,
    pub refresh_rate: String,
}

/// A connected or paired Bluetooth device.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BluetoothDevice {
    pub name: String,
    pub connected: bool,
    /// "80%", or several parts ("L 70% R 80% Case 50%"); empty when unknown.
    pub battery: String,
    pub kind: String,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Cache {
    #[serde(default)]
    entries: HashMap<String, (i64, serde_json::Value)>,
}

fn cache_file() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join("Library/Caches/maclean/status-readings.json")
}

/// `compute` again only when the cached value is older than `max_age`.
fn cached<T: serde::Serialize + serde::de::DeserializeOwned>(key: &str, max_age: i64, compute: impl FnOnce() -> T) -> T {
    let file = cache_file();
    let now = crate::date::Date::now().secs;
    let mut cache: Cache = std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    if let Some((at, value)) = cache.entries.get(key) {
        if now - at < max_age {
            if let Ok(value) = serde_json::from_value(value.clone()) {
                return value;
            }
        }
    }
    let value = compute();
    if let Ok(json) = serde_json::to_value(&value) {
        // Re-read: another reading may have been saved meanwhile.
        cache = std::fs::read(&file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
        cache.entries.insert(key.to_string(), (now, json));
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec(&cache) {
            let temporary = file.with_extension(format!("{}.tmp", std::process::id()));
            if std::fs::write(&temporary, bytes).is_ok() {
                let _ = std::fs::rename(&temporary, &file);
            }
        }
    }
    value
}

fn system_profiler(kinds: &[&str]) -> serde_json::Value {
    let mut arguments = vec!["-json".to_string(), "-detailLevel".to_string(), "mini".to_string()];
    arguments.extend(kinds.iter().map(|kind| kind.to_string()));
    let result = process_runner::run("/usr/sbin/system_profiler", &arguments, crate::timeouts::medium_probe(Duration::from_secs(10)));
    serde_json::from_str(&result.stdout).unwrap_or(serde_json::Value::Null)
}

/// Model, chip and display refresh rate; refreshed once a day.
pub fn hardware() -> Hardware {
    cached("hardware", 86_400, || parse_hardware(&system_profiler(&["SPHardwareDataType", "SPDisplaysDataType"])))
}

pub fn parse_hardware(json: &serde_json::Value) -> Hardware {
    let machine = &json["SPHardwareDataType"][0];
    let text = |value: &serde_json::Value| value.as_str().unwrap_or_default().to_string();
    let chip = Some(text(&machine["chip_type"])).filter(|chip| !chip.is_empty()).unwrap_or_else(|| text(&machine["cpu_type"]));
    // The highest refresh rate among the displays: "1470 x 956 @ 60.00Hz".
    let rate = json["SPDisplaysDataType"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|gpu| gpu["spdisplays_ndrvs"].as_array().cloned().unwrap_or_default())
        .filter_map(|display| {
            let resolution = display["_spdisplays_resolution"].as_str()?.to_string();
            let hertz = resolution.split('@').nth(1)?.trim().trim_end_matches("Hz").trim().parse::<f64>().ok()?;
            Some(hertz)
        })
        .fold(0.0f64, f64::max);
    Hardware {
        model: text(&machine["machine_name"]),
        chip,
        refresh_rate: if rate > 0.0 { format!("{:.0}Hz", rate) } else { String::new() },
    }
}

/// Paired Bluetooth devices; refreshed every minute.
pub fn bluetooth() -> Vec<BluetoothDevice> {
    cached("bluetooth", 60, || parse_bluetooth(&system_profiler(&["SPBluetoothDataType"])))
}

pub fn parse_bluetooth(json: &serde_json::Value) -> Vec<BluetoothDevice> {
    let mut devices = Vec::new();
    for controller in json["SPBluetoothDataType"].as_array().into_iter().flatten() {
        for (list, connected) in [("device_connected", true), ("device_not_connected", false)] {
            for entry in controller[list].as_array().into_iter().flatten() {
                let Some(entry) = entry.as_object() else { continue };
                for (name, info) in entry {
                    let part = |key: &str| info[key].as_str().map(str::to_string);
                    let battery = match part("device_batteryLevelMain") {
                        Some(level) => level,
                        None => [("L", "device_batteryLevelLeft"), ("R", "device_batteryLevelRight"), ("Case", "device_batteryLevelCase")]
                            .iter()
                            .filter_map(|(label, key)| part(key).map(|level| format!("{} {}", label, level)))
                            .collect::<Vec<_>>()
                            .join(" "),
                    };
                    devices.push(BluetoothDevice {
                        name: name.clone(),
                        connected,
                        battery,
                        kind: part("device_minorType").unwrap_or_default(),
                    });
                }
            }
        }
    }
    devices
}

/// SMART status ("Verified") and device ("disk3s1") of the disk holding
/// `mount`; refreshed hourly.
pub fn disk_health(mount: &str) -> (String, String) {
    cached(&format!("disk:{}", mount), 3_600, || {
        let result = process_runner::run(
            "/usr/sbin/diskutil",
            &["info".to_string(), "-plist".to_string(), mount.to_string()],
            crate::timeouts::short_query(Duration::from_secs(5)),
        );
        let Ok(plist::Value::Dictionary(info)) = plist::Value::from_reader_xml(result.stdout.as_bytes()) else {
            return (String::new(), String::new());
        };
        let text = |key: &str| info.get(key).and_then(|value| value.as_string()).unwrap_or_default().to_string();
        (text("SMARTStatus"), text("DeviceIdentifier"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smc_types_decode() {
        assert_eq!(decode(b"fpe2", &[0x1f, 0x40]), Some(2000.0));
        assert_eq!(decode(b"ui8 ", &[2]), Some(2.0));
        assert_eq!(decode(b"flt ", &1234.5f32.to_le_bytes()), Some(1234.5));
        assert_eq!(decode(b"sp78", &[0x2d, 0x80]), Some(45.5));
        assert_eq!(decode(b"what", &[0]), None);
    }

    #[test]
    fn temperatures_group_by_sensor_name() {
        let sensors = vec![
            Sensor { name: "PMU tdie1".into(), celsius: 40.0 },
            Sensor { name: "PMU tdie2".into(), celsius: 50.0 },
            Sensor { name: "GPU MTR Temp Sensor1".into(), celsius: 38.0 },
            Sensor { name: "gas gauge battery".into(), celsius: 30.0 },
        ];
        assert_eq!(summarize_temperatures(&sensors), (45.0, 38.0, 30.0));
        assert_eq!(summarize_temperatures(&[]), (0.0, 0.0, 0.0));
    }

    #[test]
    fn proxies_are_read_and_the_default_pac_is_not_one() {
        let pac_default = "<dictionary> {\n  HTTPEnable : 0\n  ProxyAutoConfigEnable : 1\n  ProxyAutoConfigURLString : http://wpad/wpad.dat\n}";
        assert!(!parse_proxy(pac_default).enabled);
        let http = "<dictionary> {\n  HTTPEnable : 1\n  HTTPProxy : 10.0.0.2\n  HTTPPort : 8080\n}";
        assert_eq!(parse_proxy(http), Proxy { enabled: true, kind: "HTTP".into(), host: "10.0.0.2:8080".into() });
    }

    #[test]
    fn bluetooth_devices_and_their_batteries() {
        let json: serde_json::Value = serde_json::from_str(r#"{"SPBluetoothDataType":[{"device_connected":[{"AirPods":{"device_batteryLevelLeft":"70%","device_batteryLevelRight":"80%","device_minorType":"Headphones"}},{"Mouse":{"device_batteryLevelMain":"55%"}}],"device_not_connected":[{"iPad":{}}]}]}"#).unwrap();
        let devices = parse_bluetooth(&json);
        assert_eq!(devices.len(), 3);
        assert_eq!(devices[0].battery, "L 70% R 80%");
        assert!(devices[0].connected && !devices[2].connected);
        assert_eq!(devices[1].battery, "55%");
    }

    #[test]
    fn battery_health_reads_system_information() {
        let json: serde_json::Value = serde_json::from_str(r#"{"SPPowerDataType":[{"_name":"spbattery_information","sppower_battery_health_info":{"sppower_battery_cycle_count":431,"sppower_battery_health":"Good","sppower_battery_health_maximum_capacity":"87%"}},{"_name":"sppower_information"}]}"#).unwrap();
        assert_eq!(parse_battery_health(&json), (Some(87), "Good".to_string()));
        assert_eq!(parse_battery_health(&serde_json::Value::Null), (None, String::new()));
    }

    #[test]
    fn hardware_names_and_refresh_rate() {
        let json: serde_json::Value = serde_json::from_str(r#"{"SPHardwareDataType":[{"machine_name":"MacBook Air","chip_type":"Apple M3"}],"SPDisplaysDataType":[{"spdisplays_ndrvs":[{"_spdisplays_resolution":"1470 x 956 @ 60.00Hz"},{"_spdisplays_resolution":"2560 x 1440 @ 120.00Hz"}]}]}"#).unwrap();
        assert_eq!(parse_hardware(&json), Hardware { model: "MacBook Air".into(), chip: "Apple M3".into(), refresh_rate: "120Hz".into() });
    }

    /// The live readings on this Mac: each is empty or plausible.
    #[test]
    fn live_readings_are_plausible() {
        for sensor in temperature_sensors() {
            assert!(sensor.celsius > 0.0 && sensor.celsius < 150.0, "{:?}", sensor);
        }
        if let Some(smc) = Smc::open() {
            assert!(fan_speeds(&smc).iter().all(|rpm| *rpm < 20_000.0));
        }
        assert!(interfaces().iter().all(|interface| !interface.name.starts_with("lo")));
        for gpu in gpus() {
            assert!(gpu.usage_percent >= 0.0 && gpu.usage_percent <= 100.0);
        }
    }

    #[test]
    fn apple_silicon_gpu_reads_as_integrated_with_unified_memory() {
        let mut statistics = plist::Dictionary::new();
        statistics.insert("Device Utilization %".into(), plist::Value::Integer(27.into()));
        statistics.insert("In use system memory".into(), plist::Value::Integer(577_536_000i64.into()));
        statistics.insert("Alloc system memory".into(), plist::Value::Integer(4_686_430_208i64.into()));
        let mut entry = plist::Dictionary::new();
        entry.insert("IOClass".into(), plist::Value::String("AGXAcceleratorG15G".into()));
        entry.insert("model".into(), plist::Value::String("Apple M3".into()));
        entry.insert("gpu-core-count".into(), plist::Value::Integer(10.into()));
        entry.insert("PerformanceStatistics".into(), plist::Value::Dictionary(statistics));
        let ram = 24 * 1_073_741_824u64;
        let gpu = gpu_from_entry(&entry, ram);
        assert_eq!(gpu.memory, GpuMemory::Unified);
        assert!(gpu.integrated);
        assert_eq!(gpu.memory_total_bytes, ram);
        assert_eq!(gpu.memory_used_bytes, 577_536_000);
        assert_eq!(gpu.memory_allocated_bytes, 4_686_430_208);
        assert_eq!(gpu.cores, 10);
        assert_eq!(gpu.kind_text(), "integrated · unified memory");

        assert_eq!(gpu_memory_kind("IntelAccelerator"), GpuMemory::Shared);
        assert_eq!(gpu_memory_kind("AMDRadeonX6000_AMDNavi10GraphicsAccelerator"), GpuMemory::Dedicated);
    }
}
