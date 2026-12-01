import Combine
import MacLeanCore
import SwiftUI

// The live pieces the Performance screens share. A sample redraws them
// through the screen's live surface; no SwiftUI view is rebuilt for it.

extension PerformanceColors {
    /// The memory composition bar.
    @MainActor
    static var liveMemoryBar: LiveStackedBar {
        LiveStackedBar(segments: [
            .init("App", color: Theme.accent, value: { Double($0.s.memory.appMemory) }, text: { Format.memory($0.s.memory.appMemory) }),
            .init("Wired", color: Theme.danger, value: { Double($0.s.memory.wired) }, text: { Format.memory($0.s.memory.wired) }),
            .init("Compressed", color: Theme.info, value: { Double($0.s.memory.compressed) }, text: { Format.memory($0.s.memory.compressed) }),
            .init("Cached", color: Theme.warning, value: { Double($0.s.memory.cached) }, text: { Format.memory($0.s.memory.cached) }),
            .init("Free", color: Theme.success, value: { Double($0.s.memory.free) }, text: { Format.memory($0.s.memory.free) }),
        ], total: { Double($0.s.memory.total) })
    }

    /// Used, compressed and swapped memory against what is installed.
    @MainActor
    static var memoryChart: LiveChartSpec {
        LiveChartSpec(
            series: [
                .init(label: "Used", color: { _ in Theme.accent }, values: { $0.monitor.memoryBytesHistory }),
                .init(label: "Compressed", color: { _ in Theme.info }, values: { $0.monitor.compressedHistory }),
                .init(label: "Swap", color: { _ in Theme.warning }, fill: false, values: { $0.monitor.swapHistory }),
            ],
            liveMax: { Double($0.s.memory.total) }, format: { Format.memory(Int64($0)) }
        )
    }

    /// User and system time as shares of all cores.
    @MainActor
    static var cpuChart: LiveChartSpec {
        LiveChartSpec(
            series: [
                .init(label: "User", color: { _ in Theme.accent }, values: { $0.monitor.cpuUserHistory }),
                .init(label: "System", color: { _ in Theme.info }, values: { $0.monitor.cpuSystemHistory }),
            ],
            maxValue: 1, format: { Format.percent($0) }
        )
    }
}

// MARK: - A row for one process

/// A bar for whichever process `process` names at the moment it is drawn; a
/// click opens the process it shows then.
struct PerformanceProcessBar: View {
    let process: @MainActor () -> ProcessSample?
    /// How full the bar is, 0 to 1.
    let fraction: @MainActor () -> Double
    var label: @MainActor (ProcessSample) -> String = { $0.name }
    var value: @MainActor (ProcessSample) -> String
    var tint: @MainActor (ProcessSample) -> Color = { _ in Theme.accent }
    /// What the row reads while it has no process to show.
    var placeholder = ""
    var opens = true
    @EnvironmentObject private var nav: Navigator

    /// Colours a bar by how busy its process is.
    @MainActor static let byLoad: @MainActor (ProcessSample) -> Color = { PerformanceColors.load($0.cpu / 100) }
    @MainActor static let cpuAndMemory: @MainActor (ProcessSample) -> String = { String(format: "%.1f%% · %@", $0.cpu, Format.memory($0.memory)) }
    @MainActor static let cpuOnly: @MainActor (ProcessSample) -> String = { String(format: "%.1f%%", $0.cpu) }
    @MainActor static let memoryOnly: @MainActor (ProcessSample) -> String = { Format.memory($0.memory) }
    @MainActor static let inInfo: @MainActor (ProcessSample) -> Color = { _ in Theme.info }

