import MacLeanCore
import SwiftUI

struct MonitorMemoryScreen: View {
    @ObservedObject private var shape = LiveShape.shared
    // For the engine's reading, published when it has been read.
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let facts = shape.facts
        ScreenScaffold("Memory", subtitle: "\(Format.memory(facts.memoryTotal)) installed · \(facts.pressureTitle.lowercased()) pressure", actions: { MonitorPauseButton() }) {
            TileGrid {
                LiveStatTile(
                    label: "Used", icon: "memorychip", tint: Theme.info,
                    value: { Format.memory($0.s.memory.used) }, detail: { MonitorFmt.cpu1($0.s.memory.usedFraction) },
                    history: { $0.monitor.memoryHistory }
                )
                LiveStatTile(label: "App memory", tint: Theme.accent, value: { Format.memory($0.s.memory.appMemory) })
                LiveStatTile(label: "Wired", tint: Theme.warning, value: { Format.memory($0.s.memory.wired) })
                LiveStatTile(label: "Compressed", tint: Theme.danger, value: { Format.memory($0.s.memory.compressed) }, history: { $0.monitor.compressedHistory })
                LiveStatTile(label: "Cached files", tint: Theme.success, value: { Format.memory($0.s.memory.cached) })
                LiveStatTile(label: "Free", value: { Format.memory($0.s.memory.free) })
                LiveStatTile(
                    label: "Swap used",
                    value: { Format.memory($0.s.memory.swapUsed) }, detail: { "of \(Format.memory($0.s.memory.swapTotal))" },
                    history: { $0.monitor.swapHistory }
                )
                LiveStatTile(label: "Session peak", tint: Theme.danger, value: { Format.memory($0.store.peakMemory) })
            }
            Card("Composition") {
                LiveStackedBar(segments: [
                    .init("App", color: Theme.accent, value: { Double($0.s.memory.appMemory) }, text: { Format.memory($0.s.memory.appMemory) }),
                    .init("Wired", color: Theme.warning, value: { Double($0.s.memory.wired) }, text: { Format.memory($0.s.memory.wired) }),
                    .init("Compressed", color: Theme.danger, value: { Double($0.s.memory.compressed) }, text: { Format.memory($0.s.memory.compressed) }),
                    .init("Cached", color: Theme.success, value: { Double($0.s.memory.cached) }, text: { Format.memory($0.s.memory.cached) }),
                    .init("Free", color: Theme.line, value: { Double($0.s.memory.free) }, text: { Format.memory($0.s.memory.free) }),
                ], total: { Double($0.s.memory.total) })
            }
            Card("Used memory · live") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "Used", color: { _ in Theme.info }, values: { $0.monitor.memoryBytesHistory }),
                                .init(label: "Compressed", color: { _ in Theme.danger }, fill: false, values: { $0.monitor.compressedHistory }),
                            ],
                            liveMax: { Double($0.s.memory.total) }, format: { MonitorFmt.memory($0) }
                        ),
                        height: 180
                    )
                    LiveStatsLine(values: { $0.monitor.memoryBytesHistory }, format: { MonitorFmt.memory($0) })
                }
            }
            Card("Engine reading (vm_stat)", trailing: store.vmStatsState.loadedAt.map { "read \(Format.relative($0))" }) {
                VStack(alignment: .leading, spacing: 4) {
                    RefreshLine(state: store.vmStatsState) { Task { await store.loadVMStats(force: true) } }
                    if let stats = store.vmStats {
                        KeyValueRow(key: "Total", value: Format.memory(stats.totalBytes))
                        KeyValueRow(key: "Free + inactive + speculative", value: Format.memory(stats.freeBytes))
                        KeyValueRow(key: "Wired", value: Format.memory(stats.wiredBytes))
                        KeyValueRow(key: "Compressor", value: Format.memory(stats.compressedBytes))
                        KeyValueRow(key: "Page size", value: Format.count(Int(stats.pageSize)) + " bytes")
                    }
                }
            }
            VStack(spacing: 8) {
                NavRow(icon: "gauge.with.needle", title: "Memory pressure & swap", subtitle: "pressure level, swap and compression history, purge", value: facts.pressureTitle, tint: Theme.info, route: .monitor(.memoryPressure))
                NavRow(
                    icon: "list.number", title: "Top memory processes", subtitle: "by resident size",
                    liveValue: { _ in LiveProcesses.shared.byMemory.first.map { Format.memory($0.memory) } ?? "" }, liveSample: "000.0 GB",
                    tint: Theme.info, route: .monitor(.topMemory)
                )
                NavRow(icon: "person.2", title: "Memory by user", route: .monitor(.processUsers))
            }
        }
        .task { await store.loadVMStats() }
    }
}

