import Combine
import Darwin
import Foundation
import IOKit
import IOKit.ps
import MacLeanCore
import SwiftUI

// MARK: - Snapshot types

struct CPUSample: Sendable, Equatable {
    var user: Double = 0
    var system: Double = 0
    var idle: Double = 1
    var cores: [Double] = []
    var total: Double { min(1, max(0, user + system)) }
}

struct MemorySample: Sendable, Equatable {
    var total: Int64 = Int64(ProcessInfo.processInfo.physicalMemory)
    var free: Int64 = 0
    var active: Int64 = 0
    var inactive: Int64 = 0
    var wired: Int64 = 0
    var compressed: Int64 = 0
    var appMemory: Int64 = 0
    var cached: Int64 = 0
    var swapUsed: Int64 = 0
    var swapTotal: Int64 = 0
    /// 1 normal, 2 warning, 4 critical (kern.memorystatus_vm_pressure_level).
    var pressureLevel: Int = 1
    var used: Int64 { appMemory + wired + compressed }
    var usedFraction: Double { total > 0 ? Double(used) / Double(total) : 0 }
    var pressureTitle: String {
        switch pressureLevel {
        case 4: return "Critical"
        case 2: return "Warning"
        default: return "Normal"
        }
    }
}

struct DiskSample: Sendable, Equatable {
    var total: Int64 = 0
    var available: Int64 = 0
    var availableImportant: Int64 = 0
    var readPerSec: Double = 0
    var writePerSec: Double = 0
    var totalRead: Int64 = 0
    var totalWritten: Int64 = 0
    var used: Int64 { max(0, total - available) }
    var usedFraction: Double { total > 0 ? Double(used) / Double(total) : 0 }
}

struct NetworkInterfaceSample: Sendable, Equatable, Identifiable {
    var name: String
    var rxBytes: Int64
    var txBytes: Int64
    var id: String { name }
}

struct NetworkSample: Sendable, Equatable {
    var rxPerSec: Double = 0
    var txPerSec: Double = 0
    var rxTotal: Int64 = 0
    var txTotal: Int64 = 0
    var interfaces: [NetworkInterfaceSample] = []
}

struct BatterySample: Sendable, Equatable {
    var percent: Int
    var isCharging: Bool
    var onAC: Bool
    var minutesRemaining: Int?
    var cycleCount: Int?
    var designCapacity: Int?
    var maxCapacity: Int?
    var temperatureC: Double?
    var condition: String?
    var healthFraction: Double? {
        guard let designCapacity, let maxCapacity, designCapacity > 0 else { return nil }
        return Double(maxCapacity) / Double(designCapacity)
    }
}

struct ProcessSample: Sendable, Equatable, Identifiable, Hashable {
    var pid: Int32
    var cpu: Double
    var memory: Int64
    var user: String
    var name: String
    var id: Int32 { pid }
}

struct MetricsSnapshot: Sendable, Equatable {
    var date = Date()
    var cpu = CPUSample()
    var memory = MemorySample()
    var disk = DiskSample()
    var network = NetworkSample()
    var battery: BatterySample?
    var loadAverage: [Double] = [0, 0, 0]
    var uptime: TimeInterval = ProcessInfo.processInfo.systemUptime
    var thermalState: ProcessInfo.ThermalState = .nominal
    var processCount: Int = 0

    var thermalTitle: String {
        switch thermalState {
        case .nominal: return "Nominal"
        case .fair: return "Fair"
        case .serious: return "Serious"
        case .critical: return "Critical"
        @unknown default: return "Unknown"
        }
    }

    /// 0...100 composite health used by the dashboard.
    var healthScore: Int {
        var score = 100.0
        score -= max(0, cpu.total - 0.5) * 40
        score -= max(0, memory.usedFraction - 0.7) * 60
        score -= max(0, disk.usedFraction - 0.8) * 120
        if memory.pressureLevel >= 2 { score -= 10 }
        if memory.pressureLevel >= 4 { score -= 15 }
        if thermalState == .serious { score -= 10 }
        if thermalState == .critical { score -= 20 }
        return Int(max(0, min(100, score.rounded())))
    }
}

// MARK: - Sampler (off main actor)

