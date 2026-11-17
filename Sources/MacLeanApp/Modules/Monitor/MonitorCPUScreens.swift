import MacLeanCore
import SwiftUI

// None of these screens observes the monitor. Every figure that changes with
// a sample is a live slot, drawn by the screen's Metal layer straight from the
// monitor (see `LiveSurface`); `LiveShape` carries the few facts SwiftUI's own
// part depends on (how many cores there are, a colour, a title).

// MARK: - Health

struct MonitorHealthScreen: View {
    @ObservedObject private var shape = LiveShape.shared

    /// One thing the score is marked down for.
    private struct Factor {
        let title: String
        let route: MonitorRoute
        let penalty: @MainActor (MetricsSnapshot) -> Double
        let detail: @MainActor (MetricsSnapshot) -> String
    }

    private var factors: [Factor] {
        [
            Factor(title: "CPU load", route: .cpuOverview,
                   penalty: { max(0, $0.cpu.total - 0.5) * 40 },
                   detail: { "\(MonitorFmt.cpu($0.cpu.total)) busy (penalty above 50%)" }),
            Factor(title: "Memory use", route: .memoryOverview,
                   penalty: { max(0, $0.memory.usedFraction - 0.7) * 60 },
                   detail: { "\(MonitorFmt.cpu($0.memory.usedFraction)) used (penalty above 70%)" }),
            Factor(title: "Disk use", route: .diskOverview,
                   penalty: { max(0, $0.disk.usedFraction - 0.8) * 120 },
                   detail: { "\(MonitorFmt.cpu($0.disk.usedFraction)) full (penalty above 80%)" }),
            Factor(title: "Memory pressure", route: .memoryPressure,
                   penalty: { ($0.memory.pressureLevel >= 2 ? 10 : 0) + ($0.memory.pressureLevel >= 4 ? 15 : 0) },
                   detail: { $0.memory.pressureTitle }),
            Factor(title: "Thermal state", route: .thermal,
                   penalty: { $0.thermalState == .serious ? 10 : ($0.thermalState == .critical ? 20 : 0) },
                   detail: { $0.thermalTitle }),
        ]
    }

    var body: some View {
        let list = factors
        ScreenScaffold("Health Score", subtitle: "How the 0–100 score is computed from live readings") {
            TileGrid {
                LiveStatTile(
                    label: "Score", icon: "heart.text.square", tint: shape.facts.healthTint, unit: "/ 100",
                    value: { "\($0.s.healthScore)" }, history: { $0.monitor.healthHistory }
                )
                LiveStatTile(
                    label: "Average",
                    value: { String(format: "%.0f", MonitorFmt.average($0.monitor.healthHistory)) },
                    detail: { "over \($0.monitor.healthHistory.count) samples" }
                )
                LiveStatTile(label: "Lowest", tint: Theme.warning, value: { String(format: "%.0f", $0.monitor.healthHistory.min() ?? 0) })
                LiveStatTile(label: "Total penalty", tint: Theme.danger, value: { source in
                    String(format: "%.1f", list.reduce(0) { $0 + $1.penalty(source.s) })
                })
            }
            Card("Score history") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "Health", color: { MonitorFmt.healthTint($0.s.healthScore) }, values: { $0.monitor.healthHistory })],
                        maxValue: 100
                    ),
                    height: 160
                )
            }
            Card("Factors") {
                VStack(spacing: 10) {
                    ForEach(Array(list.enumerated()), id: \.offset) { item in
                        let factor = item.element
                        MonitorLink(route: factor.route) {
                            VStack(alignment: .leading, spacing: 4) {
                                LiveBarRow(
                                    factor.title,
                                    tint: { factor.penalty($0.s) > 0 ? Theme.danger : Theme.success },
                                    valueText: { String(format: "−%.1f", factor.penalty($0.s)) },
                                    fraction: { factor.penalty($0.s) / 30 }
                                )
                                LiveText(.text(11), color: { _ in Theme.muted }) { factor.detail($0.s) }
                            }
                            .padding(.trailing, 24)
                        }
                    }
                }
            }
        }
    }
}

// MARK: - CPU overview

struct MonitorCPUScreen: View {
    @ObservedObject private var shape = LiveShape.shared

