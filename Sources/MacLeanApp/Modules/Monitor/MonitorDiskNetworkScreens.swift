import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Disk overview

struct MonitorDiskScreen: View {
    @ObservedObject private var shape = LiveShape.shared
    // For the Trash, snapshots and volumes, published when they have been read.
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let facts = shape.facts
        ScreenScaffold("Disk", subtitle: "Startup volume · \(Format.bytes(facts.diskTotal)) capacity", actions: { MonitorPauseButton() }) {
            HStack(alignment: .center, spacing: 22) {
                LiveRing(
                    caption: "used", size: 140, lineWidth: 12, spoken: "Disk used", sample: "100%",
                    tint: { MonitorFmt.tint(forFraction: $0.s.disk.usedFraction) },
                    value: { $0.s.disk.usedFraction },
                    label: { MonitorFmt.cpu($0.s.disk.usedFraction) }
                )
                TileGrid {
                    LiveStatTile(label: "Used", icon: "internaldrive", tint: facts.diskTint, value: { Format.bytes($0.s.disk.used) })
                    LiveStatTile(label: "Free", tint: Theme.success, value: { Format.bytes($0.s.disk.available) }, detail: { _ in "incl. purgeable space" })
                    LiveStatTile(label: "Important avail.", value: { Format.bytes($0.s.disk.availableImportant) }, detail: { _ in "what macOS can free for you" })
                    LiveStatTile(label: "Capacity", value: { Format.bytes($0.s.disk.total) })
                }
            }
            Card("Space") {
                LiveStackedBar(segments: [
                    .init("Used", color: { MonitorFmt.tint(forFraction: $0.s.disk.usedFraction) }, value: { Double($0.s.disk.used) }, text: { Format.bytes($0.s.disk.used) }),
                    .init("Free", color: Theme.line, value: { Double($0.s.disk.available) }, text: { Format.bytes($0.s.disk.available) }),
                ], total: { Double($0.s.disk.total) })
            }
            TileGrid {
                LiveStatTile(label: "Read", icon: "arrow.down.doc", tint: Theme.info, value: { Format.rate($0.s.disk.readPerSec) }, history: { $0.monitor.diskReadHistory })
                LiveStatTile(label: "Write", icon: "arrow.up.doc", tint: Theme.warning, value: { Format.rate($0.s.disk.writePerSec) }, history: { $0.monitor.diskWriteHistory })
                LiveStatTile(label: "Read since boot", value: { Format.bytes($0.s.disk.totalRead) })
                LiveStatTile(label: "Written since boot", value: { Format.bytes($0.s.disk.totalWritten) })
            }
            Card("Read / write · live") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [
                            .init(label: "Read", color: { _ in Theme.info }, values: { $0.monitor.diskReadHistory }),
                            .init(label: "Write", color: { _ in Theme.warning }, values: { $0.monitor.diskWriteHistory }),
                        ],
                        format: { Format.rate($0) }
                    ),
                    height: 160
                )
            }
            Card("Trash", trailing: store.trash.map { "\(Format.count($0.files)) files" }) {
                VStack(alignment: .leading, spacing: 10) {
                    RefreshLine(state: store.trashState) { Task { await store.loadTrash(force: true) } }
                    HStack(alignment: .firstTextBaseline) {
                        Text(store.trash.map { Format.bytes($0.bytes) } ?? "—")
                            .font(.system(size: 26, weight: .semibold, design: .rounded)).monospacedDigit()
                        Text("in ~/.Trash").font(Type.text(11)).foregroundStyle(Theme.muted)
                        Spacer()
                        ConfirmButton(
                            title: "Empty Trash",
                            message: "Permanently deletes \(store.trash.map { "\(Format.count($0.files)) files (\(Format.bytes($0.bytes)))" } ?? "everything") in your Trash. This cannot be undone.",
                            kind: .destructive,
                            disabled: store.actionBusy || (store.trash?.bytes ?? 0) == 0
                        ) { Task { await store.emptyTrash() } }
                    }
                    if !store.lastFailures.isEmpty { FailureList(failures: store.lastFailures) }
                }
            }
            Card("Local Time Machine snapshots", trailing: "\(store.snapshots.count)") {
                VStack(alignment: .leading, spacing: 6) {
                    RefreshLine(state: store.snapshotsState) { Task { await store.loadSnapshots(force: true) } }
                    if store.snapshotsState.loadedAt != nil && store.snapshots.isEmpty {
                        Text("No local snapshots on the startup disk.").font(Type.text(12)).foregroundStyle(Theme.muted)
                    }
                    ForEach(store.snapshots.prefix(8), id: \.self) { name in
                        Text(name).font(Type.mono(10)).foregroundStyle(Theme.ink).textSelection(.enabled)
                    }
                    if !store.snapshots.isEmpty {
                        NavRow(icon: "clock.arrow.circlepath", title: "Thin snapshots in Performance", subtitle: "snapshots hold purgeable space", tint: Theme.success) { Navigator.shared.go(.performance) }
                    }
                }
            }
            VStack(spacing: 8) {
                NavRow(icon: "externaldrive", title: "All volumes", subtitle: "internal, external and network disks", value: store.volumesState.loadedAt == nil ? nil : "\(store.volumes.count)", tint: Theme.warning, route: .monitor(.volumes))
                NavRow(
                    icon: "arrow.left.arrow.right", title: "Disk activity", subtitle: "throughput history",
                    liveValue: { Format.rate($0.s.disk.readPerSec + $0.s.disk.writePerSec) }, liveSample: "000.0 MB/s",
                    tint: Theme.info, route: .monitor(.diskIO)
                )
                NavRow(icon: "internaldrive", title: "Free up space", subtitle: "Space & Files: large files, duplicates", tint: Theme.accent) { Navigator.shared.go(.space) }
                NavRow(icon: "archivebox", title: "Clean junk", subtitle: "Smart Scan caches and logs", tint: Theme.accent) { Navigator.shared.go(.cleanup) }
            }
        }
        .task {
            await store.loadTrash()
            await store.loadSnapshots()
            await store.loadVolumes()
        }
    }
}