actor MetricsSampler {
    private var previousTicks: (user: UInt64, system: UInt64, idle: UInt64, nice: UInt64)?
    private var previousCoreTicks: [[UInt64]] = []
    private var previousNet: (rx: Int64, tx: Int64, date: Date)?
    private var previousRawNet: [String: (rx: UInt32, tx: UInt32)] = [:]
    private var netAccum: [String: (rx: Int64, tx: Int64)] = [:]
    private var previousDisk: (read: Int64, write: Int64, date: Date)?
    private var tick = 0
    private var cachedBattery: BatterySample?
    private var capacity: (total: Int64, available: Int64, important: Int64, free: Int64, readAt: TimeInterval)?

    func sample() -> MetricsSnapshot {
        var snapshot = MetricsSnapshot()
        snapshot.cpu = sampleCPU()
        snapshot.memory = sampleMemory()
        snapshot.disk = sampleDisk()
        snapshot.network = sampleNetwork()
        if tick % 10 == 0 { cachedBattery = Self.sampleBattery() }
        snapshot.battery = cachedBattery
        var loads = [Double](repeating: 0, count: 3)
        if getloadavg(&loads, 3) == 3 { snapshot.loadAverage = loads }
        snapshot.uptime = ProcessInfo.processInfo.systemUptime
        snapshot.thermalState = ProcessInfo.processInfo.thermalState
        snapshot.processCount = Self.processCount()
        tick += 1
        return snapshot
    }

    private func sampleCPU() -> CPUSample {
        var result = CPUSample()
        var info = host_cpu_load_info()
        var count = mach_msg_type_number_t(MemoryLayout<host_cpu_load_info>.stride / MemoryLayout<integer_t>.stride)
        let status = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                host_statistics(mach_host_self(), HOST_CPU_LOAD_INFO, $0, &count)
            }
        }
        if status == KERN_SUCCESS {
            let user = UInt64(info.cpu_ticks.0)
            let system = UInt64(info.cpu_ticks.1)
            let idle = UInt64(info.cpu_ticks.2)
            let nice = UInt64(info.cpu_ticks.3)
            if let prev = previousTicks {
                let du = Double(user &- prev.user) + Double(nice &- prev.nice)
                let ds = Double(system &- prev.system)
                let di = Double(idle &- prev.idle)
                let total = du + ds + di
                if total > 0 {
                    result.user = du / total
                    result.system = ds / total
                    result.idle = di / total
                }
            }
            previousTicks = (user, system, idle, nice)
        }

        var cpuCount: natural_t = 0
        var cpuInfo: processor_info_array_t?
        var cpuInfoCount: mach_msg_type_number_t = 0
        if host_processor_info(mach_host_self(), PROCESSOR_CPU_LOAD_INFO, &cpuCount, &cpuInfo, &cpuInfoCount) == KERN_SUCCESS,
           let cpuInfo {
            var current: [[UInt64]] = []
            var cores: [Double] = []
            for index in 0..<Int(cpuCount) {
                let base = Int(CPU_STATE_MAX) * index
                let ticks = [
                    UInt64(UInt32(bitPattern: cpuInfo[base + Int(CPU_STATE_USER)])),
                    UInt64(UInt32(bitPattern: cpuInfo[base + Int(CPU_STATE_SYSTEM)])),
                    UInt64(UInt32(bitPattern: cpuInfo[base + Int(CPU_STATE_IDLE)])),
                    UInt64(UInt32(bitPattern: cpuInfo[base + Int(CPU_STATE_NICE)])),
                ]
                current.append(ticks)
                if index < previousCoreTicks.count {
                    let prev = previousCoreTicks[index]
                    let busy = Double(ticks[0] &- prev[0]) + Double(ticks[1] &- prev[1]) + Double(ticks[3] &- prev[3])
                    let idle = Double(ticks[2] &- prev[2])
                    cores.append(busy + idle > 0 ? busy / (busy + idle) : 0)
                } else {
                    cores.append(0)
                }
            }
            previousCoreTicks = current
            result.cores = cores
            let size = vm_size_t(MemoryLayout<integer_t>.stride * Int(cpuInfoCount))
            vm_deallocate(mach_task_self_, vm_address_t(bitPattern: cpuInfo), size)
        }
        return result
    }

    private func sampleMemory() -> MemorySample {
        var result = MemorySample()
        var stats = vm_statistics64()
        var count = mach_msg_type_number_t(MemoryLayout<vm_statistics64>.stride / MemoryLayout<integer_t>.stride)
        let status = withUnsafeMutablePointer(to: &stats) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                host_statistics64(mach_host_self(), HOST_VM_INFO64, $0, &count)
            }
        }
        if status == KERN_SUCCESS {
            let page = Int64(sysconf(_SC_PAGESIZE))
            result.free = Int64(stats.free_count) * page
            result.active = Int64(stats.active_count) * page
            result.inactive = Int64(stats.inactive_count) * page
            result.wired = Int64(stats.wire_count) * page
            result.compressed = Int64(stats.compressor_page_count) * page
            result.appMemory = max(0, Int64(stats.internal_page_count) - Int64(stats.purgeable_count)) * page
            result.cached = (Int64(stats.external_page_count) + Int64(stats.purgeable_count)) * page
        }
        var swap = xsw_usage()
        var swapSize = MemoryLayout<xsw_usage>.size
        if sysctlbyname("vm.swapusage", &swap, &swapSize, nil, 0) == 0 {
            result.swapUsed = Int64(swap.xsu_used)
            result.swapTotal = Int64(swap.xsu_total)
        }
        var level: Int32 = 1
        var levelSize = MemoryLayout<Int32>.size
        if sysctlbyname("kern.memorystatus_vm_pressure_level", &level, &levelSize, nil, 0) == 0 {
            result.pressureLevel = Int(level)
        }
        return result
    }

    private func sampleDisk() -> DiskSample {
        var result = DiskSample()
        // "Available for important usage" makes the system work out purgeable
        // space, which takes about 25 ms. Purgeable space moves slowly, so ask
        // twice a minute and follow the free-block count in between.
        let uptime = ProcessInfo.processInfo.systemUptime
        let free = Self.freeBytes()
        if capacity == nil || uptime - (capacity?.readAt ?? 0) >= Self.capacityRefreshSeconds {
            let root = URL(fileURLWithPath: "/")
            if let values = try? root.resourceValues(forKeys: [
                .volumeTotalCapacityKey, .volumeAvailableCapacityKey, .volumeAvailableCapacityForImportantUsageKey,
            ]) {
                let important = values.volumeAvailableCapacityForImportantUsage ?? 0
                capacity = (
                    total: Int64(values.volumeTotalCapacity ?? 0),
                    available: max(Int64(values.volumeAvailableCapacity ?? 0), important),
                    important: important,
                    free: free,
                    readAt: uptime
                )
            }
        }
        if let capacity {
            let moved = free > 0 && capacity.free > 0 ? free - capacity.free : 0
            result.total = capacity.total
            result.availableImportant = capacity.important > 0 ? max(0, capacity.important + moved) : 0
            result.available = min(capacity.total, max(0, capacity.available + moved))
        }
        let io = Self.diskIOTotals()
        result.totalRead = io.read
        result.totalWritten = io.write
        let now = Date()
        if let prev = previousDisk {
            let dt = now.timeIntervalSince(prev.date)
            if dt > 0 {
                result.readPerSec = max(0, Double(io.read - prev.read) / dt)
                result.writePerSec = max(0, Double(io.write - prev.write) / dt)
            }
        }
        previousDisk = (io.read, io.write, now)
        return result
    }

    static let capacityRefreshSeconds: TimeInterval = 30

    /// Free bytes on the boot volume straight from the file system (microseconds).
    private static func freeBytes() -> Int64 {
        var stats = statfs()
        guard statfs("/", &stats) == 0 else { return 0 }
        return Int64(stats.f_bavail) * Int64(stats.f_bsize)
    }

    private static func diskIOTotals() -> (read: Int64, write: Int64) {
        var iterator: io_iterator_t = 0
        guard IOServiceGetMatchingServices(kIOMainPortDefault, IOServiceMatching("IOBlockStorageDriver"), &iterator) == KERN_SUCCESS else {
            return (0, 0)
        }
        defer { IOObjectRelease(iterator) }
        var read: Int64 = 0
        var write: Int64 = 0
        var service = IOIteratorNext(iterator)
        while service != 0 {
            if let unmanaged = IORegistryEntryCreateCFProperty(service, "Statistics" as CFString, kCFAllocatorDefault, 0),
               let stats = unmanaged.takeRetainedValue() as? [String: Any] {
                read += (stats["Bytes (Read)"] as? NSNumber)?.int64Value ?? 0
                write += (stats["Bytes (Write)"] as? NSNumber)?.int64Value ?? 0
            }
            IOObjectRelease(service)
            service = IOIteratorNext(iterator)
        }
        return (read, write)
    }

    private func sampleNetwork() -> NetworkSample {
        var result = NetworkSample()
        var pointer: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&pointer) == 0, let first = pointer else { return result }
        defer { freeifaddrs(pointer) }
        var cursor: UnsafeMutablePointer<ifaddrs>? = first
        var raw: [String: (rx: UInt32, tx: UInt32)] = [:]
        while let entry = cursor {
            defer { cursor = entry.pointee.ifa_next }
            guard let addr = entry.pointee.ifa_addr, addr.pointee.sa_family == UInt8(AF_LINK),
                  let data = entry.pointee.ifa_data else { continue }
            let name = String(cString: entry.pointee.ifa_name)
            if name.hasPrefix("lo") { continue }
            let stats = data.assumingMemoryBound(to: if_data.self).pointee
            raw[name] = (stats.ifi_ibytes, stats.ifi_obytes)
        }
        // The 32-bit counters wrap at 4 GiB; accumulate deltas with wrapping math.
        for (name, value) in raw {
            if let prev = previousRawNet[name] {
                let drx = Int64(value.rx &- prev.rx)
                let dtx = Int64(value.tx &- prev.tx)
                var acc = netAccum[name] ?? (0, 0)
                acc.rx += drx
                acc.tx += dtx
                netAccum[name] = acc
            } else if netAccum[name] == nil {
                netAccum[name] = (Int64(value.rx), Int64(value.tx))
            }
        }
        previousRawNet = raw
        let rx = netAccum.values.reduce(0) { $0 + $1.rx }
        let tx = netAccum.values.reduce(0) { $0 + $1.tx }
        result.rxTotal = rx
        result.txTotal = tx
        result.interfaces = netAccum
            .map { NetworkInterfaceSample(name: $0.key, rxBytes: $0.value.rx, txBytes: $0.value.tx) }
            .filter { $0.rxBytes + $0.txBytes > 0 }
            .sorted { $0.rxBytes + $0.txBytes > $1.rxBytes + $1.txBytes }
        let now = Date()
        if let prev = previousNet {
            let dt = now.timeIntervalSince(prev.date)
            if dt > 0 {
                result.rxPerSec = max(0, Double(rx - prev.rx) / dt)
                result.txPerSec = max(0, Double(tx - prev.tx) / dt)
            }
        }
        previousNet = (rx, tx, now)
        return result
    }

    static func sampleBattery() -> BatterySample? {
        guard let blob = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let list = IOPSCopyPowerSourcesList(blob)?.takeRetainedValue() as? [CFTypeRef] else { return nil }
        for source in list {
            guard let description = IOPSGetPowerSourceDescription(blob, source)?.takeUnretainedValue() as? [String: Any],
                  (description[kIOPSTypeKey] as? String) == kIOPSInternalBatteryType else { continue }
            let current = description[kIOPSCurrentCapacityKey] as? Int ?? 0
            let max = description[kIOPSMaxCapacityKey] as? Int ?? 100
            let charging = description[kIOPSIsChargingKey] as? Bool ?? false
            let state = description[kIOPSPowerSourceStateKey] as? String
            let minutes = (description[kIOPSTimeToEmptyKey] as? Int).flatMap { $0 > 0 ? $0 : nil }
            var sample = BatterySample(
                percent: max > 0 ? Int((Double(current) / Double(max) * 100).rounded()) : current,
                isCharging: charging,
                onAC: state == kIOPSACPowerValue,
                minutesRemaining: minutes,
                condition: description["BatteryHealth"] as? String
            )
            let service = IOServiceGetMatchingService(kIOMainPortDefault, IOServiceMatching("AppleSmartBattery"))
            if service != 0 {
                defer { IOObjectRelease(service) }
                func prop(_ key: String) -> Int? {
                    (IORegistryEntryCreateCFProperty(service, key as CFString, kCFAllocatorDefault, 0)?
                        .takeRetainedValue() as? NSNumber)?.intValue
                }
                sample.cycleCount = prop("CycleCount")
                sample.designCapacity = prop("DesignCapacity")
                sample.maxCapacity = prop("AppleRawMaxCapacity") ?? prop("NominalChargeCapacity")
                if let temp = prop("Temperature") { sample.temperatureC = Double(temp) / 100 }
            }
            return sample
        }
        return nil
    }

    private static func processCount() -> Int {
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_ALL]
        var size = 0
        guard sysctl(&mib, 3, nil, &size, nil, 0) == 0 else { return 0 }
        return size / MemoryLayout<kinfo_proc>.stride
    }

    /// Every process, from `ps`: the only way to the CPU and memory of other
    /// users' processes without being root. It is asked for as little as it
    /// can give cheaply. Asked for full names it reads the arguments of every
    /// process on every run, which doubles its cost, so it prints the
    /// kernel's short name and `ProcessNames` supplies the full one.
    static func processes() -> [ProcessSample] {
        let result = ProcessRunner.run("/bin/ps", ["-Ao", "pid=,pcpu=,rss=,uid=,ucomm="], timeout: 5)
        guard result.status == 0 else { return [] }
        return ProcessNames.shared.samples(for: parse(processes: result.stdout))
    }

    /// The processes in what `ps` printed: pid, CPU, resident size, owner and
    /// short name on each line. The columns are padded, and the name may
    /// itself hold spaces.
    static func parse(processes output: String) -> [ProcessRow] {
        var list: [ProcessRow] = []
        for line in output.split(separator: "\n") {
            let parts = line.split(separator: " ", maxSplits: 4, omittingEmptySubsequences: true)
            guard parts.count == 5, let pid = Int32(parts[0]), let uid = UInt32(parts[3]) else { continue }
            list.append(ProcessRow(
                pid: pid,
                cpu: Double(parts[1]) ?? 0,
                memory: (Int64(parts[2]) ?? 0) * 1024,
                uid: uid,
                short: String(parts[4].drop(while: { $0 == " " }))
            ))
        }
        return list
    }
}

