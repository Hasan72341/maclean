import MacLeanCore
import SwiftUI

struct MonitorDashboardScreen: View {
    // Nothing here observes the monitor: every number, graph and ring that
    // changes with a sample is a live slot, drawn by the surface's Metal
    // layer. `LiveShape` carries the few facts that change what SwiftUI
    // itself draws (a colour, an icon, a title), and those change rarely.
    @ObservedObject private var shape = LiveShape.shared
    @ObservedObject private var log = ActivityLog.shared
    @Environment(\.isCompactWidth) private var compact

    var body: some View {
        ScreenScaffold(
            "Dashboard",
            subtitle: shape.paused ? "Live sampling paused" : "Live system health · sampling every \(String(format: "%g", shape.intervalSeconds))s",
            actions: { MonitorPauseButton() }
        ) {
            LiveSurface {
                VStack(alignment: .leading, spacing: compact ? 14 : 20) {
                    healthCard
                    tiles
                    Card("CPU & memory · live") {
                        LiveChartView(
                            spec: LiveChartSpec(
                                series: [
                                    .init(label: "CPU", color: { _ in Theme.accent }, values: { $0.monitor.cpuHistory }),
                                    .init(label: "Memory", color: { _ in Theme.info }, fill: false, values: { $0.monitor.memoryHistory }),
                                ],
                                maxValue: 1,
                                format: { MonitorFmt.cpu($0) }
                            ),
                            height: 150
                        )
                    }
                    .overlay(alignment: .topTrailing) {
                        LiveText(.mono(10), color: { _ in Theme.faint }, width: .like("last 120 samples"), align: .trailing) {
                            "last \($0.monitor.cpuHistory.count) samples"
                        }
                        .padding(16)
                    }
                }
            }
            // What follows is usually scrolled out of view. A lazy stack builds
            // a section only once it is scrolled to, and each live one has a
            // surface of its own, which draws only while it is on screen.
            LazyVStack(alignment: .leading, spacing: compact ? 14 : 20) {
                DashboardFlowCharts()
                quickActions
                DashboardExplore()
                recentActivity
            }
        }
    }

    private var healthCard: some View {
        MonitorLink(route: .healthScore) {
            Card("System health", trailing: "\(shape.facts.pressureTitle) pressure · \(shape.facts.thermalTitle) thermal") {
                HStack(alignment: .center, spacing: 22) {
                    LiveRing(
                        caption: "health", size: 128, lineWidth: 11, spoken: "System health",
                        tint: { MonitorFmt.healthTint($0.s.healthScore) },
                        value: { Double($0.s.healthScore) / 100 },
                        label: { "\($0.s.healthScore)" }
                    )
                    VStack(alignment: .leading, spacing: 8) {
                        LiveChartView(
                            spec: LiveChartSpec(
                                series: [.init(label: "Score", color: { MonitorFmt.healthTint($0.s.healthScore) }, values: { $0.monitor.healthHistory })],
                                maxValue: 100
                            ),
                            height: 92
                        )
                        HStack(spacing: 16) {
                            LiveKeyValueRow(key: "Uptime") { Format.duration($0.s.uptime) }
                            LiveKeyValueRow(key: "Processes") { Format.count($0.s.processCount) }
                            LiveKeyValueRow(key: "Load (1m)") { MonitorFmt.load($0.s.loadAverage.first ?? 0) }
                        }
                    }
                }
            }
        }
    }