struct MonitorDiskIOScreen: View {
    /// What was moved over the samples on show.
    @MainActor
    private static func moved(_ history: [Double], _ source: LiveSource) -> String {
        MonitorFmt.bytes(history.reduce(0, +) * source.monitor.intervalSeconds)
    }

    var body: some View {
        ScreenScaffold("Disk Activity", subtitle: "Block storage throughput from IOKit") {
            TileGrid {
                LiveStatTile(label: "Read now", tint: Theme.info, value: { Format.rate($0.s.disk.readPerSec) }, history: { $0.monitor.diskReadHistory })
                LiveStatTile(label: "Write now", tint: Theme.warning, value: { Format.rate($0.s.disk.writePerSec) }, history: { $0.monitor.diskWriteHistory })
                LiveStatTile(label: "Peak read", value: { Format.rate($0.monitor.diskReadHistory.max() ?? 0) })
                LiveStatTile(label: "Peak write", value: { Format.rate($0.monitor.diskWriteHistory.max() ?? 0) })
                LiveStatTile(
                    label: "Window read",
                    value: { Self.moved($0.monitor.diskReadHistory, $0) },
                    detail: { "last \($0.monitor.diskReadHistory.count) samples" }
                )
                LiveStatTile(label: "Window written", value: { Self.moved($0.monitor.diskWriteHistory, $0) })
            }
            Card("Read") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(series: [.init(label: "Read", color: { _ in Theme.info }, values: { $0.monitor.diskReadHistory })], format: { Format.rate($0) }),
                        height: 130
                    )
                    LiveStatsLine(values: { $0.monitor.diskReadHistory }, format: { Format.rate($0) })
                }
            }
            Card("Write") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(series: [.init(label: "Write", color: { _ in Theme.warning }, values: { $0.monitor.diskWriteHistory })], format: { Format.rate($0) }),
                        height: 130
                    )
                    LiveStatsLine(values: { $0.monitor.diskWriteHistory }, format: { Format.rate($0) })
                }
            }
            Card("Combined") {
                LiveStatsLine(values: { zip($0.monitor.diskReadHistory, $0.monitor.diskWriteHistory).map { $0 + $1 } }, format: { Format.rate($0) })
            }
            Card("Since boot") {
                VStack(spacing: 2) {
                    LiveKeyValueRow(key: "Bytes read") { "\(Format.bytes($0.s.disk.totalRead)) (\(CountFormat.string($0.s.disk.totalRead)) B)" }
                    LiveKeyValueRow(key: "Bytes written") { "\(Format.bytes($0.s.disk.totalWritten)) (\(CountFormat.string($0.s.disk.totalWritten)) B)" }
                    LiveKeyValueRow(key: "Write / read ratio") { source in
                        let disk = source.s.disk
                        return disk.totalRead > 0 ? String(format: "%.2f", Double(disk.totalWritten) / Double(disk.totalRead)) : "—"
                    }
                    LiveKeyValueRow(key: "Uptime") { Format.duration($0.s.uptime) }
                }
            }
        }
    }
}

