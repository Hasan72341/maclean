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
        ScreenScaffold("Performance", subtitle: "What starts with your Mac, and the tasks that keep it quick") {
            Button("Rescan") { rescan() }
                .buttonStyle(EditorialButtonStyle(kind: .secondary))
                .disabled(store.startupState.isLoading || store.snapshotState.isLoading)
        } content: {
            TileGrid {
                PerformanceTapTile(route: .performance(.startupItems)) {
                    StatTile(label: "Startup items", value: store.startupState.loadedAt == nil ? "…" : Format.count(store.startupItems.count),
                             detail: "\(Format.count(store.items(.running).count)) running now", icon: "power")
                }
                PerformanceTapTile(route: .performance(.brokenItems)) {
                    StatTile(label: "Broken", value: store.startupState.loadedAt == nil ? "…" : Format.count(store.items(.broken).count),
                             detail: "missing programs", tint: store.items(.broken).isEmpty ? Theme.success : Theme.warning, icon: "exclamationmark.triangle")
                }
                PerformanceTapTile(route: .performance(.snapshots)) {
                    StatTile(label: "Local snapshots", value: store.snapshotState.loadedAt == nil ? "…" : Format.count(store.snapshots.count),
                             detail: store.snapshots.first.flatMap(\.date).map { "newest \(Format.relative($0))" } ?? "Time Machine", icon: "clock.arrow.circlepath")
                }
                PerformanceTapTile(route: .monitor(.memoryOverview)) {
                    LiveStatTile(
                        label: "Memory used", icon: "memorychip",
                        liveTint: Levels.memory, value: { Format.percent($0.s.memory.usedFraction) },
                        detail: { "\(Format.memory($0.s.memory.used)) of \(Format.memory($0.s.memory.total)) · \($0.s.memory.pressureTitle)" },
                        history: { $0.monitor.memoryHistory }
                    )
                }
                PerformanceTapTile(route: .monitor(.cpuOverview)) {
                    LiveStatTile(
                        label: "CPU", icon: "cpu",
                        liveTint: Levels.cpu, value: { Format.percent($0.s.cpu.total) }, detail: { String(format: "load %.2f", $0.s.loadAverage.first ?? 0) },
                        history: { $0.monitor.cpuHistory }
                    )
                }
                PerformanceTapTile(route: .monitor(.thermal)) {
                    LiveStatTile(
                        label: "Thermal", icon: "thermometer.medium", tint: MonitorFmt.thermalTint(facts.thermal),
                        value: { $0.s.thermalTitle },
                        detail: { $0.s.battery.map { "battery \($0.percent)%\($0.isCharging ? " · charging" : "")" } ?? "AC power" }
                    )
                }
            }

            HStack(alignment: .top, spacing: 16) {
                Card("Startup items by kind", trailing: store.startupState.loadedAt.map { "scanned \(Format.relative($0))" }) {
                    if store.startupState.isLoading && store.startupItems.isEmpty {
                        LoadingPanel(text: "Reading startup items…")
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
                Card("Busiest processes · live") {
                    ForEach(0..<5, id: \.self) { rank in
                        PerformanceProcessBar(rank: rank, order: .cpu, value: PerformanceProcessBar.cpuAndMemory)
                    }
                    Button("All processes") { nav.push(.monitor(.processList)) }
                        .buttonStyle(EditorialButtonStyle(kind: .inline))
                }
                .liveCardNote(like: "0,000 procs") { _ in "\(Format.count(LiveProcesses.shared.all.count)) procs" }
            }

            SectionHeader(title: "Maintenance", detail: "\(PerformanceTask.available.count) tasks")
            PerformanceTaskGrid()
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
    let route: Route
    @ViewBuilder var content: () -> Content
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        Button { nav.push(route) } label: { content() }
            .buttonStyle(.plain)
    }
}

enum PerformanceColors {
    static func pressure(_ level: Int) -> Color {
        Theme.pressure(level)
    }

    static func load(_ fraction: Double) -> Color {
        Theme.load(fraction)
    }
}
