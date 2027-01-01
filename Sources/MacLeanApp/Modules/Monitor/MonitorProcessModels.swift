import AppKit
import Combine
import MacLeanCore
import SwiftUI

// The process screens draw their rows and figures as live slots, which read
// the process list when a frame is drawn. What is here is what those slots
// read: the list sorted and summed once per list rather than once per slot,
// and the little that SwiftUI itself needs to know (how many rows there are,
// what is selected), published only when it changes.

func monitorIsProtected(_ pid: Int32) -> Bool {
    pid <= 1 || pid == getpid()
}

// MARK: - The list, worked out once

/// The process list in the orders and sums the screens show, kept until the
/// monitor takes in the next list. Reading anything here for a frame is what
/// asks the monitor to keep the list fresh (see `SystemMonitor.processes`).
@MainActor
final class LiveProcesses {
    static let shared = LiveProcesses()

    struct UserGroup: Equatable {
        var user: String
        var count: Int
        var cpu: Double
        var memory: Int64
    }

    private var stamp = -1
    private var cpuOrder: [ProcessSample]?
    private var memoryOrder: [ProcessSample]?
    private var index: [Int32: ProcessSample]?
    private var sums: (cpu: Double, memory: Int64)?
    private var users: [UserGroup]?
    private var usersByName: [String: UserGroup]?

    private func list(asking: Bool) -> [ProcessSample] {
        let monitor = SystemMonitor.shared
        if asking { monitor.wantProcessList() }
        if monitor.processGeneration != stamp {
            stamp = monitor.processGeneration
            cpuOrder = nil
            memoryOrder = nil
            index = nil
            sums = nil
            users = nil
            usersByName = nil
        }
        return monitor.cachedProcesses
    }

    var all: [ProcessSample] { list(asking: true) }

    var byCPU: [ProcessSample] {
        let list = list(asking: true)
        if let cpuOrder { return cpuOrder }
        let sorted = MonitorProcessSort.cpu.sorted(list)
        cpuOrder = sorted
        return sorted
    }

    var byMemory: [ProcessSample] {
        let list = list(asking: true)
        if let memoryOrder { return memoryOrder }
        let sorted = MonitorProcessSort.memory.sorted(list)
        memoryOrder = sorted
        return sorted
    }

    var totals: (cpu: Double, memory: Int64) {
        let list = list(asking: true)
        if let sums { return sums }
        let made = (list.reduce(0) { $0 + $1.cpu }, list.reduce(Int64(0)) { $0 + $1.memory })
        sums = made
        return made
    }

    func process(_ pid: Int32) -> ProcessSample? {
        let list = list(asking: true)
        if index == nil { index = Dictionary(list.map { ($0.pid, $0) }, uniquingKeysWith: { first, _ in first }) }
        return index?[pid]
    }

    /// The accounts that own processes, the one using most memory first.
    func groups(asking: Bool = true) -> [UserGroup] {
        let list = list(asking: asking)
        if let users { return users }
        let made = Self.groups(of: list)
        users = made
        return made
    }

    /// What one account owns.
    func group(_ user: String) -> UserGroup? {
        let groups = groups()
        if usersByName == nil { usersByName = Dictionary(groups.map { ($0.user, $0) }, uniquingKeysWith: { first, _ in first }) }
        return usersByName?[user]
    }

    nonisolated static func groups(of list: [ProcessSample]) -> [UserGroup] {
        Dictionary(grouping: list, by: \.user)
            .map { UserGroup(user: $0.key, count: $0.value.count, cpu: $0.value.reduce(0) { $0 + $1.cpu }, memory: $0.value.reduce(0) { $0 + $1.memory }) }
            .sorted { ($0.memory, $1.user) > ($1.memory, $0.user) }
    }
}

// MARK: - A table of processes

/// The rows of a process screen: the list filtered and sorted as its controls
/// say. The screen observes the table itself, which changes only when the
/// user changes a control; the rows observe `layout` (how many there are) and
/// the footer `picked` (the selection). None of them hears about a sample:
/// what a row says is drawn from `row(_:)` when a frame is drawn.
@MainActor
final class MonitorProcessTable: ObservableObject {
    @MainActor
    final class Layout: ObservableObject {
        @Published fileprivate(set) var rows = 0
        /// No list has arrived yet.
        @Published fileprivate(set) var waiting = true
    }