// MARK: - Volumes

struct MonitorVolumesScreen: View {
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let total = store.volumes.reduce(0) { $0 + $1.total }
        let free = store.volumes.reduce(0) { $0 + $1.available }
        ScreenScaffold("Volumes", subtitle: "Mounted, visible volumes", actions: {
            RefreshLine(state: store.volumesState) { Task { await store.loadVolumes(force: true) } }
        }) {
            TileGrid {
                StatTile(label: "Volumes", value: "\(store.volumes.count)", icon: "externaldrive")
                StatTile(label: "Total capacity", value: Format.bytes(total))
                StatTile(label: "Total free", value: Format.bytes(free), tint: Theme.success)
                StatTile(label: "Ejectable", value: "\(store.volumes.filter { $0.isEjectable || $0.isRemovable }.count)", tint: Theme.warning)
            }
            switch store.volumesState {
            case .loading(let text) where store.volumes.isEmpty:
                LoadingPanel(text: text)
            case .failed(let message):
                ErrorPanel(message: message) { Task { await store.loadVolumes(force: true) } }
            default:
                if store.volumes.isEmpty {
                    EmptyPanel(icon: "externaldrive", title: "No volumes reported")
                } else {
                    VStack(spacing: 10) {
                        ForEach(store.volumes) { volume in
                            MonitorLink(route: .volumeDetail(volume.path)) {
                                Card {
                                    VStack(alignment: .leading, spacing: 6) {
                                        HStack {
                                            Image(systemName: volume.isRoot ? "internaldrive.fill" : (volume.isRemovable ? "externaldrive" : (volume.isLocal ? "internaldrive" : "network")))
                                                .foregroundStyle(Theme.accent)
                                            Text(volume.name).font(Type.text(13, weight: .semibold))
                                            Text(volume.format).font(Type.text(11)).foregroundStyle(Theme.muted)
                                            if volume.isRoot { RiskBadge(text: "startup", tint: Theme.info) }
                                            if volume.isReadOnly { RiskBadge(text: "read-only", tint: Theme.muted) }
                                            if volume.isEjectable || volume.isRemovable { RiskBadge(text: "ejectable", tint: Theme.warning) }
                                            Spacer()
                                        }
                                        BarRow(label: volume.path, value: Double(volume.used), total: Double(max(1, volume.total)),
                                               valueText: "\(Format.bytes(volume.used)) used · \(Format.bytes(volume.available)) free · \(MonitorFmt.cpu(volume.usedFraction))",
                                               tint: MonitorFmt.tint(forFraction: volume.usedFraction))
                                    }
                                    .padding(.trailing, 20)
                                }
                            }
                        }
                    }
                }
            }
        }
        .task { await store.loadVolumes() }
    }
}