/// One line of a process listing, before it has its names.
struct ProcessRow: Equatable {
    var pid: Int32
    var cpu: Double
    var memory: Int64
    var uid: UInt32
    /// What the kernel calls it: sixteen characters at most.
    var short: String
}

/// What each process is called and who owns it, kept from one listing to the
/// next. A process is asked for its name once; again if the kernel's short
/// name for it changes, which is how one program becoming another shows; and
/// our own every few listings, because a program may rename itself as it
/// runs. The name is the one `ps -c` prints: the last part of the first
/// argument where that can be read (our own processes), otherwise the name
/// of the executable.
final class ProcessNames: @unchecked Sendable {
    static let shared = ProcessNames()

    /// How many listings pass before one of our own processes is asked again.
    static let askAgainEvery: UInt64 = 8

    private struct Entry {
        var short: String
        var name: String
        var listing: UInt64
    }

    private let lock = NSLock()
    private var entries: [Int32: Entry] = [:]
    private var users: [UInt32: String] = [:]
    private var listing: UInt64 = 0
    private let own: UInt32
    private let nameOf: ((_ pid: Int32, _ readable: Bool) -> String?)?
    private let userOf: (UInt32) -> String?
    /// Room for the largest argument area there can be, used for one process
    /// at a time. Never filled in: only what the kernel writes is ever touched.
    private var arguments: UnsafeMutableBufferPointer<UInt8>?

