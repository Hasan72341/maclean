import MacLeanCore
import SwiftUI

struct PerformanceOverviewScreen: View {
    @ObservedObject private var store = PerformanceStore.shared
    // What changes a few times a day (the pressure level, the thermal state):
    // the readings themselves are live slots.
    @ObservedObject private var shape = LiveShape.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let facts = shape.facts
        ScreenScaffold("Performance", subtitle: "Startup items, memory, snapshots and maintenance — all live from this Mac") {
            Button("Rescan") { rescan() }
                .buttonStyle(EditorialButtonStyle(kind: .secondary))
                .disabled(store.startupState.isLoading || store.snapshotState.isLoading)
        } content: {
            TileGrid {
                PerformanceTapTile(route: .startupItems) {
                    StatTile(label: "Startup items", value: store.startupState.loadedAt == nil ? "…" : Format.count(store.startupItems.count),
                             detail: "\(Format.count(store.items(.running).count)) running now", icon: "power")
                }
                PerformanceTapTile(route: .brokenItems) {
                    StatTile(label: "Broken", value: store.startupState.loadedAt == nil ? "…" : Format.count(store.items(.broken).count),
                             detail: "missing programs", tint: store.items(.broken).isEmpty ? Theme.success : Theme.warning, icon: "exclamationmark.triangle")
                }
                PerformanceTapTile(route: .snapshots) {
                    StatTile(label: "Local snapshots", value: store.snapshotState.loadedAt == nil ? "…" : Format.count(store.snapshots.count),
                             detail: store.snapshots.first.flatMap(\.date).map { "newest \(Format.relative($0))" } ?? "Time Machine", icon: "clock.arrow.circlepath")
                }
                PerformanceTapTile(route: .memory) {
                    LiveStatTile(
                        label: "Memory used", icon: "memorychip", tint: PerformanceColors.pressure(facts.pressureLevel),
                        value: { Format.percent($0.s.memory.usedFraction) },
                        detail: { "\(Format.bytes($0.s.memory.used)) of \(Format.bytes($0.s.memory.total)) · \($0.s.memory.pressureTitle)" },
                        history: { $0.monitor.memoryHistory }
                    )
                }
                PerformanceTapTile(route: .cpu) {
                    LiveStatTile(
                        label: "CPU", icon: "cpu",
                        value: { Format.percent($0.s.cpu.total) }, detail: { String(format: "load %.2f", $0.s.loadAverage.first ?? 0) },
                        history: { $0.monitor.cpuHistory }
                    )
                }
                PerformanceTapTile(route: .energy) {
                    LiveStatTile(
                        label: "Thermal", icon: "thermometer.medium", tint: facts.thermal == .nominal ? Theme.success : Theme.warning,
                        value: { $0.s.thermalTitle },
                        detail: { $0.s.battery.map { "battery \($0.percent)%\($0.isCharging ? " · charging" : "")" } ?? "AC power" }
                    )
                }
            }

            HStack(alignment: .top, spacing: 16) {
                Card("Memory · live", trailing: "pressure \(facts.pressureTitle.lowercased())") {
                    LiveChartView(spec: PerformanceColors.memoryChart, height: 130)
                    PerformanceColors.liveMemoryBar
                }
                Card("CPU · live", trailing: "\(facts.coreCount) cores") {
                    LiveChartView(spec: PerformanceColors.cpuChart, height: 130)
                    HStack {
                        LiveText(.text(11), color: { _ in Theme.muted }, label: "Processes") { "\(Format.count($0.s.processCount)) processes" }
                        LiveText(.mono(10), color: { _ in Theme.faint }, align: .trailing, label: "Uptime") { "up \(Format.duration($0.s.uptime))" }
                    }
                }
            }

            HStack(alignment: .top, spacing: 16) {
                Card("Startup items by kind", trailing: store.startupState.loadedAt.map { "scanned \(Format.relative($0))" }) {
                    if store.startupState.isLoading && store.startupItems.isEmpty {
                        LoadingPanel(text: "Reading launchd jobs…")
                    } else {
                        let total = Double(max(1, store.startupItems.count))
                        ForEach([PerformanceStartupFilter.userAgents, .globalAgents, .daemons, .running, .broken], id: \.self) { filter in
                            BarRow(label: filter.title, value: Double(store.items(filter).count), total: total,
                                   valueText: Format.count(store.items(filter).count),
                                   tint: filter == .broken ? Theme.warning : Theme.accent) {
                                nav.push(.performance(PerformanceStartupFilter.route(filter)))
                            }
                        }
                    }
                }
                Card("Heavy consumers · live") {
                    ForEach(0..<5, id: \.self) { rank in
                        PerformanceProcessBar(rank: rank, order: .cpu, value: PerformanceProcessBar.cpuAndMemory)
                    }
                    Button("All heavy consumers") { nav.push(.performance(.heavyConsumers)) }
                        .buttonStyle(EditorialButtonStyle(kind: .inline))
                }
                .liveCardNote(like: "0,000 procs") { _ in "\(Format.count(LiveProcesses.shared.all.count)) procs" }
            }

            SectionHeader(title: "Maintenance", detail: "\(PerformanceTask.available.count) tasks")
            PerformanceTaskGrid()

            SectionHeader(title: "Explore")
            VStack(spacing: 8) {
                NavRow(icon: "power", title: "Startup Items", subtitle: "All launch agents and daemons, grouped by location",
                       value: Format.count(store.startupItems.count), route: .performance(.startupItems))
                NavRow(icon: "person.crop.square", title: "Login Items", subtitle: "Apps that open when you log in (System Events)",
                       value: store.loginState.loadedAt == nil ? nil : Format.count(store.loginItems.count), route: .performance(.loginItems))
                NavRow(icon: "clock.arrow.circlepath", title: "Local Snapshots", subtitle: "Time Machine snapshots holding purgeable space",
                       value: Format.count(store.snapshots.count), route: .performance(.snapshots))
                NavRow(icon: "memorychip", title: "Memory", subtitle: "Live composition, pressure, Free up RAM",
                       liveValue: { Format.bytes($0.s.memory.used) }, liveSample: "000.00 GB", route: .performance(.memory))
                NavRow(icon: "cpu", title: "CPU Load", subtitle: "Per-core live load and load averages",
                       liveValue: { Format.percent($0.s.cpu.total) }, liveSample: "100%", route: .performance(.cpu))
                NavRow(icon: "flame", title: "Heavy Consumers", subtitle: "Top CPU and memory processes",
                       route: .performance(.heavyConsumers))
                if facts.hasBattery {
                    NavRow(icon: "bolt.batteryblock", title: "Energy", subtitle: "Battery, thermal state and sleep blockers",
                           liveValue: { $0.s.battery.map { "\($0.percent)%" } ?? "" }, liveSample: "100%", route: .performance(.energy))
                } else {
                    NavRow(icon: "bolt.batteryblock", title: "Energy", subtitle: "Battery, thermal state and sleep blockers",
                           route: .performance(.energy))
                }
                NavRow(icon: "wrench.and.screwdriver", title: "Maintenance", subtitle: "Run macOS maintenance tasks with full output",
                       value: "\(PerformanceTask.available.count)", route: .performance(.maintenance))
                NavRow(icon: "list.bullet.rectangle", title: "Maintenance History", subtitle: "Every task run with exit status and output",
                       value: Format.count(store.history.count), route: .performance(.maintenanceHistory))
            }
        }
        .onAppear {
            store.loadStartupIfNeeded()
            store.loadSnapshotsIfNeeded()
        }
    }

    private func rescan() {
        Task {
            await store.loadStartup()
            await store.loadSnapshots()
            await store.loadMemory()
        }
    }
}