    var body: some View {
        let row = LiveBarRow(
            label: { [process, label, placeholder] _ in process().map(label) ?? placeholder },
            tint: { [process, tint] _ in process().map(tint) ?? Theme.accent },
            valueText: { [process, value] _ in process().map(value) ?? "" },
            fraction: { [fraction] _ in fraction() }
        )
        if opens {
            Button {
                if let pid = process()?.pid { nav.push(.performance(.processDetail(pid))) }
            } label: {
                row
                    .padding(.trailing, 15)
                    .overlay(alignment: .topTrailing) {
                        Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(Theme.faint).padding(.top, 3)
                    }
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else {
            row
        }
    }
}

extension PerformanceProcessBar {
    /// The process at `rank` among all of them, by CPU or by memory.
    init(
        rank: Int, order: MonitorRankedProcessBar.Order,
        label: @escaping @MainActor (ProcessSample) -> String = { $0.name },
        value: @escaping @MainActor (ProcessSample) -> String,
        tint: @escaping @MainActor (ProcessSample) -> Color = { _ in Theme.accent }
    ) {
        self.init(
            process: { MonitorRankedProcessBar.process(rank, order) },
            fraction: { MonitorRankedProcessBar.fraction(rank, order) },
            label: label, value: value, tint: tint,
            placeholder: rank == 0 ? "Sampling processes…" : ""
        )
    }

    /// The process at `rank` in a filtered list.
    init(
        rank: Int, in model: PerformanceProcessModel,
        label: @escaping @MainActor (ProcessSample) -> String,
        value: @escaping @MainActor (ProcessSample) -> String,
        tint: @escaping @MainActor (ProcessSample) -> Color = { _ in Theme.accent },
        opens: Bool = true
    ) {
        self.init(
            process: { [weak model] in model?.row(rank) },
            fraction: { [weak model] in model?.fraction(rank) ?? 0 },
            label: label, value: value, tint: tint, opens: opens
        )
    }
}

// MARK: - A filtered list of processes

/// A filtered, ordered part of the process list, worked out once for each
/// list the monitor takes in. Its rows are drawn live by rank; all it
/// announces is how many rows there are and whether there is a list at all.
@MainActor
final class PerformanceProcessModel: ObservableObject {
    struct Slice: Equatable {
        /// The rows shown: the first `limit` of those that match.
        var rows: [ProcessSample] = []
        var matching = 0
        var cpu = 0.0
        var memory: Int64 = 0
        var users = 0
    }

    let order: MonitorRankedProcessBar.Order
    let limit: Int
    /// The share of one core the fullest bar stands for at least, when ordered by CPU.
    let fullCPU: Double
    private let keep: (@Sendable (ProcessSample) -> Bool)?

    @Published var query = "" { didSet { if query != oldValue { refilter() } } }
    @Published var onlyMine = false { didSet { if onlyMine != oldValue { refilter() } } }
    @Published private(set) var count = 0
    /// The monitor has listed the processes at least once.
    @Published private(set) var loaded = false

    private var slice = Slice()
    private var stamp = -1
    private var watch: AnyCancellable?
    private static let me = NSUserName()

    init(order: MonitorRankedProcessBar.Order, limit: Int, fullCPU: Double = 100, keep: (@Sendable (ProcessSample) -> Bool)? = nil) {
        self.order = order
        self.limit = limit
        self.fullCPU = fullCPU
        self.keep = keep
        watch = SystemMonitor.shared.processUpdates.sink { [weak self] _ in
            MainActor.assumeIsolated { self?.settle() }
        }
        settle()
    }

    /// The list as filtered. Reading it asks the monitor to keep the list fresh.
    var current: Slice {
        let all = LiveProcesses.shared.all
        let generation = SystemMonitor.shared.processGeneration
        if generation != stamp {
            stamp = generation
            slice = Self.slice(of: all, query: query, onlyMine: onlyMine, me: Self.me, order: order, limit: limit, keep: keep)
        }
        return slice
    }

    func row(_ rank: Int) -> ProcessSample? {
        let rows = current.rows
        return rank < rows.count ? rows[rank] : nil
    }

    /// How full the bar at `rank` is, against the row at the top.
    func fraction(_ rank: Int) -> Double {
        let rows = current.rows
        guard rank < rows.count, let first = rows.first else { return 0 }
        switch order {
        case .cpu: return rows[rank].cpu / max(fullCPU, first.cpu)
        case .memory: return Double(rows[rank].memory) / Double(max(1, first.memory))
        }
    }

    private func refilter() {
        stamp = -1
        settle()
    }

    private func settle() {
        let rows = current.rows.count
        if rows != count { count = rows }
        let listed = !SystemMonitor.shared.cachedProcesses.isEmpty
        if listed != loaded { loaded = listed }
    }

    nonisolated static func slice(
        of all: [ProcessSample], query: String, onlyMine: Bool, me: String,
        order: MonitorRankedProcessBar.Order, limit: Int, keep: (@Sendable (ProcessSample) -> Bool)? = nil
    ) -> Slice {
        let matching = all.filter { process in
            if let keep, !keep(process) { return false }
            if onlyMine, process.user != me { return false }
            return query.isEmpty || process.name.localizedCaseInsensitiveContains(query) || "\(process.pid)" == query
        }
        let sorted = (order == .cpu ? MonitorProcessSort.cpu : MonitorProcessSort.memory).sorted(matching)
        return Slice(
            rows: Array(sorted.prefix(limit)), matching: matching.count,
            cpu: matching.reduce(0) { $0 + $1.cpu }, memory: matching.reduce(0) { $0 + $1.memory },
            users: Set(matching.map(\.user)).count
        )
    }
}

// MARK: - One process

/// What the detail screen of a process is laid out from: its name, its owner
/// and whether it is still running. Announced when one of them changes; its
/// CPU and memory are live slots.
@MainActor
final class PerformanceProcessFocus: ObservableObject {
    struct Shape: Equatable {
        var name: String?
        var user: String?
        var running = false
        /// The monitor has listed the processes, so "not running" means it has gone.
        var listed = false
    }

    let pid: Int32
    @Published private(set) var shape = Shape()
    private var watch: AnyCancellable?

    init(pid: Int32) {
        self.pid = pid
        watch = SystemMonitor.shared.processUpdates.sink { [weak self] _ in
            MainActor.assumeIsolated { self?.settle() }
        }
        settle()
    }

    private func settle() {
        let sample = LiveProcesses.shared.process(pid)
        let next = Shape(name: sample?.name, user: sample?.user, running: sample != nil, listed: !LiveProcesses.shared.all.isEmpty)
        if next != shape { shape = next }
    }
}