    /// `name` and `user` stand in for asking the system, in tests.
    init(
        own: UInt32 = getuid(),
        name: ((_ pid: Int32, _ readable: Bool) -> String?)? = nil,
        user: @escaping (UInt32) -> String? = ProcessNames.userName
    ) {
        self.own = own
        nameOf = name
        userOf = user
    }

    deinit { arguments?.deallocate() }

    /// The listing with its names filled in.
    func samples(for rows: [ProcessRow]) -> [ProcessSample] {
        lock.lock()
        defer { lock.unlock() }
        listing &+= 1
        var list: [ProcessSample] = []
        list.reserveCapacity(rows.count)
        for row in rows {
            // Root may read anyone's arguments.
            let readable = own == 0 || row.uid == own
            let known = entries[row.pid].flatMap { $0.short == row.short ? $0.name : nil }
            let due = readable && (UInt64(UInt32(bitPattern: row.pid)) &+ listing) % Self.askAgainEvery == 0
            let name: String
            if let known, !due {
                name = known
            } else {
                // Gone before it could be asked: keep what was known.
                name = (nameOf.map { $0(row.pid, readable) } ?? systemName(row.pid, readable: readable)) ?? known ?? row.short
            }
            entries[row.pid] = Entry(short: row.short, name: name, listing: listing)
            let user: String
            if let cached = users[row.uid] {
                user = cached
            } else {
                user = userOf(row.uid) ?? String(row.uid)
                users[row.uid] = user
            }
            list.append(ProcessSample(pid: row.pid, cpu: row.cpu, memory: row.memory, user: user, name: name))
        }
        // Whatever was not in this listing has exited; its number may be used again.
        if entries.count > rows.count { entries = entries.filter { $0.value.listing == listing } }
        return list
    }