    private var tiles: some View {
        let facts = shape.facts
        return TileGrid(minWidth: 180) {
            MonitorLink(route: .cpuOverview) {
                LiveStatTile(
                    label: "CPU", icon: "cpu", tint: Theme.accent,
                    value: { MonitorFmt.cpu($0.s.cpu.total) },
                    detail: { "user \(MonitorFmt.cpu($0.s.cpu.user)) · sys \(MonitorFmt.cpu($0.s.cpu.system))" },
                    history: { $0.monitor.cpuHistory }
                )
            }
            MonitorLink(route: .memoryOverview) {
                LiveStatTile(
                    label: "Memory", icon: "memorychip", tint: Theme.info,
                    value: { Format.bytes($0.s.memory.used) },
                    detail: { "of \(Format.bytes($0.s.memory.total)) · \(MonitorFmt.cpu($0.s.memory.usedFraction))" },
                    history: { $0.monitor.memoryHistory }
                )
            }
            MonitorLink(route: .diskOverview) {
                LiveStatTile(
                    label: "Disk free", icon: "internaldrive", tint: facts.diskTint,
                    value: { Format.bytes($0.s.disk.available) },
                    detail: { "\(MonitorFmt.cpu($0.s.disk.usedFraction)) used of \(Format.bytes($0.s.disk.total))" }
                )
            }
            MonitorLink(route: .networkOverview) {
                LiveStatTile(
                    label: "Net down", icon: "arrow.down.circle", tint: Theme.success,
                    value: { Format.rate($0.s.network.rxPerSec) },
                    detail: { "total \(Format.bytes($0.s.network.rxTotal))" },
                    history: { $0.monitor.netRxHistory }
                )
            }
            MonitorLink(route: .networkOverview) {
                LiveStatTile(
                    label: "Net up", icon: "arrow.up.circle", tint: Theme.accent,
                    value: { Format.rate($0.s.network.txPerSec) },
                    detail: { "total \(Format.bytes($0.s.network.txTotal))" },
                    history: { $0.monitor.netTxHistory }
                )
            }
            MonitorLink(route: .diskIO) {
                LiveStatTile(
                    label: "Disk I/O", icon: "arrow.left.arrow.right", tint: Theme.warning,
                    value: { Format.rate($0.s.disk.readPerSec + $0.s.disk.writePerSec) },
                    detail: { "R \(Format.rate($0.s.disk.readPerSec)) · W \(Format.rate($0.s.disk.writePerSec))" },
                    history: { zip($0.monitor.diskReadHistory, $0.monitor.diskWriteHistory).map { $0 + $1 } }
                )
            }
            MonitorLink(route: .battery) {
                if facts.hasBattery {
                    LiveStatTile(
                        label: "Battery", icon: facts.charging ? "battery.100.bolt" : "battery.75",
                        tint: facts.batteryLow ? Theme.danger : Theme.success,
                        value: { "\($0.s.battery?.percent ?? 0)%" },
                        detail: { Self.batteryDetail($0.s.battery) },
                        history: { $0.store.batteryHistory }
                    )
                } else {
                    StatTile(label: "Power", value: "AC", detail: "no internal battery", icon: "powerplug")
                }
            }
            MonitorLink(route: .thermal) {
                LiveStatTile(
                    label: "Uptime", icon: "clock", tint: MonitorFmt.thermalTint(facts.thermal),
                    value: { Format.duration($0.s.uptime) },
                    detail: { "thermal \($0.s.thermalTitle.lowercased())" }
                )
            }
            MonitorLink(route: .processList) {
                LiveStatTile(
                    label: "Processes", icon: "list.bullet.rectangle",
                    value: { Format.count($0.s.processCount) },
                    detail: { "load \($0.s.loadAverage.map { MonitorFmt.load($0) }.joined(separator: " "))" },
                    history: { $0.store.processCountHistory }
                )
            }
            MonitorLink(route: .memoryPressure) {
                LiveStatTile(
                    label: "Swap", icon: "arrow.triangle.swap", tint: facts.pressureLevel >= 2 ? Theme.warning : Theme.ink,
                    value: { Format.bytes($0.s.memory.swapUsed) },
                    detail: { "of \(Format.bytes($0.s.memory.swapTotal)) · \($0.s.memory.pressureTitle.lowercased())" },
                    history: { $0.monitor.swapHistory }
                )
            }
        }
    }

