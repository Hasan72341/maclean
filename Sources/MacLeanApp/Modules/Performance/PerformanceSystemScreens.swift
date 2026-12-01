import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Snapshots

struct PerformanceSnapshotsScreen: View {
    @ObservedObject private var store = PerformanceStore.shared
    @State private var selected: Set<String> = []
    @State private var output = ""

    private static func purgeable(_ source: LiveSource) -> Int64 {
        max(0, source.s.disk.availableImportant - source.s.disk.available)
    }

    var body: some View {
        ScreenScaffold("Local Snapshots", subtitle: "Time Machine keeps hourly APFS snapshots on the startup disk") {
            RefreshLine(state: store.snapshotState) { Task { await store.loadSnapshots() } }
        } content: {
            TileGrid {
                StatTile(label: "Snapshots", value: Format.count(store.snapshots.count), icon: "clock.arrow.circlepath")
                StatTile(label: "Oldest", value: store.snapshots.last?.date.map { Format.relative($0) } ?? "—",
                         detail: Format.date(store.snapshots.last?.date), icon: "calendar")
                StatTile(label: "Newest", value: store.snapshots.first?.date.map { Format.relative($0) } ?? "—",
                         detail: Format.date(store.snapshots.first?.date), icon: "calendar.badge.clock")
                LiveStatTile(
                    label: "Free space", icon: "internaldrive",
                    value: { Format.bytes($0.s.disk.available) }, detail: { "\(Format.bytes($0.s.disk.total)) total" }
                )
                LiveStatTile(
                    label: "Purgeable", icon: "arrow.3.trianglepath",
                    liveTint: { Self.purgeable($0) > 0 ? Theme.accent : Theme.ink },
                    value: { Format.bytes(Self.purgeable($0)) }, detail: { _ in "incl. snapshots & caches" }
                )
            }

            Card {
                HStack(spacing: 10) {
                    Image(systemName: "info.circle").foregroundStyle(Theme.info)
                    Text("Deleting needs your administrator password. Backups on external disks are untouched.")
                        .font(Type.text(11)).foregroundStyle(Theme.muted)
                    Spacer()
                    NavRow(icon: "scissors", title: "Thin snapshots", subtitle: "reclaim up to 10 GB", route: .performance(.thinSnapshots))
                        .flexibleWidth(260)
                }
            }

            FailureList(failures: store.lastFailures)
            if !output.isEmpty { Card("tmutil output") { PerformanceOutputPanel(text: output, height: 100) } }

            switch store.snapshotState {
            case .idle, .loading:
                LoadingPanel(text: "Running tmutil listlocalsnapshots /…")
            case .failed(let message):
                ErrorPanel(message: message) { Task { await store.loadSnapshots() } }
            case .loaded:
                if store.snapshots.isEmpty {
                    EmptyPanel(icon: "checkmark.seal", title: "No local snapshots", message: "The startup disk has no Time Machine local snapshots.")
                } else {
                    Card("Snapshots", trailing: "newest first") {
                        VStack(spacing: 0) {
                            ForEach(store.snapshots) { snap in
                                CheckRow(isOn: Binding(get: { selected.contains(snap.id) }, set: { on in
                                    if on { selected.insert(snap.id) } else { selected.remove(snap.id) }
                                }), title: Format.date(snap.date), subtitle: snap.name,
                                         value: snap.date.map { Format.relative($0) },
                                         badge: PerformanceShell.isSafeToken(snap.dateToken) ? nil : "unparsed")
                            }
                        }
                    }
                    let chosen = store.snapshots.filter { selected.contains($0.id) }
                    SelectionBar(selectedCount: chosen.count, totalCount: store.snapshots.count, selectedBytes: 0,
                                 actionTitle: "Delete Snapshots",
                                 confirmMessage: "Deleted snapshots cannot be restored.",
                                 busy: store.busy,
                                 onSelectAll: { selected = Set(store.snapshots.map(\.id)) },
                                 onSelectNone: { selected = [] }) {
                        Task {
                            if let result = await store.deleteSnapshots(chosen) {
                                output = "exit \(result.status)\n" + result.stdout + result.stderr
                            }
                            selected = []
                        }
                    }
                }
            }
        }
        .onAppear { store.loadSnapshotsIfNeeded() }
    }
}

// MARK: - Memory