struct MonitorPressureScreen: View {
    @ObservedObject private var shape = LiveShape.shared
    // For the purge button and what it printed.
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let tint = shape.facts.pressureTint
        ScreenScaffold("Memory Pressure", subtitle: "Kernel pressure level, swap and compressor activity") {
            HStack(alignment: .center, spacing: 22) {
                LiveRing(
                    caption: "pressure", size: 130, spoken: "Memory pressure", sample: "Warning",
                    tint: { _ in tint },
                    value: { $0.s.memory.pressureLevel >= 4 ? 1 : ($0.s.memory.pressureLevel >= 2 ? 0.66 : 0.33) },
                    label: { $0.s.memory.pressureTitle }
                )
                TileGrid {
                    LiveStatTile(
                        label: "Swap used",
                        liveTint: { $0.s.memory.swapUsed > 0 ? Theme.warning : Theme.success },
                        value: { Format.memory($0.s.memory.swapUsed) }, detail: { "of \(Format.memory($0.s.memory.swapTotal)) allocated" },
                        history: { $0.monitor.swapHistory }
                    )
                    LiveStatTile(
                        label: "Compressed", tint: Theme.danger,
                        value: { Format.memory($0.s.memory.compressed) },
                        detail: { source in
                            let memory = source.s.memory
                            return MonitorFmt.cpu1(memory.total > 0 ? Double(memory.compressed) / Double(memory.total) : 0) + " of RAM"
                        },
                        history: { $0.monitor.compressedHistory }
                    )
                    LiveStatTile(label: "Free", value: { Format.memory($0.s.memory.free) }, detail: { "+ \(Format.memory($0.s.memory.cached)) reclaimable cache" })
                    LiveStatTile(label: "Level", tint: tint, value: { "\($0.s.memory.pressureLevel)" }, detail: { _ in "1 normal · 2 warn · 4 critical" })
                }
            }
            Card("Swap · live") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [.init(label: "Swap used", color: { _ in Theme.warning }, values: { $0.monitor.swapHistory })],
                            liveMax: { max(Double($0.s.memory.swapTotal), ($0.monitor.swapHistory.max() ?? 0) * 1.1, 1) },
                            format: { MonitorFmt.memory($0) }
                        ),
                        height: 140
                    )
                    LiveStatsLine(values: { $0.monitor.swapHistory }, format: { MonitorFmt.memory($0) })
                }
            }
            NavRow(icon: "arrow.left.arrow.right", title: "Free Up Swap", subtitle: "Quit the apps holding memory out of RAM",
                   liveValue: { Format.memory($0.s.memory.swapUsed) }, liveSample: "000.00 GB", route: .performance(.freeSwap))
            Card("Compressor · live") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [.init(label: "Compressed", color: { _ in Theme.danger }, values: { $0.monitor.compressedHistory })],
                            format: { MonitorFmt.memory($0) }
                        ),
                        height: 140
                    )
                    LiveStatsLine(values: { $0.monitor.compressedHistory }, format: { MonitorFmt.memory($0) })
                }
            }
            Card("Free up inactive memory") {
                VStack(alignment: .leading, spacing: 10) {
                    Text("Flushes the file cache. No app is closed, and the cache refills as you work.")
                        .font(Type.text(12)).foregroundStyle(Theme.muted)
                    HStack {
                        ConfirmButton(title: "Purge Memory", message: "Needs your administrator password.", disabled: store.actionBusy) {
                            Task { await store.purgeMemory() }
                        }
                        if store.actionBusy { ProgressView().controlSize(.small) }
                    }
                    MonitorCopyCommand(command: "sudo /usr/sbin/purge")
                }
            }
            if let output = store.lastCommand {
                MonitorCommandCard(output: output)
            }
            NavRow(icon: "list.number", title: "Who is using memory?", subtitle: "Quit heavy processes", tint: Theme.info, route: .monitor(.topMemory))
        }
    }
}