    private static func batteryDetail(_ battery: BatterySample?) -> String {
        guard let battery else { return "" }
        if battery.isCharging { return "charging" }
        if battery.onAC { return "on AC power" }
        return battery.minutesRemaining.map { "\(Format.duration(Double($0) * 60)) left" } ?? "on battery"
    }

    private var quickActions: some View {
        VStack(alignment: .leading, spacing: 8) {
            SectionHeader(title: "Quick actions", detail: "jump to a toolkit")
            TileGrid(minWidth: 260) {
                NavRow(icon: "archivebox", title: "Smart Scan", subtitle: "System junk, caches, logs, trash", tint: Theme.accent) { Navigator.shared.go(.cleanup) }
                NavRow(icon: "square.stack.3d.up", title: "Applications", subtitle: "Uninstall apps and leftovers", tint: Theme.info) { Navigator.shared.go(.apps) }
                NavRow(icon: "hand.raised", title: "Privacy", subtitle: "Browser data, recent items", tint: Theme.warning) { Navigator.shared.go(.privacy) }
                NavRow(icon: "speedometer", title: "Performance", subtitle: "Login items, maintenance", tint: Theme.success) { Navigator.shared.go(.performance) }
                NavRow(icon: "internaldrive", title: "Space & Files", subtitle: "Large files, duplicates", tint: Theme.info) { Navigator.shared.go(.space) }
                NavRow(icon: "shield.lefthalf.filled", title: "Protection", subtitle: "Malware and adware scan", tint: Theme.danger) { Navigator.shared.go(.protection) }
            }
        }
    }

    private var recentActivity: some View {
        Card("Recent activity", trailing: "\(Format.count(log.entries.count)) entries · \(Format.bytes(log.totalFreed)) freed") {
            VStack(alignment: .leading, spacing: 6) {
                if log.entries.isEmpty {
                    Text("No cleanups yet. Run Smart Scan to get started.").font(Type.text(12)).foregroundStyle(Theme.muted)
                } else {
                    ForEach(log.entries.prefix(5)) { entry in
                        MonitorActivityRow(entry: entry)
                    }
                }
                NavRow(icon: "clock.arrow.circlepath", title: "All activity", value: Format.count(log.entries.count), tint: Theme.muted, route: .monitor(.activityLog))
            }
        }
    }
}

struct MonitorActivityRow: View {
    let entry: ActivityEntry

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: entry.failures > 0 ? "exclamationmark.circle" : "checkmark.circle")
                .foregroundStyle(entry.failures > 0 ? Theme.warning : Theme.success)
            VStack(alignment: .leading, spacing: 1) {
                Text(entry.title).font(Type.text(12, weight: .medium)).foregroundStyle(Theme.ink).lineLimit(1)
                Text("\(entry.module) · \(Format.relative(entry.date))\(entry.detail.isEmpty ? "" : " · \(entry.detail)")")
                    .font(Type.text(10)).foregroundStyle(Theme.muted).lineLimit(1)
            }
            Spacer()
            Text("\(Format.count(entry.items)) items").font(Type.mono(10)).foregroundStyle(Theme.muted)
            if entry.failures > 0 {
                RiskBadge(text: "\(entry.failures) failed", tint: Theme.danger)
            }
            Text(Format.bytes(entry.bytes)).font(Type.mono(11, weight: .semibold)).foregroundStyle(Theme.ink).monospacedDigit()
        }
        .padding(.vertical, 3)
    }
}