extension PerformanceStartupFilter {
    static func route(_ filter: PerformanceStartupFilter) -> PerformanceRoute {
        switch filter {
        case .all: return .startupItems
        case .userAgents: return .userAgents
        case .globalAgents: return .globalAgents
        case .daemons: return .launchDaemons
        case .broken: return .brokenItems
        case .running: return .runningItems
        }
    }
}

/// Makes any tile push a route when clicked.
struct PerformanceTapTile<Content: View>: View {
    let route: PerformanceRoute
    @ViewBuilder var content: () -> Content
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        Button { nav.push(.performance(route)) } label: { content() }
            .buttonStyle(.plain)
    }
}

enum PerformanceColors {
    static func pressure(_ level: Int) -> Color {
        switch level {
        case 4: return Theme.danger
        case 2: return Theme.warning
        default: return Theme.success
        }
    }

    static func load(_ fraction: Double) -> Color {
        fraction > 0.85 ? Theme.danger : fraction > 0.6 ? Theme.warning : Theme.accent
    }

    static func memorySegments(_ m: MemorySample) -> [StackedBar.Segment] {
        [
            .init(label: "App", value: Double(m.appMemory), color: Theme.accent, text: Format.bytes(m.appMemory)),
            .init(label: "Wired", value: Double(m.wired), color: Theme.danger, text: Format.bytes(m.wired)),
            .init(label: "Compressed", value: Double(m.compressed), color: Theme.info, text: Format.bytes(m.compressed)),
            .init(label: "Cached", value: Double(m.cached), color: Theme.warning, text: Format.bytes(m.cached)),
            .init(label: "Free", value: Double(m.free), color: Theme.success, text: Format.bytes(m.free)),
        ]
    }
}