struct MonitorVolumeDetailScreen: View {
    let path: String
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let volume = store.volumes.first { $0.path == path }
        ScreenScaffold(volume?.name ?? (path as NSString).lastPathComponent, subtitle: path) {
            if let volume {
                HStack(alignment: .center, spacing: 22) {
                    RingGauge(value: volume.usedFraction, label: MonitorFmt.cpu(volume.usedFraction), caption: "used", tint: MonitorFmt.tint(forFraction: volume.usedFraction), size: 130)
                    TileGrid {
                        StatTile(label: "Capacity", value: Format.bytes(volume.total), icon: "externaldrive")
                        StatTile(label: "Used", value: Format.bytes(volume.used), tint: MonitorFmt.tint(forFraction: volume.usedFraction))
                        StatTile(label: "Free", value: Format.bytes(volume.available), tint: Theme.success)
                        StatTile(label: "Important avail.", value: Format.bytes(volume.availableImportant))
                    }
                }
                Card("Capacity") {
                    StackedBar(segments: [
                        .init(label: "Used", value: Double(volume.used), color: MonitorFmt.tint(forFraction: volume.usedFraction), text: Format.bytes(volume.used)),
                        .init(label: "Free", value: Double(volume.available), color: Theme.line, text: Format.bytes(volume.available)),
                    ], total: Double(max(1, volume.total)))
                }
                Card("Properties") {
                    VStack(spacing: 2) {
                        KeyValueRow(key: "Mount point", value: volume.path, mono: true)
                        KeyValueRow(key: "Format", value: volume.format)
                        KeyValueRow(key: "UUID", value: volume.uuid ?? "—", mono: true)
                        KeyValueRow(key: "Startup volume", value: volume.isRoot ? "Yes" : "No")
                        KeyValueRow(key: "Internal", value: volume.isInternal ? "Yes" : "No")
                        KeyValueRow(key: "Local", value: volume.isLocal ? "Yes" : "Network")
                        KeyValueRow(key: "Removable", value: volume.isRemovable ? "Yes" : "No")
                        KeyValueRow(key: "Ejectable", value: volume.isEjectable ? "Yes" : "No")
                        KeyValueRow(key: "Read-only", value: volume.isReadOnly ? "Yes" : "No")
                        KeyValueRow(key: "Bytes free", value: CountFormat.string(volume.available), mono: true)
                    }
                }
                Card("Actions") {
                    HStack(spacing: 12) {
                        Button("Open in Finder") { EngineActions.open(volume.path) }
                            .buttonStyle(EditorialButtonStyle(kind: .secondary))
                        if (volume.isEjectable || volume.isRemovable) && !volume.isRoot {
                            ConfirmButton(title: "Eject", message: "Unmount and eject \(volume.name). Close any files open on it first.", kind: .destructive, disabled: store.actionBusy) {
                                Task { await store.eject(volume) }
                            }
                        } else {
                            Text(volume.isRoot ? "The startup disk cannot be ejected." : "This volume is not ejectable.")
                                .font(Type.text(11)).foregroundStyle(Theme.muted)
                        }
                        if store.actionBusy { ProgressView().controlSize(.small) }
                    }
                }
                if !store.lastFailures.isEmpty { FailureList(failures: store.lastFailures) }
                if volume.isRoot {
                    NavRow(icon: "internaldrive", title: "Free up space on this disk", subtitle: "Space & Files", tint: Theme.accent) { Navigator.shared.go(.space) }
                }
            } else if store.volumesState.isLoading {
                LoadingPanel(text: "Reading volume…")
            } else {
                EmptyPanel(icon: "eject", title: "Volume is no longer mounted", message: path, actionTitle: "Rescan volumes") {
                    Task { await store.loadVolumes(force: true) }
                }
            }
        }
        .task { await store.loadVolumes() }
    }
}

// MARK: - Network

struct MonitorNetworkScreen: View {
    @ObservedObject private var shape = LiveShape.shared
    // For the interfaces' addresses, published when they have been read.
    @ObservedObject private var store = MonitorStore.shared