/// Network and disk graphs of the dashboard.
private struct DashboardFlowCharts: View {
    var body: some View {
        LiveSurface {
            HStack(alignment: .top, spacing: 16) {
                Card("Network · live") {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "Down", color: { _ in Theme.success }, values: { $0.monitor.netRxHistory }),
                                .init(label: "Up", color: { _ in Theme.accent }, fill: false, values: { $0.monitor.netTxHistory }),
                            ],
                            format: { Format.rate($0) }
                        ),
                        height: 90
                    )
                }
                Card("Disk I/O · live") {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "Read", color: { _ in Theme.info }, values: { $0.monitor.diskReadHistory }),
                                .init(label: "Write", color: { _ in Theme.warning }, fill: false, values: { $0.monitor.diskWriteHistory }),
                            ],
                            format: { Format.rate($0) }
                        ),
                        height: 90
                    )
                }
            }
        }
    }
}

/// The "Monitor" drill-down rows of the dashboard.
private struct DashboardExplore: View {
    @ObservedObject private var shape = LiveShape.shared
    @State private var top = Top()
    @State private var onScreen = false

    /// The busiest processes, as the two rows that show them need them.
    struct Top: Equatable {
        var cpuName = "sampling…"
        var cpuValue: String?
        var memoryName = "sampling…"
        var memoryValue: String?

        init() {}

        init(_ list: [ProcessSample]) {
            if let top = list.max(by: { $0.cpu < $1.cpu }) {
                cpuName = "\(top.name) (pid \(top.pid))"
                cpuValue = MonitorFmt.psCPU(top.cpu)
            }
            if let top = list.max(by: { $0.memory < $1.memory }) {
                memoryName = "\(top.name) (pid \(top.pid))"
                memoryValue = Format.bytes(top.memory)
            }
        }
    }

    var body: some View {
        let facts = shape.facts
        VStack(alignment: .leading, spacing: 8) {
            SectionHeader(title: "Monitor", detail: "every metric, drill down")
            LiveSurface {
                TileGrid(minWidth: 260) {
                    NavRow(icon: "flame", title: "Top CPU", subtitle: top.cpuName, value: top.cpuValue, route: .monitor(.topCPU))
                    NavRow(icon: "memorychip", title: "Top Memory", subtitle: top.memoryName, value: top.memoryValue, tint: Theme.info, route: .monitor(.topMemory))
                    NavRow(icon: "square.grid.3x3", title: "CPU Cores", subtitle: "per-core live load", value: "\(facts.coreCount)", route: .monitor(.cores))
                    NavRow(icon: "chart.line.uptrend.xyaxis", title: "Load Average", subtitle: "1 / 5 / 15 minutes", liveValue: { MonitorFmt.load($0.s.loadAverage.first ?? 0) }, route: .monitor(.loadAverage))
                    NavRow(icon: "gauge.with.needle", title: "Memory Pressure", subtitle: "swap and compression", value: facts.pressureTitle, tint: Theme.info, route: .monitor(.memoryPressure))
                    NavRow(icon: "person.2", title: "Processes by User", subtitle: "grouped totals", route: .monitor(.processUsers))
                    NavRow(icon: "externaldrive", title: "Volumes", subtitle: "mounted disks", tint: Theme.warning, route: .monitor(.volumes))
                    NavRow(icon: "moon.zzz", title: "Sleep Blockers", subtitle: "power assertions", tint: Theme.muted, route: .monitor(.powerAssertions))
                    NavRow(icon: "desktopcomputer", title: "System Info", subtitle: "model, chip, macOS", tint: Theme.muted, route: .monitor(.systemInfo))
                    NavRow(icon: "slider.horizontal.3", title: "Sampling", subtitle: "interval, pause, peaks", value: "\(String(format: "%g", shape.intervalSeconds))s", tint: Theme.muted, route: .monitor(.samplingSettings))
                }
            }
        }
        // The process list is only fetched while something asks for it, and
        // each new list is asked for again only while these rows are in view.
        .onAppear {
            onScreen = true
            top = Top(SystemMonitor.shared.processSummary)
        }
        .onDisappear { onScreen = false }
        .onReceive(SystemMonitor.shared.processUpdates) { list in
            guard onScreen else { return }
            top = Top(list)
            _ = SystemMonitor.shared.processSummary
        }
    }
}