struct PerformanceMemoryScreen: View {
    @ObservedObject private var store = PerformanceStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let running = store.runs[.freeRAM]?.running == true
        ScreenScaffold("Memory", subtitle: "Composition, pressure and the apps using it") {
            ConfirmButton(title: running ? "Freeing…" : "Free Up RAM",
                          message: "Flushes disk caches. Needs your administrator password.",
                          disabled: running) {
                Task { await store.freeRAM() }
            }
        } content: {
            TileGrid {
                LiveStatTile(
                    label: "Used", icon: "memorychip",
                    liveTint: { PerformanceColors.load($0.s.memory.usedFraction) },
                    value: { Format.memory($0.s.memory.used) },
                    detail: { Format.percent($0.s.memory.usedFraction) + " of " + Format.memory($0.s.memory.total) },
                    history: { $0.monitor.memoryHistory }
                )
                LiveStatTile(
                    label: "Pressure", icon: "gauge",
                    liveTint: { PerformanceColors.pressure($0.s.memory.pressureLevel) },
                    value: { $0.s.memory.pressureTitle }, detail: { "level \($0.s.memory.pressureLevel)" }
                )
                LiveStatTile(
                    label: "Compressed", icon: "rectangle.compress.vertical",
                    value: { Format.memory($0.s.memory.compressed) }, history: { $0.monitor.compressedHistory }
                )
                LiveStatTile(
                    label: "Swap", icon: "arrow.left.arrow.right",
                    liveTint: { $0.s.memory.swapUsed > 0 ? Theme.warning : Theme.ink },
                    value: { Format.memory($0.s.memory.swapUsed) }, detail: { "of \(Format.memory($0.s.memory.swapTotal))" },
                    history: { $0.monitor.swapHistory }
                )
                LiveStatTile(
                    label: "Free", icon: "leaf", tint: Theme.success,
                    value: { Format.memory($0.s.memory.free) }, detail: { "+ \(Format.memory($0.s.memory.cached)) cached" }
                )
                LiveStatTile(label: "Wired", icon: "lock", value: { Format.memory($0.s.memory.wired) }, detail: { _ in "kernel, cannot be paged" })
            }
            NavRow(icon: "arrow.left.arrow.right", title: "Free Up Swap", subtitle: "Quit the apps holding memory out of RAM",
                   liveValue: { Format.memory($0.s.memory.swapUsed) }, liveSample: "000.00 GB", route: .performance(.freeSwap))

            Card("Usage · live", trailing: "last \(SystemMonitor.historyLength) samples") {
                LiveChartView(spec: PerformanceColors.memoryChart, height: 170)
            }

            HStack(alignment: .top, spacing: 16) {
                Card("Composition") {
                    PerformanceColors.liveMemoryBar
                    HStack(spacing: 24) {
                        LiveRing(
                            caption: "used", size: 110, spoken: "Memory used", sample: "100%",
                            tint: { PerformanceColors.load($0.s.memory.usedFraction) },
                            value: { $0.s.memory.usedFraction },
                            label: { Format.percent($0.s.memory.usedFraction) }
                        )
                        VStack(alignment: .leading, spacing: 2) {
                            LiveKeyValueRow(key: "Active", value: { Format.memory($0.s.memory.active) })
                            LiveKeyValueRow(key: "Inactive", value: { Format.memory($0.s.memory.inactive) })
                            LiveKeyValueRow(key: "App memory", value: { Format.memory($0.s.memory.appMemory) })
                            LiveKeyValueRow(key: "Cached files", value: { Format.memory($0.s.memory.cached) })
                        }
                    }
                }
                Card("Engine reading (vm_stat)", trailing: store.memoryState.loadedAt.map { Format.relative($0) }) {
                    if let stats = store.memoryStats {
                        KeyValueRow(key: "Total", value: Format.memory(stats.totalBytes))
                        KeyValueRow(key: "Available", value: Format.memory(stats.freeBytes))
                        KeyValueRow(key: "Wired", value: Format.memory(stats.wiredBytes))
                        KeyValueRow(key: "Compressed", value: Format.memory(stats.compressedBytes))
                        KeyValueRow(key: "Page size", value: Format.bytes(stats.pageSize))
                    } else if store.memoryState.isLoading {
                        ProgressView().controlSize(.small)
                    } else {
                        Text("Not read yet").font(Type.text(12)).foregroundStyle(Theme.muted)
                    }
                    Button("Read again") { Task { await store.loadMemory() } }.buttonStyle(EditorialButtonStyle(kind: .inline))
                }
            }

            if running {
                LoadingPanel(text: "Running purge as administrator…", detail: "Approve the password prompt.")
            }
            if let purge = store.purgeResult {
                Card("Last Free Up RAM", trailing: Format.relative(purge.date)) {
                    TileGrid(minWidth: 140) {
                        StatTile(label: "Before", value: Format.memory(purge.before), detail: "available")
                        StatTile(label: "After", value: Format.memory(purge.after), detail: "available", tint: Theme.success)
                        StatTile(label: "Change", value: (purge.delta >= 0 ? "+" : "−") + Format.memory(abs(purge.delta)),
                                 tint: purge.delta >= 0 ? Theme.success : Theme.warning)
                        StatTile(label: "Exit", value: "\(purge.status)", tint: purge.status == 0 ? Theme.success : Theme.danger)
                    }
                    if !purge.output.isEmpty { PerformanceOutputPanel(text: purge.output, height: 60) }
                }
            }

            Card("Top memory processes · live") {
                ForEach(0..<10, id: \.self) { rank in
                    PerformanceProcessBar(rank: rank, order: .memory, label: { "\($0.name)  ·  \($0.user)" }, value: { Format.memory($0.memory) })
                }
                Button("All processes by memory") { nav.push(.performance(.topMemory)) }.buttonStyle(EditorialButtonStyle(kind: .inline))
            }
            .liveCardNote(like: "0,000 procs") { _ in "\(Format.count(LiveProcesses.shared.all.count)) procs" }
        }
        .task { if store.memoryStats == nil { await store.loadMemory() } }
    }
}