    var body: some View {
        let facts = shape.facts
        ScreenScaffold("CPU", subtitle: "\(facts.coreCount) logical cores · live", actions: { MonitorPauseButton() }) {
            TileGrid {
                LiveStatTile(label: "Total", icon: "cpu", tint: Theme.accent, value: { MonitorFmt.cpu1($0.s.cpu.total) }, history: { $0.monitor.cpuHistory })
                LiveStatTile(label: "User", tint: Theme.info, value: { MonitorFmt.cpu1($0.s.cpu.user) }, history: { $0.monitor.cpuUserHistory })
                LiveStatTile(label: "System", tint: Theme.warning, value: { MonitorFmt.cpu1($0.s.cpu.system) }, history: { $0.monitor.cpuSystemHistory })
                LiveStatTile(label: "Idle", tint: Theme.success, value: { MonitorFmt.cpu1($0.s.cpu.idle) })
                LiveStatTile(
                    label: "Load 1m",
                    value: { MonitorFmt.load($0.s.loadAverage.first ?? 0) },
                    detail: { "per core \(MonitorFmt.load(($0.s.loadAverage.first ?? 0) / Double(max(1, $0.s.cpu.cores.count))))" },
                    history: { $0.monitor.loadHistory }
                )
                LiveStatTile(label: "Session peak", tint: Theme.danger, value: { MonitorFmt.cpu($0.store.peakCPU) })
            }
            Card("User vs system · live") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "User", color: { _ in Theme.info }, values: { $0.monitor.cpuUserHistory }),
                                .init(label: "System", color: { _ in Theme.warning }, values: { $0.monitor.cpuSystemHistory }),
                                .init(label: "Total", color: { _ in Theme.accent }, fill: false, values: { $0.monitor.cpuHistory }),
                            ],
                            maxValue: 1, format: { MonitorFmt.cpu($0) }
                        ),
                        height: 180
                    )
                    LiveStatsLine(values: { $0.monitor.cpuHistory }, format: { MonitorFmt.cpu1($0) })
                }
            }
            Card("Breakdown") {
                LiveStackedBar(segments: [
                    .init("User", color: Theme.info, value: { $0.s.cpu.user }, text: { MonitorFmt.cpu1($0.s.cpu.user) }),
                    .init("System", color: Theme.warning, value: { $0.s.cpu.system }, text: { MonitorFmt.cpu1($0.s.cpu.system) }),
                    .init("Idle", color: Theme.line, value: { $0.s.cpu.idle }, text: { MonitorFmt.cpu1($0.s.cpu.idle) }),
                ], total: { _ in 1 })
            }
            Card("Top consumers", trailing: "from ps, every 3 samples") {
                VStack(spacing: 8) {
                    ForEach(0..<5, id: \.self) { rank in
                        MonitorRankedProcessBar(rank: rank, order: .cpu)
                    }
                }
            }
            VStack(spacing: 8) {
                NavRow(
                    icon: "square.grid.3x3", title: "Per-core load", subtitle: "\(facts.coreCount) cores",
                    liveValue: { MonitorFmt.cpu(MonitorFmt.average($0.s.cpu.cores)) }, liveSample: "100%", route: .monitor(.cores)
                )
                NavRow(
                    icon: "chart.line.uptrend.xyaxis", title: "Load average", subtitle: "1 / 5 / 15 minute run queue",
                    liveValue: { $0.s.loadAverage.map { MonitorFmt.load($0) }.joined(separator: " ") }, liveSample: "00.00 00.00 00.00",
                    route: .monitor(.loadAverage)
                )
                NavRow(
                    icon: "flame", title: "Top CPU processes", subtitle: "quit or inspect",
                    liveValue: { _ in Format.count(LiveProcesses.shared.all.count) }, liveSample: "0,000", route: .monitor(.topCPU)
                )
                NavRow(icon: "thermometer.medium", title: "Thermal state", value: facts.thermalTitle, tint: MonitorFmt.thermalTint(facts.thermal), route: .monitor(.thermal))
            }
        }
    }
}

// MARK: - Cores