    @MainActor
    final class Picked: ObservableObject {
        @Published var pids: Set<Int32> = [] {
            // The rows draw their own tick boxes.
            didSet { if pids != oldValue { LiveHub.shared.redraw() } }
        }
        /// Counts the lists taken in while something was selected: the sizes
        /// the footer adds up may have changed.
        @Published fileprivate(set) var refreshed = 0
    }

    struct Totals {
        var shown = 0
        /// How many there are before the search narrows them.
        var base = 0
        /// Every process, whoever owns it.
        var running = 0
        var cpu = 0.0
        var memory: Int64 = 0
        var users = 0
    }

    @Published var query = "" { didSet { if query != oldValue { changed() } } }
    @Published var sort: MonitorProcessSort { didSet { if sort != oldValue { changed() } } }
    /// Only this many, from the top; nil for all.
    @Published var limit: Int? { didSet { if limit != oldValue { changed() } } }
    @Published private(set) var isFrozen = false

    let userFilter: String?
    let layout = Layout()
    let picked = Picked()

    private var frozen: [ProcessSample]?
    private var stamp = -1
    private var stale = true
    private var visible: [ProcessSample] = []
    private var sums = Totals()
    private var watch: AnyCancellable?

    init(sort: MonitorProcessSort, userFilter: String? = nil, limit: Int? = nil) {
        self.sort = sort
        self.userFilter = userFilter
        self.limit = limit
        watch = SystemMonitor.shared.processUpdates.sink { [weak self] _ in
            MainActor.assumeIsolated { self?.listArrived() }
        }
        settle()
    }

    // MARK: What the slots read

    /// The process on row `index`, if there is one.
    func row(_ index: Int) -> ProcessSample? {
        let rows = rows(asking: true)
        return index < rows.count ? rows[index] : nil
    }

    var totals: Totals {
        _ = rows(asking: true)
        return sums
    }

    /// The rows in order. `asking` is for a frame being drawn: it keeps the
    /// monitor fetching the list while the rows are on show.
    func rows(asking: Bool) -> [ProcessSample] {
        let monitor = SystemMonitor.shared
        if asking, frozen == nil { monitor.wantProcessList() }
        if stale || (frozen == nil && monitor.processGeneration != stamp) {
            stale = false
            stamp = monitor.processGeneration
            let source = frozen ?? monitor.cachedProcesses
            (visible, sums) = Self.arrange(source, userFilter: userFilter, query: query, sort: sort, limit: limit)
        }
        return visible
    }

    /// The rows and their sums for a list and a set of controls.
    nonisolated static func arrange(
        _ source: [ProcessSample], userFilter: String?, query: String, sort: MonitorProcessSort, limit: Int?
    ) -> ([ProcessSample], Totals) {
        let base = userFilter.map { user in source.filter { $0.user == user } } ?? source
        let filtered = query.isEmpty ? base : base.filter {
            $0.name.localizedCaseInsensitiveContains(query) || String($0.pid) == query || $0.user.localizedCaseInsensitiveContains(query)
        }
        var rows = sort.sorted(filtered)
        if let limit { rows = Array(rows.prefix(limit)) }
        let totals = Totals(
            shown: rows.count, base: base.count, running: source.count,
            cpu: rows.reduce(0) { $0 + $1.cpu }, memory: rows.reduce(0) { $0 + $1.memory },
            users: Set(rows.map(\.user)).count
        )
        return (rows, totals)
    }

    // MARK: What the user does

    func isPicked(_ pid: Int32) -> Bool { picked.pids.contains(pid) }

    func toggle(row index: Int) {
        guard let process = row(index), !monitorIsProtected(process.pid) else { return }
        if picked.pids.contains(process.pid) { picked.pids.remove(process.pid) } else { picked.pids.insert(process.pid) }
    }

    func freeze() {
        frozen = SystemMonitor.shared.cachedProcesses
        isFrozen = true
        changed()
    }

    func goLive() {
        frozen = nil
        isFrozen = false
        changed()
    }