// MARK: - CPU

struct PerformanceCPUScreen: View {
    // For the number of cores, which lays out the tiles.
    @ObservedObject private var shape = LiveShape.shared
    @EnvironmentObject private var nav: Navigator

    /// What core `index` is doing now.
    @MainActor
    private static func core(_ index: Int, _ source: LiveSource) -> Double {
        let cores = source.monitor.coreHistory
        return index < cores.count ? (cores[index].last ?? 0) : 0
    }

    var body: some View {
        let cores = shape.facts.coreCount
        ScreenScaffold("CPU Load", subtitle: "\(cores) logical cores · \(ProcessInfo.processInfo.processorCount) processors") {
            Button("Top CPU processes") { nav.push(.performance(.topCPU)) }.buttonStyle(EditorialButtonStyle(kind: .secondary))
        } content: {
            TileGrid {
                LiveStatTile(
                    label: "Total", icon: "cpu", liveTint: { PerformanceColors.load($0.s.cpu.total) },
                    value: { Format.percent($0.s.cpu.total) }, history: { $0.monitor.cpuHistory }
                )
                LiveStatTile(label: "User", icon: "person", value: { Format.percent($0.s.cpu.user) }, history: { $0.monitor.cpuUserHistory })
                LiveStatTile(label: "System", icon: "gearshape", value: { Format.percent($0.s.cpu.system) }, history: { $0.monitor.cpuSystemHistory })
                LiveStatTile(label: "Idle", icon: "moon", tint: Theme.success, value: { Format.percent($0.s.cpu.idle) })
                LiveStatTile(
                    label: "Load 1/5/15", icon: "chart.line.uptrend.xyaxis",
                    value: { String(format: "%.2f", $0.s.loadAverage.first ?? 0) },
                    detail: { source in
                        let loads = source.s.loadAverage
                        return String(format: "%.2f · %.2f", loads.count > 1 ? loads[1] : 0, loads.count > 2 ? loads[2] : 0)
                    },
                    history: { $0.monitor.loadHistory }
                )
                LiveStatTile(
                    label: "Processes", icon: "list.number",
                    value: { Format.count($0.s.processCount) }, detail: { "up \(Format.duration($0.s.uptime))" }
                )
            }
            Card("Total CPU · live", trailing: "user + system") {
                LiveChartView(spec: PerformanceColors.cpuChart, height: 160)
            }
            Card("Load average · live") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "1-min load", color: { _ in Theme.warning }, values: { $0.monitor.loadHistory })],
                        liveMax: { max(Double($0.s.cpu.cores.count), ($0.monitor.loadHistory.max() ?? 1) * 1.2) },
                        format: { String(format: "%.2f", $0) }
                    ),
                    height: 110
                )
            }
            SectionHeader(title: "Per core", detail: "\(cores) cores")
            TileGrid(minWidth: 150) {
                ForEach(0..<cores, id: \.self) { index in
                    LiveStatTile(
                        label: "Core \(index)", liveTint: { PerformanceColors.load(Self.core(index, $0)) },
                        value: { Format.percent(Self.core(index, $0)) },
                        history: { source in
                            let cores = source.monitor.coreHistory
                            return index < cores.count ? cores[index] : []
                        }
                    )
                }
            }
        }
    }
}