    /// How many processes are remembered, for tests.
    var count: Int {
        lock.lock()
        defer { lock.unlock() }
        return entries.count
    }

    private func systemName(_ pid: Int32, readable: Bool) -> String? {
        if readable, let first = firstArgument(of: pid) {
            let name = Self.lastPart(first)
            if !name.isEmpty { return name }
        }
        var path = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        if proc_pidpath(pid, &path, UInt32(path.count)) > 0 {
            let length = path.firstIndex(of: 0) ?? path.count
            let name = Self.lastPart(String(decoding: path[..<length].map { UInt8(bitPattern: $0) }, as: UTF8.self))
            if !name.isEmpty { return name }
        }
        return nil
    }

    private func firstArgument(of pid: Int32) -> String? {
        if arguments == nil {
            var most: Int32 = 0
            var size = MemoryLayout<Int32>.size
            guard sysctlbyname("kern.argmax", &most, &size, nil, 0) == 0, most > 0 else { return nil }
            arguments = .allocate(capacity: Int(most))
        }
        guard let arguments, let base = arguments.baseAddress else { return nil }
        var mib: [Int32] = [CTL_KERN, KERN_PROCARGS2, pid]
        var size = arguments.count
        guard sysctl(&mib, 3, base, &size, nil, 0) == 0 else { return nil }
        return Self.firstArgument(in: UnsafeBufferPointer(start: base, count: min(size, arguments.count)))
    }