    @MainActor
    private static func counters(_ name: String, _ source: LiveSource) -> NetworkInterfaceSample? {
        source.s.network.interfaces.first { $0.name == name }
    }

    /// The interface's share of the busiest interface's traffic.
    @MainActor
    private static func share(_ name: String, _ source: LiveSource) -> Double {
        let peak = Double(source.s.network.interfaces.map { $0.rxBytes + $0.txBytes }.max() ?? 1)
        guard let own = counters(name, source), peak > 0 else { return 0 }
        return Double(own.rxBytes + own.txBytes) / peak
    }

    @MainActor
    private static func moved(_ history: [Double], _ source: LiveSource) -> String {
        MonitorFmt.bytes(history.reduce(0, +) * source.monitor.intervalSeconds)
    }

    var body: some View {
        let names = shape.facts.interfaces
        ScreenScaffold("Network", subtitle: "All non-loopback interfaces · live", actions: { MonitorPauseButton() }) {
            TileGrid {
                LiveStatTile(label: "Download", icon: "arrow.down.circle", tint: Theme.success, value: { Format.rate($0.s.network.rxPerSec) }, history: { $0.monitor.netRxHistory })
                LiveStatTile(label: "Upload", icon: "arrow.up.circle", tint: Theme.accent, value: { Format.rate($0.s.network.txPerSec) }, history: { $0.monitor.netTxHistory })
                LiveStatTile(label: "Received", value: { Format.bytes($0.s.network.rxTotal) }, detail: { _ in "since boot (all interfaces)" })
                LiveStatTile(label: "Sent", value: { Format.bytes($0.s.network.txTotal) }, detail: { _ in "since boot (all interfaces)" })
                LiveStatTile(label: "Peak down", tint: Theme.success, value: { Format.rate($0.store.peakRx) }, detail: { _ in "this session" })
                LiveStatTile(label: "Peak up", tint: Theme.accent, value: { Format.rate($0.store.peakTx) }, detail: { _ in "this session" })
            }
            Card("Throughput · live") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "Down", color: { _ in Theme.success }, values: { $0.monitor.netRxHistory }),
                                .init(label: "Up", color: { _ in Theme.accent }, values: { $0.monitor.netTxHistory }),
                            ],
                            format: { Format.rate($0) }
                        ),
                        height: 180
                    )
                    HStack(spacing: 18) {
                        LiveKeyValueRow(key: "Window down") { Self.moved($0.monitor.netRxHistory, $0) }
                        LiveKeyValueRow(key: "Window up") { Self.moved($0.monitor.netTxHistory, $0) }
                        LiveKeyValueRow(key: "Avg down") { Format.rate(MonitorFmt.average($0.monitor.netRxHistory)) }
                    }
                }
            }
            SectionHeader(title: "Interfaces", detail: "\(names.count) with traffic")
            if names.isEmpty {
                LoadingPanel(text: "Waiting for interface counters…")
            } else {
                VStack(spacing: 8) {
                    ForEach(names, id: \.self) { name in
                        let address = store.interfaces[name]?.ipv4.first
                        MonitorLink(route: .interfaceDetail(name)) {
                            HStack(spacing: 12) {
                                LiveBarRow(
                                    "\(name)\(address.map { "  ·  \($0)" } ?? "")",
                                    tint: { _ in Theme.success },
                                    valueText: { source in
                                        let own = Self.counters(name, source)
                                        return "↓ \(Format.bytes(own?.rxBytes ?? 0))  ↑ \(Format.bytes(own?.txBytes ?? 0))"
                                    },
                                    fraction: { Self.share(name, $0) }
                                )
                                LiveSlot(content: .spark(tint: { _ in Theme.success }, values: { $0.store.interfaceRx[name] ?? [] }))
                                    .frame(width: 90, height: 24)
                                LiveText(.mono(10), color: { _ in Theme.muted }, width: .fixed(80), align: .trailing) {
                                    Format.rate($0.store.interfaceRx[name]?.last ?? 0)
                                }
                            }
                            .padding(10)
                            .padding(.trailing, 16)
                            .background(RoundedRectangle(cornerRadius: 8).fill(Theme.canvas))
                            .overlay(RoundedRectangle(cornerRadius: 8).stroke(Theme.line))
                        }
                    }
                }
            }
            NavRow(icon: "hand.raised", title: "Network privacy", subtitle: "Clear browser data and Wi-Fi history in Privacy", tint: Theme.warning) { Navigator.shared.go(.privacy) }
        }
        .task { await store.loadInterfaces() }
    }
}