// MARK: - Heavy consumers

struct PerformanceHeavyConsumersScreen: View {
    @EnvironmentObject private var nav: Navigator
    private static let me = NSUserName()

    var body: some View {
        ScreenScaffold("Heavy Consumers", subtitle: "By CPU and memory use") {
            Button("Refresh") { Task { await SystemMonitor.shared.refreshProcesses() } }.buttonStyle(EditorialButtonStyle(kind: .secondary))
        } content: {
            TileGrid {
                LiveStatTile(
                    label: "Processes", icon: "list.number",
                    value: { _ in Format.count(LiveProcesses.shared.all.count) },
                    detail: { _ in "\(Format.count(LiveProcesses.shared.group(Self.me)?.count ?? 0)) yours" }
                )
                LiveStatTile(
                    label: "Σ CPU", icon: "cpu",
                    value: { _ in String(format: "%.0f%%", LiveProcesses.shared.totals.cpu) }, detail: { _ in "sum across cores" },
                    history: { $0.monitor.cpuHistory }
                )
                LiveStatTile(
                    label: "Σ Resident", icon: "memorychip",
                    value: { _ in Format.memory(LiveProcesses.shared.totals.memory) }, detail: { _ in "RSS of all processes" },
                    history: { $0.monitor.memoryBytesHistory }
                )
                LiveStatTile(
                    label: "Top CPU", icon: "flame",
                    value: { _ in LiveProcesses.shared.byCPU.first?.name ?? "—" },
                    detail: { _ in LiveProcesses.shared.byCPU.first.map { String(format: "%.1f%%", $0.cpu) } ?? "" }
                )
                LiveStatTile(
                    label: "Top memory", icon: "shippingbox",
                    value: { _ in LiveProcesses.shared.byMemory.first?.name ?? "—" },
                    detail: { _ in LiveProcesses.shared.byMemory.first.map { Format.memory($0.memory) } ?? "" }
                )
            }
            HStack(alignment: .top, spacing: 16) {
                Card("By CPU") {
                    ForEach(0..<10, id: \.self) { rank in
                        PerformanceProcessBar(rank: rank, order: .cpu, value: PerformanceProcessBar.cpuOnly, tint: PerformanceProcessBar.byLoad)
                    }
                    Button("All by CPU") { nav.push(.performance(.topCPU)) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                }
                Card("By memory") {
                    ForEach(0..<10, id: \.self) { rank in
                        PerformanceProcessBar(rank: rank, order: .memory, value: PerformanceProcessBar.memoryOnly, tint: PerformanceProcessBar.inInfo)
                    }
                    Button("All by memory") { nav.push(.performance(.topMemory)) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                }
            }
        }
    }
}

struct PerformanceProcessListScreen: View {
    let byMemory: Bool
    @StateObject private var model: PerformanceProcessModel

    init(byMemory: Bool) {
        self.byMemory = byMemory
        _model = StateObject(wrappedValue: PerformanceProcessModel(order: byMemory ? .memory : .cpu, limit: 150))
    }

    var body: some View {
        ScreenScaffold(byMemory ? "Top Memory Processes" : "Top CPU Processes", subtitle: "Click a process for details") {
            Button("Refresh") { Task { await SystemMonitor.shared.refreshProcesses() } }.buttonStyle(EditorialButtonStyle(kind: .secondary))
        } content: {
            TileGrid {
                LiveStatTile(
                    label: "Matching", icon: "line.3.horizontal.decrease",
                    value: { [model] _ in Format.count(model.current.matching) },
                    detail: { _ in "of \(Format.count(LiveProcesses.shared.all.count))" }
                )
                if byMemory {
                    LiveStatTile(
                        label: "Σ Resident", icon: "memorychip",
                        value: { [model] _ in Format.memory(model.current.memory) }, history: { $0.monitor.memoryBytesHistory }
                    )
                } else {
                    LiveStatTile(
                        label: "Σ CPU", icon: "cpu",
                        value: { [model] _ in String(format: "%.0f%%", model.current.cpu) }, history: { $0.monitor.cpuHistory }
                    )
                }
                LiveStatTile(label: "Users", icon: "person.2", value: { [model] _ in Format.count(model.current.users) })
            }
            HStack {
                SearchField(text: $model.query, prompt: "Filter by name or pid")
                Toggle("Only my processes", isOn: $model.onlyMine).toggleStyle(.checkbox)
                Spacer()
            }
            if !model.loaded {
                LoadingPanel(text: "Sampling processes…")
            } else if model.count == 0 {
                EmptyPanel(icon: "magnifyingglass", title: "No matches")
            } else {
                Card(nil, trailing: "\(model.count) shown") {
                    ForEach(0..<model.count, id: \.self) { rank in
                        PerformanceProcessBar(
                            rank: rank, in: model,
                            label: { "\($0.name)  ·  pid \($0.pid)  ·  \($0.user)" },
                            value: byMemory ? PerformanceProcessBar.memoryOnly : PerformanceProcessBar.cpuAndMemory,
                            tint: byMemory ? PerformanceProcessBar.inInfo : PerformanceProcessBar.byLoad
                        )
                    }
                }
            }
        }
    }
}

struct PerformanceProcessDetailScreen: View {
    let pid: Int32
    @ObservedObject private var store = PerformanceStore.shared
    @StateObject private var focus: PerformanceProcessFocus
    @State private var info: (path: String, started: String, threads: String, ppid: String, state: String)?

    init(pid: Int32) {
        self.pid = pid
        _focus = StateObject(wrappedValue: PerformanceProcessFocus(pid: pid))
    }

    @MainActor
    private static func sample(_ pid: Int32) -> ProcessSample? { LiveProcesses.shared.process(pid) }

    var body: some View {
        let pid = pid
        let shape = focus.shape
        let mine = shape.user == NSUserName()
        let app = NSRunningApplication(processIdentifier: pid)
        let name = shape.name ?? app?.localizedName
        ScreenScaffold(name ?? "Process \(pid)", subtitle: info?.path.isEmpty == false ? Format.abbreviated(info!.path) : "pid \(pid)") {
            if let path = info?.path, path.hasPrefix("/") {
                Button("Reveal") { EngineActions.reveal(path) }.buttonStyle(EditorialButtonStyle(kind: .secondary))
            }
        } content: {
            if !shape.running && shape.listed {
                EmptyPanel(icon: "xmark.circle", title: "Process has exited", message: "pid \(pid) is no longer running.")
            }
            TileGrid {
                LiveStatTile(
                    label: "CPU", icon: "cpu",
                    liveTint: { _ in PerformanceColors.load((Self.sample(pid)?.cpu ?? 0) / 100) },
                    value: { _ in String(format: "%.1f%%", Self.sample(pid)?.cpu ?? 0) },
                    history: { $0.store.processCPU[pid] ?? [] }
                )
                LiveStatTile(
                    label: "Resident memory", icon: "memorychip",
                    value: { _ in Format.memory(Self.sample(pid)?.memory ?? 0) },
                    detail: { Format.percent(Double(Self.sample(pid)?.memory ?? 0) / Double(max(1, $0.s.memory.total)), digits: 1) + " of RAM" },
                    history: { $0.store.processMemory[pid] ?? [] }
                )
                StatTile(label: "User", value: shape.user ?? "—", icon: "person")
                StatTile(label: "Threads", value: info?.threads ?? "…", icon: "line.3.horizontal")
            }
            Card("CPU & memory · live") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "CPU", color: { _ in Theme.accent }, values: { $0.store.processCPU[pid] ?? [] })],
                        liveMax: { max(100, ($0.store.processCPU[pid]?.max() ?? 0) * 1.1) },
                        capacity: MonitorStore.historyLength, format: { String(format: "%.1f%%", $0) }
                    ),
                    height: 100
                )
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "Memory", color: { _ in Theme.info }, values: { $0.store.processMemory[pid] ?? [] })],
                        capacity: MonitorStore.historyLength, format: { Format.memory(Int64($0)) }
                    ),
                    height: 100
                )
            }
            .liveCardNote(like: "120 samples") { "\($0.store.processCPU[pid]?.count ?? 0) samples" }
            Card("Details") {
                KeyValueRow(key: "PID", value: "\(pid)", mono: true)
                KeyValueRow(key: "Parent PID", value: info?.ppid ?? "—", mono: true)
                KeyValueRow(key: "State", value: info?.state ?? "—", mono: true)
                KeyValueRow(key: "Started", value: info?.started ?? "—")
                KeyValueRow(key: "Executable", value: info?.path ?? "—", mono: true)
                if let app {
                    KeyValueRow(key: "Application", value: app.localizedName ?? "—")
                    KeyValueRow(key: "Bundle ID", value: app.bundleIdentifier ?? "—", mono: true)
                }
            }
            Card("Actions") {
                HStack(spacing: 10) {
                    ConfirmButton(title: "Quit", message: "Sends SIGTERM to \(name ?? "pid \(pid)"). Unsaved work in that app may be lost.",
                                  kind: .secondary, disabled: !mine || !shape.running) {
                        store.terminate(pid: pid, name: shape.name ?? "\(pid)", force: false)
                    }
                    ConfirmButton(title: "Force Quit", message: "Sends SIGKILL to \(name ?? "pid \(pid)"). The process ends immediately without saving.",
                                  kind: .destructive, disabled: !mine || !shape.running) {
                        store.terminate(pid: pid, name: shape.name ?? "\(pid)", force: true)
                    }
                    Spacer()
                    if !mine && shape.running {
                        Text("Owned by \(shape.user ?? "another user") — MacLean only quits your own processes.")
                            .font(Type.text(11)).foregroundStyle(Theme.muted)
                    }
                }
            }
        }
        .task {
            let id = pid
            let result = await engine { PerformanceShell.processInfo(pid: id) }
            info = result
        }
    }
}