    /// The first argument in what the kernel keeps of a process's start: the
    /// number of arguments, the path it was started from, padding, then the
    /// arguments one after another.
    static func firstArgument(in bytes: UnsafeBufferPointer<UInt8>) -> String? {
        var index = MemoryLayout<Int32>.size
        while index < bytes.count, bytes[index] != 0 { index += 1 }
        while index < bytes.count, bytes[index] == 0 { index += 1 }
        let start = index
        while index < bytes.count, bytes[index] != 0 { index += 1 }
        guard index > start else { return nil }
        return String(decoding: UnsafeBufferPointer(rebasing: bytes[start..<index]), as: UTF8.self)
    }

    /// What follows the last slash, as `ps -c` shows a command.
    static func lastPart(_ path: String) -> String {
        guard let slash = path.lastIndex(of: "/") else { return path }
        return String(path[path.index(after: slash)...])
    }

    static func userName(_ uid: UInt32) -> String? {
        var entry = passwd()
        var found: UnsafeMutablePointer<passwd>?
        var storage = [CChar](repeating: 0, count: 4_096)
        guard getpwuid_r(uid, &entry, &storage, storage.count, &found) == 0, found != nil, let name = entry.pw_name else { return nil }
        return String(cString: name)
    }
}

// MARK: - Published monitor

/// Shared real-time system monitor. Samples once per interval and keeps a
/// rolling history (120 samples) for graphs.
///
/// The live values are deliberately not `@Published`. SwiftUI updates a
/// window's views even when the window is hidden or covered, so publishing
/// every second regardless used to cost most of a CPU core around the clock.
/// Instead one change notice is sent per sample, and how often depends on who
/// is looking (`LiveVisibility`):
///
/// - MacLean in front: every sample.
/// - A window on screen behind another app: every `backgroundRefreshSeconds`.
///   Sampling carries on at the full rate, so the graphs stay complete.
/// - Only the number in the menu bar: one sample per refresh of that number.
/// - Nothing showing: no work at all.
@MainActor
final class SystemMonitor: ObservableObject {
    static let shared = SystemMonitor(savedInterval: UserDefaults.standard.double(forKey: intervalKey))
    nonisolated static let historyLength = 120
    /// How often the views are refreshed while another app is in front.
    static let backgroundRefreshSeconds: TimeInterval = 3
    /// How often a view that shows the process list gets a new one (sooner
    /// at sampling intervals under a second, never more than once a sample).
    nonisolated static let processListSeconds: TimeInterval = 3
    /// How often a view that only needs the busiest process gets a new list.
    static let processSummarySeconds: TimeInterval = 15
    /// The graphs start afresh once no window has been on screen for longer
    /// than this, so they never show old readings joined to new ones.
    static let historyGapSeconds: TimeInterval = 10

    private(set) var latest = MetricsSnapshot()
    private(set) var cpuHistory: [Double] = []
    private(set) var cpuUserHistory: [Double] = []
    private(set) var cpuSystemHistory: [Double] = []
    private(set) var coreHistory: [[Double]] = []
    private(set) var memoryHistory: [Double] = []
    private(set) var memoryBytesHistory: [Double] = []
    private(set) var swapHistory: [Double] = []
    private(set) var compressedHistory: [Double] = []
    private(set) var netRxHistory: [Double] = []
    private(set) var netTxHistory: [Double] = []
    private(set) var diskReadHistory: [Double] = []
    private(set) var diskWriteHistory: [Double] = []
    private(set) var loadHistory: [Double] = []
    private(set) var healthHistory: [Double] = []
    /// Two seconds unless the user picks otherwise (Settings › Monitoring):
    /// half the work of one second, and still quick enough to watch.
    nonisolated static let defaultIntervalSeconds: Double = 2
    /// Where the user's choice is kept.
    nonisolated static let intervalKey = "maclean.monitorInterval"

    @Published var intervalSeconds: Double = SystemMonitor.defaultIntervalSeconds

    /// Starts at the interval the user chose, if any (zero or nil means no
    /// choice). It used to be applied only once something opened the
    /// settings, so a launch could run at the default for a while.
    init(savedInterval: Double? = nil) {
        if let savedInterval, savedInterval > 0 { intervalSeconds = savedInterval }
    }

    /// Every sample taken while a window is on screen, sent on the main actor.
    let snapshotUpdates = PassthroughSubject<MetricsSnapshot, Never>()
    /// Every new process list.
    let processUpdates = PassthroughSubject<[ProcessSample], Never>()
    /// The histories were emptied after a spell with no window on screen.
    let historyCleared = PassthroughSubject<Void, Never>()
    /// Changes that were held back should be shown now.
    let presentHeldChanges = PassthroughSubject<Void, Never>()

    /// Whether the values being taken in right now are shown straight away.
    /// Stores fed from `snapshotUpdates` and `processUpdates` follow it.
    private(set) var presenting = false

    /// Listing every process means running `ps` (the only way to see other
    /// users' processes without root), by far the most expensive thing the
    /// monitor does. So the list is refreshed only while something reads it:
    /// a view on screen reads it again after every update, which asks for the
    /// next one. Refreshed about every `processListSeconds`.
    var processes: [ProcessSample] {
        processListWanted = true
        return processStore
    }

