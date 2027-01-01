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
            "Monitor",
            subtitle: shape.paused ? "Live sampling paused" : "Live system health · sampling every \(String(format: "%g", shape.intervalSeconds))s",
            actions: { MonitorPauseButton() }
        ) {
            healthCard
            tiles
            Card("CPU & memory · live") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [
                            .init(label: "CPU", color: { _ in Theme.accent }, values: { $0.monitor.cpuHistory }),
                            .init(label: "Memory", color: { _ in Theme.second }, fill: false, values: { $0.monitor.memoryHistory }),
                        ],
                        maxValue: 1,
                        format: { MonitorFmt.cpu($0) }
                    ),
                    height: 150
                )
            }
            // What follows is usually scrolled out of view. A lazy stack builds
            // a section only once it is scrolled to, and a live slot is read
            // only while it is near the part of the screen in sight.
            LazyVStack(alignment: .leading, spacing: compact ? 14 : 20) {
                DashboardFlowCharts()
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
                            LiveKeyValueRow(key: "Load") { MonitorFmt.load($0.s.loadAverage.first ?? 0) }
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
                    label: "CPU", icon: "cpu",
                    liveTint: Levels.cpu, value: { MonitorFmt.cpu($0.s.cpu.total) },
                    detail: { "user \(MonitorFmt.cpu($0.s.cpu.user)) · sys \(MonitorFmt.cpu($0.s.cpu.system))" },
                    history: { $0.monitor.cpuHistory }
                )
            }
            MonitorLink(route: .memoryOverview) {
                LiveStatTile(
                    label: "Memory", icon: "memorychip",
                    liveTint: Levels.memory, value: { Format.memory($0.s.memory.used) },
                    detail: { "of \(Format.memory($0.s.memory.total)) · \(MonitorFmt.cpu($0.s.memory.usedFraction))" },
                    history: { $0.monitor.memoryHistory }
                )
            }
            MonitorLink(route: .diskOverview) {
                LiveStatTile(
                    label: "Disk free", icon: "internaldrive",
                    liveTint: Levels.disk, value: { Format.bytes($0.s.disk.available) },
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
                    label: "Disk I/O", icon: "arrow.left.arrow.right", tint: Theme.look,
                    value: { Format.rate($0.s.disk.readPerSec + $0.s.disk.writePerSec) },
                    detail: { "R \(Format.rate($0.s.disk.readPerSec)) · W \(Format.rate($0.s.disk.writePerSec))" },
                    history: { zip($0.monitor.diskReadHistory, $0.monitor.diskWriteHistory).map { $0 + $1 } }
                )
            }
            MonitorLink(route: .battery) {
                if facts.hasBattery {
                    LiveStatTile(
                        label: "Battery", icon: facts.charging ? "battery.100.bolt" : "battery.75",
                        tint: facts.batteryLow && !facts.onAC ? Theme.danger : Theme.success,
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
                    label: "Uptime", icon: "clock",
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
                    value: { Format.memory($0.s.memory.swapUsed) },
                    detail: { "of \(Format.memory($0.s.memory.swapTotal)) · \($0.s.memory.pressureTitle.lowercased())" },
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
                NavRow(icon: "clock.arrow.circlepath", title: "All activity", value: Format.count(log.entries.count), tint: Theme.muted, route: .settings(.history))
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
            Text("\(Format.count(entry.items)) items").font(Type.number(10)).foregroundStyle(Theme.muted)
            if entry.failures > 0 {
                RiskBadge(text: "\(entry.failures) failed", tint: Theme.danger)
            }
            Text(Format.bytes(entry.bytes)).font(Type.number(11, weight: .semibold)).foregroundStyle(Theme.ink).monospacedDigit()
        }
        .padding(.vertical, 3)
    }
}

/// Network and disk graphs of the dashboard.
private struct DashboardFlowCharts: View {
    var body: some View {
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
                            .init(label: "Write", color: { _ in Theme.second }, fill: false, values: { $0.monitor.diskWriteHistory }),
                        ],
                        format: { Format.rate($0) }
                    ),
                    height: 90
                )
            }
        }
    }
}