    /// Fetches the list now; a frozen table takes the new list as its snapshot.
    func refreshNow() async {
        await SystemMonitor.shared.refreshProcesses()
        if frozen != nil {
            frozen = SystemMonitor.shared.cachedProcesses
            changed()
        }
    }

    // MARK: Keeping SwiftUI's part up to date

    private func changed() {
        stale = true
        settle()
        LiveHub.shared.redraw()
    }

    private func listArrived() {
        guard frozen == nil else { return }
        settle()
        if !picked.pids.isEmpty { picked.refreshed &+= 1 }
    }

    private func settle() {
        let rows = rows(asking: false)
        if layout.rows != rows.count { layout.rows = rows.count }
        let waiting = sums.running == 0
        if layout.waiting != waiting { layout.waiting = waiting }
    }
}

// MARK: - The accounts that own processes

/// The names of the accounts, most memory first: all SwiftUI needs to lay out
/// the "by user" screen. The figures beside them are live slots.
@MainActor
final class MonitorUserGroups: ObservableObject {
    @Published private(set) var names: [String] = []
    private var watch: AnyCancellable?

    init() {
        names = LiveProcesses.shared.groups(asking: false).map(\.user)
        watch = SystemMonitor.shared.processUpdates.sink { [weak self] _ in
            MainActor.assumeIsolated {
                guard let self else { return }
                let next = LiveProcesses.shared.groups(asking: false).map(\.user)
                if next != self.names { self.names = next }
            }
        }
    }
}

// MARK: - One process

/// What the detail screen of a process is laid out from: its name, where it
/// lives, whether it is still running, its parent and children. Published
/// when one of them changes; its CPU, memory and thread counts are live slots.
@MainActor
final class MonitorProcessFocus: ObservableObject {
    struct Shape: Equatable {
        var name: String
        /// Bundle identifier, or the executable's path.
        var identifier = "—"
        var path: String?
        var bundlePath: String?
        var alive = true
        var user: String?
        var uid: UInt32?
        var startDate: Date?
        var nice: Int32?
        /// "yes", "hidden", "background" or "not a GUI app".
        var activity = "not a GUI app"
        var parent: Int32?
        var parentName: String?
        var childCount = 0
        /// The first thirty children and their names.
        var children: [Int32] = []
        var childNames: [String] = []
    }

    let pid: Int32
    @Published private(set) var shape: Shape
    private var watches: Set<AnyCancellable> = []

    init(pid: Int32) {
        self.pid = pid
        shape = Self.read(pid)
        SystemMonitor.shared.processUpdates
            .sink { [weak self] _ in MainActor.assumeIsolated { self?.settle() } }
            .store(in: &watches)
        MonitorStore.shared.processFactsChanged
            .sink { [weak self] in MainActor.assumeIsolated { self?.settle() } }
            .store(in: &watches)
    }

    private func settle() {
        let next = Self.read(pid)
        if next != shape { shape = next }
    }

    private static func read(_ pid: Int32) -> Shape {
        let store = MonitorStore.shared
        let list = SystemMonitor.shared.cachedProcesses
        let sample = list.first { $0.pid == pid }
        let details = store.details[pid]
        let app = NSRunningApplication(processIdentifier: pid)
        var shape = Shape(name: app?.localizedName ?? sample?.name ?? details?.name ?? "Unknown process")
        shape.identifier = app?.bundleIdentifier ?? (details?.path ?? "—")
        shape.path = details?.path
        shape.bundlePath = app?.bundleURL?.path
        shape.alive = sample != nil || (details?.alive ?? true)
        shape.user = sample?.user ?? details?.uid.flatMap { MonitorProbe.userName($0) }
        shape.uid = details?.uid
        shape.startDate = details?.startDate
        shape.nice = details?.nice
        shape.activity = app.map { $0.isActive ? "yes" : ($0.isHidden ? "hidden" : "background") } ?? "not a GUI app"
        let names = Dictionary(list.map { ($0.pid, $0.name) }, uniquingKeysWith: { first, _ in first })
        if let parent = details?.ppid, parent > 0 {
            shape.parent = parent
            shape.parentName = names[parent]
        }
        let children = store.children(of: pid)
        shape.childCount = children.count
        shape.children = Array(children.prefix(30))
        shape.childNames = shape.children.map { names[$0] ?? "Unknown process" }
        return shape
    }
}