    /// The same list for a view that shows only the busiest process or two.
    /// Asks for a refresh every `processSummarySeconds` instead.
    var processSummary: [ProcessSample] {
        processSummaryWanted = true
        return processStore
    }

    /// The list as it stands, without asking for it to be kept fresh.
    var cachedProcesses: [ProcessSample] { processStore }

    /// For a consumer that is handed the list through `processUpdates`.
    func wantProcessList() {
        processListWanted = true
    }

    /// Counts the process lists taken in, so that whatever is worked out
    /// from a list (its order, its totals) can be kept until the next one.
    private(set) var processGeneration = 0

    private var processStore: [ProcessSample] = []
    private var processListWanted = false
    private var processSummaryWanted = false
    private var processesRefreshedAt: TimeInterval = -.infinity

    private let sampler = MetricsSampler()
    private var task: Task<Void, Never>?
    private var demandWatch: AnyCancellable?
    private var lastDemand = LiveDemand.none
    private var unseenChanges = false
    private var presentedAt: TimeInterval = -.infinity
    private var historyAt: TimeInterval?
    private var wake: CheckedContinuation<Void, Never>?
    private var pauseID = 0
    private var skipNextPause = false

    func start() {
        guard task == nil else { return }
        let visibility = LiveVisibility.shared
        visibility.start()
        if demandWatch == nil {
            lastDemand = visibility.demand
            demandWatch = visibility.demandChanges.dropFirst().sink { [weak self] demand in
                MainActor.assumeIsolated { self?.demandChanged(demand) }
            }
        }
        // A pause the user asked for does not empty the graphs.
        historyAt = nil
        skipNextPause = false
        task = Task { [weak self] in
            while !Task.isCancelled {
                guard let self else { return }
                visibility.refresh()
                let demand = visibility.demand
                if demand == .none {
                    // Nothing on screen shows a live number: no work at all
                    // until something does.
                    await self.pause(nil)
                    continue
                }
                let snapshot = await self.sampler.sample()
                if demand.showsWindow {
                    self.ingest(snapshot)
                    if self.processRefreshDue() {
                        let list = await Task.detached(priority: .utility) { MetricsSampler.processes() }.value
                        self.ingest(processes: list, present: self.presenting)
                    }
                    await self.pause(max(0.25, self.intervalSeconds))
                } else {
                    // Only the menu bar number is showing: one sample per
                    // refresh of that number, and nothing for the graphs.
                    self.latest = snapshot
                    self.unseenChanges = true
                    MenuBarReadout.shared.offer(snapshot)
                    await self.pause(max(MenuBarReadout.shared.refreshSeconds, self.intervalSeconds))
                }
            }
        }
    }

    func stop() {
        task?.cancel()
        task = nil
        resume()
    }

    func refreshProcesses() async {
        let list = await Task.detached(priority: .userInitiated) { MetricsSampler.processes() }.value
        ingest(processes: list, present: LiveVisibility.shared.demand.showsWindow)
    }

    /// A value that changes every sample must not animate: an eased roll on a
    /// dozen numbers once a second keeps the window animating most of the
    /// time, which costs more CPU than everything else the app does. Changes
    /// that do not come from a sample still animate as their views ask.
    ///
    /// Only the monitor's own notice goes out in here, and only once the new
    /// values are in place: inside a transaction SwiftUI may work a view out
    /// at once, in the middle of the notice. Anything announced before its
    /// value is stored (every `@Published` property is) is then read while it
    /// is still the old value, and the view keeps showing that.
    private static func withoutAnimation(_ body: () -> Void) {
        var transaction = Transaction(animation: nil)
        transaction.disablesAnimations = true
        withTransaction(transaction, body)
    }

    // MARK: Pacing

    /// Waits for `seconds` (for ever when nil), or until `resume()`.
    private func pause(_ seconds: TimeInterval?) async {
        if Task.isCancelled { return }
        if skipNextPause {
            skipNextPause = false
            return
        }
        pauseID &+= 1
        let id = pauseID
        let timer = seconds.map { seconds in
            Task { @MainActor [weak self] in
                try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
                // A timer that outlived its own wait must not cut the next one short.
                guard let self, self.pauseID == id else { return }
                self.endPause()
            }
        }
        await withCheckedContinuation { wake = $0 }
        timer?.cancel()
    }

    private func endPause() {
        wake?.resume()
        wake = nil
    }

    /// Ends the current wait. If the loop is busy sampling rather than
    /// waiting, its next wait is skipped instead, so a change of pace is never
    /// sat out.
    private func resume() {
        if wake != nil {
            endPause()
        } else {
            skipNextPause = true
        }
    }