struct MonitorInterfaceScreen: View {
    let name: String
    // For the interface's addresses and counters, published when they have been read.
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let name = name
        let info = store.interfaces[name]
        ScreenScaffold(name, subtitle: info.map { $0.isUp ? ($0.isRunning ? "up · running" : "up") : "down" } ?? "network interface", actions: {
            RefreshLine(state: store.interfacesState) { Task { await store.loadInterfaces(force: true) } }
        }) {
            TileGrid {
                LiveStatTile(
                    label: "Download", icon: "arrow.down.circle", tint: Theme.success,
                    value: { Format.rate($0.store.interfaceRx[name]?.last ?? 0) }, history: { $0.store.interfaceRx[name] ?? [] }
                )
                LiveStatTile(
                    label: "Upload", icon: "arrow.up.circle", tint: Theme.accent,
                    value: { Format.rate($0.store.interfaceTx[name]?.last ?? 0) }, history: { $0.store.interfaceTx[name] ?? [] }
                )
                LiveStatTile(label: "Received", value: { source in Format.bytes(source.s.network.interfaces.first { $0.name == name }?.rxBytes ?? 0) })
                LiveStatTile(label: "Sent", value: { source in Format.bytes(source.s.network.interfaces.first { $0.name == name }?.txBytes ?? 0) })
                StatTile(label: "Packets in", value: Format.count(Int(info?.packetsIn ?? 0)), detail: "\(info?.errorsIn ?? 0) errors")
                StatTile(label: "Packets out", value: Format.count(Int(info?.packetsOut ?? 0)), detail: "\(info?.errorsOut ?? 0) errors")
            }
            Card("\(name) · live") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "Down", color: { _ in Theme.success }, values: { $0.store.interfaceRx[name] ?? [] }),
                                .init(label: "Up", color: { _ in Theme.accent }, values: { $0.store.interfaceTx[name] ?? [] }),
                            ],
                            capacity: MonitorStore.historyLength, format: { Format.rate($0) }
                        ),
                        height: 170
                    )
                    LiveStatsLine(values: { $0.store.interfaceRx[name] ?? [] }, format: { Format.rate($0) })
                }
            }
            Card("Addresses & link") {
                VStack(spacing: 2) {
                    if let info {
                        ForEach(info.ipv4, id: \.self) { KeyValueRow(key: "IPv4", value: $0, mono: true) }
                        ForEach(info.ipv6, id: \.self) { KeyValueRow(key: "IPv6", value: $0, mono: true) }
                        KeyValueRow(key: "Hardware address", value: info.mac ?? "—", mono: true)
                        KeyValueRow(key: "MTU", value: info.mtu.map { "\($0)" } ?? "—")
                        KeyValueRow(key: "Link speed", value: info.baudrate.flatMap { $0 > 0 ? "\(Format.count(Int($0 / 1_000_000))) Mbit/s" : nil } ?? "—")
                        KeyValueRow(key: "State", value: "\(info.isUp ? "Up" : "Down")\(info.isRunning ? ", running" : "")")
                    } else if store.interfacesState.isLoading {
                        LoadingPanel(text: "Reading interface…")
                    } else {
                        Text("Interface \(name) is not currently present.").font(Type.text(12)).foregroundStyle(Theme.muted)
                    }
                }
            }
        }
        .task { await store.loadInterfaces() }
    }
}