// MARK: - Energy

struct PerformanceEnergyScreen: View {
    @ObservedObject private var store = PerformanceStore.shared
    // Whether there is a battery, and what the thermal state is: these lay
    // the screen out and change rarely. The readings are live slots.
    @ObservedObject private var shape = LiveShape.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let facts = shape.facts
        ScreenScaffold("Energy", subtitle: "Battery, thermal state, CPU draw and apps keeping your Mac awake") {
            Button("Sleep blockers") { nav.push(.performance(.sleepAssertions)) }.buttonStyle(EditorialButtonStyle(kind: .secondary))
        } content: {
            TileGrid {
                if facts.hasBattery {
                    LiveStatTile(
                        label: "Battery", icon: facts.charging ? "battery.100.bolt" : "battery.75",
                        tint: facts.batteryLow ? Theme.danger : Theme.success,
                        value: { "\($0.s.battery?.percent ?? 0)%" },
                        detail: { source in
                            guard let battery = source.s.battery else { return "" }
                            if battery.isCharging { return "charging" }
                            if battery.onAC { return "on AC" }
                            return battery.minutesRemaining.map { "\(Format.duration(TimeInterval($0 * 60))) left" } ?? "on battery"
                        }
                    )
                    LiveStatTile(
                        label: "Health", icon: "heart",
                        value: { $0.s.battery?.healthFraction.map { Format.percent($0) } ?? "—" },
                        detail: { $0.s.battery?.condition ?? "condition n/a" }
                    )
                    LiveStatTile(label: "Cycles", icon: "arrow.clockwise", value: { $0.s.battery?.cycleCount.map { Format.count($0) } ?? "—" })
                    LiveStatTile(
                        label: "Temperature", icon: "thermometer",
                        value: { $0.s.battery?.temperatureC.map { String(format: "%.1f °C", $0) } ?? "—" }
                    )
                } else {
                    StatTile(label: "Power", value: "AC", detail: "no internal battery", icon: "powerplug")
                }
                StatTile(label: "Thermal", value: facts.thermalTitle, tint: facts.thermal == .nominal ? Theme.success : Theme.warning, icon: "thermometer.medium")
                LiveStatTile(label: "CPU", icon: "cpu", value: { Format.percent($0.s.cpu.total) }, history: { $0.monitor.cpuHistory })
                StatTile(label: "Sleep blockers", value: store.assertionState.loadedAt == nil ? "…" : Format.count(store.assertions.count), icon: "moon.zzz")
            }
            if facts.hasBattery, facts.batteryHasCapacity {
                Card("Battery") {
                    HStack(spacing: 24) {
                        LiveRing(
                            caption: "charge", size: 110, spoken: "Battery charge", sample: "100%",
                            tint: { _ in Theme.success },
                            value: { Double($0.s.battery?.percent ?? 0) / 100 },
                            label: { "\($0.s.battery?.percent ?? 0)%" }
                        )
                        LiveRing(
                            caption: "health", size: 110, spoken: "Battery health", sample: "100%",
                            tint: { ($0.s.battery?.healthFraction ?? 1) < 0.8 ? Theme.warning : Theme.accent },
                            value: { $0.s.battery?.healthFraction ?? 0 },
                            label: { Format.percent($0.s.battery?.healthFraction ?? 0) }
                        )
                        VStack(alignment: .leading) {
                            LiveKeyValueRow(key: "Design capacity", value: { $0.s.battery?.designCapacity.map { "\($0) mAh" } ?? "—" })
                            LiveKeyValueRow(key: "Max capacity", value: { $0.s.battery?.maxCapacity.map { "\($0) mAh" } ?? "—" })
                            LiveKeyValueRow(key: "Power source", value: { ($0.s.battery?.onAC ?? true) ? "AC adapter" : "Battery" })
                        }
                    }
                }
            }
            Card("CPU draw · live") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "CPU", color: { _ in Theme.accent }, values: { $0.monitor.cpuHistory })],
                        maxValue: 1, format: { Format.percent($0) }
                    ),
                    height: 130
                )
            }
            Card("Highest energy impact (CPU) · live") {
                ForEach(0..<8, id: \.self) { rank in
                    PerformanceProcessBar(rank: rank, order: .cpu, value: PerformanceProcessBar.cpuOnly, tint: PerformanceProcessBar.byLoad)
                }
            }
        }
        .task { if store.assertionState.loadedAt == nil { await store.loadAssertions() } }
    }
}