struct MonitorCoresScreen: View {
    @ObservedObject private var shape = LiveShape.shared
    // For the hardware profile, which is published when it has been read.
    @ObservedObject private var store = MonitorStore.shared

    @MainActor
    static func load(_ index: Int, _ source: LiveSource) -> Double {
        let cores = source.s.cpu.cores
        return index < cores.count ? cores[index] : 0
    }

    @MainActor
    static func history(_ index: Int, _ source: LiveSource) -> [Double] {
        index < source.monitor.coreHistory.count ? source.monitor.coreHistory[index] : []
    }

    var body: some View {
        let count = shape.facts.coreCount
        let info = store.systemInfo
        ScreenScaffold("CPU Cores", subtitle: "\(count) logical cores · tap a core for its history") {
            TileGrid {
                StatTile(label: "Cores", value: "\(count)", detail: info.map { "\($0.physicalCores) physical" } ?? nil, icon: "square.grid.3x3")
                LiveStatTile(label: "Average", tint: Theme.accent, value: { MonitorFmt.cpu(MonitorFmt.average($0.s.cpu.cores)) })
                LiveStatTile(
                    label: "Busiest", tint: Theme.danger,
                    value: { MonitorFmt.cpu($0.s.cpu.cores.max() ?? 0) },
                    detail: { source in
                        let cores = source.s.cpu.cores
                        return cores.firstIndex(of: cores.max() ?? 0).map { "core \($0)" } ?? ""
                    }
                )
                LiveStatTile(label: "Above 50%", tint: Theme.warning, value: { source in "\(source.s.cpu.cores.filter { $0 > 0.5 }.count)" })
                if let p = info?.performanceCores, let e = info?.efficiencyCores {
                    StatTile(label: "P / E cores", value: "\(p) / \(e)", detail: "performance / efficiency")
                }
            }
            if count == 0 {
                LoadingPanel(text: "Waiting for the first per-core sample…")
            } else {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 12)], spacing: 12) {
                    ForEach(0..<count, id: \.self) { index in
                        MonitorLink(route: .coreDetail(index)) {
                            LiveStatTile(
                                label: "Core \(index)",
                                liveTint: { MonitorFmt.tint(forFraction: Self.load(index, $0)) },
                                value: { MonitorFmt.cpu(Self.load(index, $0)) },
                                history: { Self.history(index, $0) }
                            )
                        }
                    }
                }
            }
        }
        .task { await store.loadSystemInfo() }
    }
}

struct MonitorCoreDetailScreen: View {
    let index: Int
    @ObservedObject private var shape = LiveShape.shared

    var body: some View {
        let count = shape.facts.coreCount
        let index = index
        ScreenScaffold("Core \(index)", subtitle: "Live utilisation of logical core \(index)") {
            if index >= count {
                EmptyPanel(icon: "cpu", title: "Core \(index) is not reported", message: "This Mac reports \(count) logical cores.")
            } else {
                TileGrid {
                    LiveStatTile(
                        label: "Now", icon: "cpu",
                        liveTint: { MonitorFmt.tint(forFraction: MonitorCoresScreen.load(index, $0)) },
                        value: { MonitorFmt.cpu1(MonitorCoresScreen.load(index, $0)) }
                    )
                    LiveStatTile(label: "Average", value: { MonitorFmt.cpu1(MonitorFmt.average(MonitorCoresScreen.history(index, $0))) })
                    LiveStatTile(label: "Peak", tint: Theme.danger, value: { MonitorFmt.cpu1(MonitorCoresScreen.history(index, $0).max() ?? 0) })
                    LiveStatTile(
                        label: "vs all cores",
                        value: { String(format: "%+.0f pts", (MonitorCoresScreen.load(index, $0) - MonitorFmt.average($0.s.cpu.cores)) * 100) },
                        detail: { "against \(MonitorFmt.cpu(MonitorFmt.average($0.s.cpu.cores))) mean" }
                    )
                }
                Card("Core \(index) · live") {
                    VStack(alignment: .leading, spacing: 8) {
                        LiveChartView(
                            spec: LiveChartSpec(
                                series: [
                                    .init(label: "Core \(index)", color: { _ in Theme.accent }, values: { MonitorCoresScreen.history(index, $0) }),
                                    .init(label: "All cores", color: { _ in Theme.info }, fill: false, values: { $0.monitor.cpuHistory }),
                                ],
                                maxValue: 1, format: { MonitorFmt.cpu($0) }
                            ),
                            height: 200
                        )
                        LiveStatsLine(values: { MonitorCoresScreen.history(index, $0) }, format: { MonitorFmt.cpu1($0) })
                    }
                }
                HStack(spacing: 10) {
                    if index > 0 {
                        NavRow(
                            icon: "chevron.left", title: "Core \(index - 1)",
                            liveValue: { MonitorFmt.cpu(MonitorCoresScreen.load(index - 1, $0)) }, liveSample: "100%",
                            route: .monitor(.coreDetail(index - 1))
                        )
                    }
                    if index + 1 < count {
                        NavRow(
                            icon: "chevron.right", title: "Core \(index + 1)",
                            liveValue: { MonitorFmt.cpu(MonitorCoresScreen.load(index + 1, $0)) }, liveSample: "100%",
                            route: .monitor(.coreDetail(index + 1))
                        )
                    }
                }
            }
        }
    }
}