    private func demandChanged(_ demand: LiveDemand) {
        let before = lastDemand
        lastDemand = demand
        // Back in front, or back on screen: show what was held back.
        if demand == .window || (demand.showsWindow && !before.showsWindow) {
            presentedAt = ProcessInfo.processInfo.systemUptime
            if unseenChanges {
                unseenChanges = false
                objectWillChange.send()
            }
            presentHeldChanges.send()
        }
        // A different pace: do not sit out the rest of the old wait. Moving
        // between front and background keeps the pace, so it takes no sample.
        if demand.showsWindow != before.showsWindow || !demand.showsWindow { resume() }
    }

    /// Tells the views about a change now, or holds it for the next refresh.
    /// Called last, when what the views will read is already in place and the
    /// stores fed from the updates have taken it in (see `withoutAnimation`).
    private func announce(present: Bool) {
        if present {
            unseenChanges = false
            Self.withoutAnimation { objectWillChange.send() }
        } else {
            unseenChanges = true
        }
    }

    private func sampleIsPresented(at now: TimeInterval) -> Bool {
        switch LiveVisibility.shared.demand {
        case .window:
            return true
        case .backgroundWindow:
            // Half a tenth of slack: samples never land exactly on the second.
            return now - presentedAt >= max(Self.backgroundRefreshSeconds, intervalSeconds) - 0.05
        case .menuBar, .none:
            return false
        }
    }

    private func processRefreshDue() -> Bool {
        guard LiveVisibility.shared.demand.showsWindow else { return false }
        let since = ProcessInfo.processInfo.systemUptime - processesRefreshedAt
        if processListWanted { return Self.processListDue(after: since, interval: intervalSeconds) }
        if processSummaryWanted { return since >= Self.processSummarySeconds }
        return false
    }

    /// Whether a process list fetched `since` seconds ago is due again.
    /// Every third sample at a second or less, as it always was; at slower
    /// sampling, the first sample three seconds on, so that halving the
    /// sampling rate does not halve how fresh the process screens are.
    nonisolated static func processListDue(after since: TimeInterval, interval: Double) -> Bool {
        let period = min(3 * interval, max(processListSeconds, interval))
        // A quarter of a sample of slack: samples never land exactly on time.
        return since >= period - 0.25 * min(1, interval)
    }

    // MARK: Taking values in

    private func ingest(processes list: [ProcessSample], present: Bool) {
        presenting = present
        processStore = list
        processGeneration &+= 1
        processesRefreshedAt = ProcessInfo.processInfo.systemUptime
        // Whoever still shows the list reads it again after this update.
        processListWanted = false
        processSummaryWanted = false
        processUpdates.send(list)
        announce(present: present)
    }

    private func ingest(_ s: MetricsSnapshot) {
        let now = ProcessInfo.processInfo.systemUptime
        let present = sampleIsPresented(at: now)
        if present { presentedAt = now }
        presenting = present
        if let historyAt, now - historyAt > max(Self.historyGapSeconds, 4 * intervalSeconds) { clearHistory() }
        historyAt = now
        latest = s
        push(&cpuHistory, s.cpu.total)
        push(&cpuUserHistory, s.cpu.user)
        push(&cpuSystemHistory, s.cpu.system)
        if coreHistory.count != s.cpu.cores.count {
            coreHistory = Array(repeating: [], count: s.cpu.cores.count)
        }
        for (index, value) in s.cpu.cores.enumerated() {
            push(&coreHistory[index], value)
        }
        push(&memoryHistory, s.memory.usedFraction)
        push(&memoryBytesHistory, Double(s.memory.used))
        push(&swapHistory, Double(s.memory.swapUsed))
        push(&compressedHistory, Double(s.memory.compressed))
        push(&netRxHistory, s.network.rxPerSec)
        push(&netTxHistory, s.network.txPerSec)
        push(&diskReadHistory, s.disk.readPerSec)
        push(&diskWriteHistory, s.disk.writePerSec)
        push(&loadHistory, s.loadAverage.first ?? 0)
        push(&healthHistory, Double(s.healthScore))
        snapshotUpdates.send(s)
        MenuBarReadout.shared.offer(s)
        announce(present: present)
    }

    private func clearHistory() {
        cpuHistory = []
        cpuUserHistory = []
        cpuSystemHistory = []
        coreHistory = []
        memoryHistory = []
        memoryBytesHistory = []
        swapHistory = []
        compressedHistory = []
        netRxHistory = []
        netTxHistory = []
        diskReadHistory = []
        diskWriteHistory = []
        loadHistory = []
        healthHistory = []
        historyCleared.send()
    }

    private func push(_ array: inout [Double], _ value: Double) {
        array.append(value)
        if array.count > Self.historyLength {
            array.removeFirst(array.count - Self.historyLength)
        }
    }
}