struct PerformanceAssertionsScreen: View {
    @ObservedObject private var store = PerformanceStore.shared
    @EnvironmentObject private var nav: Navigator

    private func pid(of line: String) -> Int32? {
        let digits = line.dropFirst(4).prefix { $0.isNumber }
        return Int32(digits)
    }

    var body: some View {
        let byType = Dictionary(grouping: store.assertions) { line -> String in
            ["PreventUserIdleSystemSleep", "PreventUserIdleDisplaySleep", "PreventSystemSleep", "NoIdleSleepAssertion", "NoDisplaySleepAssertion", "UserIsActive", "BackgroundTask"]
                .first { line.contains($0) } ?? "Other"
        }
        ScreenScaffold("Sleep Blockers", subtitle: "What is keeping this Mac awake") {
            RefreshLine(state: store.assertionState) { Task { await store.loadAssertions() } }
        } content: {
            TileGrid {
                StatTile(label: "Assertions", value: Format.count(store.assertions.count), icon: "moon.zzz")
                StatTile(label: "Processes", value: Format.count(Set(store.assertions.compactMap(pid(of:))).count), icon: "app")
                StatTile(label: "Prevent sleep", value: Format.count(store.assertions.filter { $0.contains("PreventUserIdleSystemSleep") || $0.contains("PreventSystemSleep") }.count),
                         tint: Theme.warning, icon: "bed.double")
                StatTile(label: "Keep display on", value: Format.count(store.assertions.filter { $0.contains("DisplaySleep") }.count), icon: "display")
            }
            switch store.assertionState {
            case .idle, .loading: LoadingPanel(text: "Reading power assertions…")
            case .failed(let message): ErrorPanel(message: message) { Task { await store.loadAssertions() } }
            case .loaded:
                if store.assertions.isEmpty {
                    EmptyPanel(icon: "checkmark.seal", title: "Nothing is keeping your Mac awake")
                } else {
                    ForEach(byType.keys.sorted(), id: \.self) { key in
                        Card(key, trailing: "\(byType[key]?.count ?? 0)") {
                            ForEach(byType[key] ?? [], id: \.self) { line in
                                HStack(alignment: .top) {
                                    Text(line).font(Type.mono(10)).foregroundStyle(Theme.ink).textSelection(.enabled).lineLimit(3)
                                    Spacer()
                                    if let id = pid(of: line) {
                                        Button("pid \(id)") { nav.push(.performance(.processDetail(id))) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        .task { await store.loadAssertions() }
    }
}