// MARK: - Load average

struct MonitorLoadScreen: View {
    /// The 1, 5 or 15 minute figure.
    @MainActor
    private static func load(_ index: Int, _ source: LiveSource) -> Double {
        let load = source.s.loadAverage
        return index < load.count ? load[index] : 0
    }

    @MainActor
    private static func cores(_ source: LiveSource) -> Double {
        Double(max(1, source.s.cpu.cores.count))
    }

    var body: some View {
        ScreenScaffold("Load Average", subtitle: "Average runnable threads over 1, 5 and 15 minutes") {
            TileGrid {
                LiveStatTile(
                    label: "1 minute",
                    liveTint: { Self.load(0, $0) > Self.cores($0) ? Theme.danger : Theme.accent },
                    value: { MonitorFmt.load(Self.load(0, $0)) }, history: { $0.monitor.loadHistory }
                )
                LiveStatTile(label: "5 minutes", value: { MonitorFmt.load(Self.load(1, $0)) }, history: { $0.store.load5History })
                LiveStatTile(label: "15 minutes", value: { MonitorFmt.load(Self.load(2, $0)) }, history: { $0.store.load15History })
                LiveStatTile(
                    label: "Per core",
                    liveTint: { Self.load(0, $0) / Self.cores($0) > 1 ? Theme.danger : Theme.success },
                    value: { MonitorFmt.load(Self.load(0, $0) / Self.cores($0)) },
                    detail: { "\(Int(Self.cores($0))) cores · >1.0 means queueing" }
                )
            }
            Card("Load · live") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "1m", color: { _ in Theme.accent }, values: { $0.monitor.loadHistory }),
                                .init(label: "5m", color: { _ in Theme.info }, fill: false, values: { $0.store.load5History }),
                                .init(label: "15m", color: { _ in Theme.warning }, fill: false, values: { $0.store.load15History }),
                            ],
                            format: { MonitorFmt.load($0) }
                        ),
                        height: 180
                    )
                    LiveStatsLine(values: { $0.monitor.loadHistory }, format: { MonitorFmt.load($0) })
                }
            }
            Card("Saturation") {
                VStack(spacing: 10) {
                    LiveBarRow(
                        "1 minute vs capacity",
                        tint: { MonitorFmt.tint(forFraction: Self.load(0, $0) / Self.cores($0)) },
                        valueText: { "\(MonitorFmt.load(Self.load(0, $0))) / \(Int(Self.cores($0)))" },
                        fraction: { Self.load(0, $0) / Self.cores($0) }
                    )
                    LiveBarRow("5 minutes vs capacity", valueText: { MonitorFmt.load(Self.load(1, $0)) }, fraction: { Self.load(1, $0) / Self.cores($0) })
                    LiveBarRow("15 minutes vs capacity", valueText: { MonitorFmt.load(Self.load(2, $0)) }, fraction: { Self.load(2, $0) / Self.cores($0) })
                }
            }
            NavRow(icon: "flame", title: "What is using the CPU?", subtitle: "Top processes by CPU", route: .monitor(.topCPU))
        }
    }
}
