import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Battery

struct MonitorBatteryScreen: View {
    @ObservedObject private var shape = LiveShape.shared

    @MainActor
    private static func temperature(_ source: LiveSource) -> String {
        source.s.battery?.temperatureC.map { String(format: "%.1f °C", $0) } ?? "—"
    }

    /// The larger of the design and full-charge capacities: what the bars are measured against.
    @MainActor
    private static func capacity(_ source: LiveSource) -> Double {
        Double(max(source.s.battery?.designCapacity ?? 0, source.s.battery?.maxCapacity ?? 0, 1))
    }

    var body: some View {
        let facts = shape.facts
        ScreenScaffold("Battery", subtitle: facts.hasBattery ? "Internal battery · IOKit power sources" : "No internal battery") {
            if facts.hasBattery {
                HStack(alignment: .center, spacing: 22) {
                    LiveRing(
                        caption: facts.charging ? "charging" : (facts.onAC ? "on AC" : "battery"), size: 140, lineWidth: 12,
                        spoken: "Battery charge", sample: "100%",
                        tint: { source in
                            let percent = source.s.battery?.percent ?? 100
                            return percent < 20 ? Theme.danger : (percent < 40 ? Theme.warning : Theme.success)
                        },
                        value: { Double($0.s.battery?.percent ?? 0) / 100 },
                        label: { "\($0.s.battery?.percent ?? 0)%" }
                    )
                    TileGrid {
                        LiveStatTile(label: "Charge", icon: "battery.75", tint: Theme.success, value: { "\($0.s.battery?.percent ?? 0)%" }, history: { $0.store.batteryHistory })
                        LiveStatTile(label: "Time remaining", value: { source in
                            guard let battery = source.s.battery else { return "—" }
                            return battery.minutesRemaining.map { Format.duration(Double($0) * 60) } ?? (battery.onAC ? "On AC" : "Calculating")
                        })
                        LiveStatTile(
                            label: "Cycle count",
                            value: { $0.s.battery?.cycleCount.map { Format.count($0) } ?? "—" },
                            detail: { _ in "rated ~1,000 on modern Macs" }
                        )
                        LiveStatTile(
                            label: "Health",
                            liveTint: { ($0.s.battery?.healthFraction ?? 1) < 0.8 ? Theme.warning : Theme.success },
                            value: { $0.s.battery?.healthFraction.map { Format.percent($0) } ?? "—" },
                            detail: { $0.s.battery?.condition ?? "max vs design capacity" }
                        )
                    }
                }
                Card("Charge · live", trailing: "updates every 10 samples") {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [.init(label: "Charge %", color: { _ in Theme.success }, values: { $0.store.batteryHistory })],
                            maxValue: 100, capacity: MonitorStore.historyLength, format: { String(format: "%.0f%%", $0) }
                        ),
                        height: 130
                    )
                }
                if facts.batteryHasTemperature {
                    Card("Temperature · live") {
                        VStack(alignment: .leading, spacing: 8) {
                            LiveChartView(
                                spec: LiveChartSpec(
                                    series: [.init(label: "°C", color: { _ in Theme.warning }, values: { $0.store.batteryTempHistory })],
                                    capacity: MonitorStore.historyLength, format: { String(format: "%.1f °C", $0) }
                                ),
                                height: 110
                            )
                            LiveStatsLine(values: { $0.store.batteryTempHistory }, format: { String(format: "%.1f °C", $0) })
                        }
                    }
                }
                Card("Capacity") {
                    VStack(alignment: .leading, spacing: 10) {
                        if facts.batteryHasCapacity {
                            LiveBarRow(
                                "Full charge capacity", tint: { _ in Theme.success },
                                valueText: { "\(Format.count($0.s.battery?.maxCapacity ?? 0)) mAh" },
                                fraction: { Double($0.s.battery?.maxCapacity ?? 0) / Self.capacity($0) }
                            )
                            LiveBarRow(
                                "Design capacity", tint: { _ in Theme.info },
                                valueText: { "\(Format.count($0.s.battery?.designCapacity ?? 0)) mAh" },
                                fraction: { Double($0.s.battery?.designCapacity ?? 0) / Self.capacity($0) }
                            )
                            LiveKeyValueRow(key: "Capacity lost") {
                                "\(Format.count(max(0, ($0.s.battery?.designCapacity ?? 0) - ($0.s.battery?.maxCapacity ?? 0)))) mAh"
                            }
                        } else {
                            Text("Capacity figures are not reported by this battery.").font(Type.text(12)).foregroundStyle(Theme.muted)
                        }
                        LiveKeyValueRow(key: "Temperature") { Self.temperature($0) }
                        LiveKeyValueRow(key: "Power source") { $0.s.battery?.onAC == true ? "AC adapter" : "Battery" }
                        LiveKeyValueRow(key: "Charging") { $0.s.battery?.isCharging == true ? "Yes" : "No" }
                        LiveKeyValueRow(key: "Condition") { $0.s.battery?.condition ?? "—" }
                    }
                }
                NavRow(icon: "moon.zzz", title: "What keeps the Mac awake?", subtitle: "Power assertions draining battery", tint: Theme.muted, route: .monitor(.powerAssertions))
                NavRow(icon: "flame", title: "Energy-hungry processes", subtitle: "Top CPU right now", route: .monitor(.topCPU))
            } else {
                EmptyPanel(icon: "powerplug", title: "No battery", message: "This Mac runs on AC power only — there is no internal battery to report.")
                TileGrid {
                    StatTile(label: "Power", value: "AC", icon: "powerplug")
                    LiveStatTile(label: "Uptime", value: { Format.duration($0.s.uptime) })
                    StatTile(label: "Thermal", value: facts.thermalTitle, tint: MonitorFmt.thermalTint(facts.thermal))
                }
                NavRow(icon: "moon.zzz", title: "Sleep blockers", subtitle: "Power assertions", tint: Theme.muted, route: .monitor(.powerAssertions))
            }
        }
    }
}

// MARK: - Thermal & uptime

struct MonitorThermalScreen: View {
    @ObservedObject private var shape = LiveShape.shared
    // For the pmset report, published when it has been read.
    @ObservedObject private var store = MonitorStore.shared
    /// When the Mac started, worked out once: it does not change while the screen is open.
    @State private var boot = Date().addingTimeInterval(-ProcessInfo.processInfo.systemUptime)

    var body: some View {
        let facts = shape.facts
        let booted = Format.date(boot)
        ScreenScaffold("Thermal & Uptime", subtitle: "Temperatures, fans and power") {
            TileGrid {
                LiveStatTile(
                    label: "Thermal state", icon: "thermometer.medium", tint: MonitorFmt.thermalTint(facts.thermal),
                    value: { $0.s.thermalTitle }, history: { $0.store.thermalHistory }
                )
                LiveStatTile(label: "Uptime", icon: "clock", value: { Format.duration($0.s.uptime) }, detail: { _ in "since \(booted)" })
                LiveStatTile(label: "Load 1m", value: { MonitorFmt.load($0.s.loadAverage.first ?? 0) }, history: { $0.monitor.loadHistory })
                LiveStatTile(label: "CPU", tint: Theme.accent, value: { MonitorFmt.cpu($0.s.cpu.total) }, history: { $0.monitor.cpuHistory })
                if facts.batteryHasTemperature {
                    LiveStatTile(
                        label: "Battery temp",
                        value: { String(format: "%.1f °C", $0.s.battery?.temperatureC ?? 0) }, history: { $0.store.batteryTempHistory }
                    )
                }
            }
            MonitorReadingsCards(store: store)
            Card("Thermal state history", trailing: "0 nominal · 1 fair · 2 serious · 3 critical") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "State", color: { MonitorFmt.thermalTint($0.s.thermalState) }, values: { $0.store.thermalHistory })],
                        maxValue: 3, capacity: MonitorStore.historyLength
                    ),
                    height: 110
                )
            }
            Card("CPU vs load · live") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [
                            .init(label: "CPU", color: { _ in Theme.accent }, values: { $0.monitor.cpuHistory }),
                            .init(label: "Load / core", color: { _ in Theme.info }, fill: false, values: { source in
                                let cores = Double(max(1, source.s.cpu.cores.count))
                                return source.monitor.loadHistory.map { $0 / cores }
                            }),
                        ],
                        maxValue: 1, format: { MonitorFmt.cpu($0) }
                    ),
                    height: 140
                )
            }
            Card("pmset -g therm") {
                VStack(alignment: .leading, spacing: 6) {
                    RefreshLine(state: store.thermalReportState) { Task { await store.loadThermalReport(force: true) } }
                    if let report = store.thermalReport {
                        Text(report.output.isEmpty ? "(no thermal warnings recorded)" : report.output)
                            .font(Type.mono(10)).foregroundStyle(Theme.ink).textSelection(.enabled)
                    }
                }
            }
            Card("Uptime") {
                VStack(spacing: 2) {
                    KeyValueRow(key: "Booted", value: booted)
                    LiveKeyValueRow(key: "Uptime") { Format.duration($0.s.uptime) }
                    LiveKeyValueRow(key: "Seconds") { CountFormat.string(Int($0.s.uptime)) }
                    LiveKeyValueRow(key: "Processes") { Format.count($0.s.processCount) }
                }
            }
            NavRow(icon: "flame", title: "What is heating the Mac?", subtitle: "Top CPU processes", route: .monitor(.topCPU))
        }
        .task {
            await store.loadThermalReport()
            await store.loadReadings()
        }
    }
}

/// Temperatures, power and every sensor, from the engine's `status`.
private struct MonitorReadingsCards: View {
    @ObservedObject var store: MonitorStore

    private static func celsius(_ value: Double) -> String {
        value > 0 ? String(format: "%.0f °C", value) : "not reported"
    }

    var body: some View {
        Card("Temperatures & power", trailing: "SMC and HID sensors") {
            VStack(alignment: .leading, spacing: 2) {
                RefreshLine(state: store.readingsState) { Task { await store.loadReadings(force: true) } }
                if let readings = store.readings {
                    let thermal = readings.thermal
                    KeyValueRow(key: "CPU", value: Self.celsius(thermal.cpuCelsius))
                    KeyValueRow(key: "GPU", value: Self.celsius(thermal.gpuCelsius))
                    KeyValueRow(key: "Battery", value: Self.celsius(thermal.batteryCelsius))
                    KeyValueRow(key: "Power draw", value: thermal.systemWatts > 0 ? String(format: "%.1f W", thermal.systemWatts) : "not reported")
                    if thermal.adapterWatts > 0 {
                        KeyValueRow(key: "Power adapter", value: String(format: "%.0f W", thermal.adapterWatts))
                    }
                    if thermal.batteryWatts > 0.5 {
                        KeyValueRow(key: "Battery giving", value: String(format: "%.1f W", thermal.batteryWatts))
                    }
                    KeyValueRow(
                        key: thermal.fanRpm.count == 1 ? "Fan" : "Fans",
                        value: thermal.fanRpm.isEmpty ? "none (fanless)" : thermal.fanRpm.map { String(format: "%.0f rpm", $0) }.joined(separator: " · ")
                    )
                }
            }
        }
        if let sensors = store.readings?.sensors, !sensors.isEmpty {
            Card("Sensors", trailing: "\(sensors.count) temperature sensors") {
                VStack(spacing: 2) {
                    ForEach(sensors, id: \.name) { sensor in
                        KeyValueRow(key: sensor.name, value: String(format: "%.1f °C", sensor.celsius), mono: true)
                    }
                }
            }
        }
    }
}

// MARK: - Sleep blockers

struct MonitorAssertionsScreen: View {
    @ObservedObject private var store = MonitorStore.shared
    @State private var showRaw = false

    var body: some View {
        let report = store.assertions
        let active = report.systemWide.filter { $0.value > 0 }
        ScreenScaffold("Sleep Blockers", subtitle: "What is keeping this Mac awake", actions: {
            RefreshLine(state: store.assertionsState) { Task { await store.loadAssertions(force: true) } }
        }) {
            TileGrid {
                StatTile(label: "Active types", value: "\(active.count)", detail: "of \(report.systemWide.count) assertion types", tint: active.isEmpty ? Theme.success : Theme.warning, icon: "moon.zzz")
                StatTile(label: "Owners", value: "\(report.owners.count)", detail: "\(Set(report.owners.map(\.pid)).count) processes")
                StatTile(label: "Blocks sleep", value: active.contains { $0.name.contains("SystemSleep") } ? "Yes" : "No", tint: active.contains { $0.name.contains("SystemSleep") } ? Theme.warning : Theme.success)
                StatTile(label: "Blocks display sleep", value: active.contains { $0.name.contains("DisplaySleep") } ? "Yes" : "No")
            }
            switch store.assertionsState {
            case .loading(let text) where report.raw.isEmpty:
                LoadingPanel(text: text)
            case .failed(let message):
                ErrorPanel(message: message) { Task { await store.loadAssertions(force: true) } }
            default:
                Card("System-wide") {
                    VStack(spacing: 2) {
                        ForEach(report.systemWide, id: \.name) { item in
                            KeyValueRow(key: item.name, value: item.value > 0 ? "active (\(item.value))" : "0", mono: true)
                        }
                    }
                }
                SectionHeader(title: "By process", detail: "tap to inspect or quit")
                if report.owners.isEmpty {
                    EmptyPanel(icon: "checkmark.circle", title: "Nothing is holding an assertion")
                } else {
                    VStack(spacing: 8) {
                        ForEach(report.owners) { owner in
                            NavRow(icon: owner.type.contains("Display") ? "display" : "moon.zzz", title: "\(owner.process) · \(owner.type)", subtitle: owner.name.isEmpty ? "pid \(owner.pid)" : "\(owner.name) · pid \(owner.pid)", value: owner.age, tint: Theme.warning, route: .monitor(.processDetail(Int(owner.pid))))
                        }
                    }
                }
                Toggle("Show raw pmset output", isOn: $showRaw).toggleStyle(EditorialToggleStyle())
                if showRaw {
                    Card {
                        Text(report.raw).font(Type.mono(10)).foregroundStyle(Theme.ink).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
        }
        .task { await store.loadAssertions() }
    }
}

// MARK: - System info

struct MonitorSystemInfoScreen: View {
    @ObservedObject private var store = MonitorStore.shared

    /// "10 cores · integrated": Apple silicon and Intel graphics are part of
    /// the chip, anything else is a separate card.
    static func gpuKind(_ gpu: HardwareReadings.GPU) -> String {
        let parts = [
            gpu.cores > 0 ? "\(gpu.cores) cores" : nil,
            gpu.integrated ? "integrated" : (gpu.memory == "dedicated" ? "dedicated" : nil),
        ].compactMap { $0 }
        return parts.isEmpty ? "—" : parts.joined(separator: " · ")
    }

    var body: some View {
        ScreenScaffold("System Info", subtitle: "Hardware and macOS details", actions: {
            RefreshLine(state: store.systemInfoState) {
                Task {
                    await store.loadSystemInfo(force: true)
                    await store.loadReadings(force: true)
                }
            }
        }) {
            if let info = store.systemInfo {
                TileGrid {
                    StatTile(label: "Model", value: info.marketingName ?? info.model, detail: info.model, icon: "desktopcomputer")
                    StatTile(label: "Chip", value: info.chip, detail: info.architecture, icon: "cpu")
                    StatTile(label: "Memory", value: Format.memory(info.memory), icon: "memorychip")
                    StatTile(label: "Cores", value: "\(info.physicalCores)", detail: "\(info.logicalCores) logical", icon: "square.grid.3x3")
                    StatTile(label: "macOS", value: info.osVersion, icon: "apple.logo")
                    LiveStatTile(
                        label: "Uptime", icon: "clock", value: { Format.duration($0.s.uptime) },
                        detail: info.bootTime.map { date -> LiveValue<String> in
                            let booted = "booted \(Format.date(date))"
                            return { _ in booted }
                        }
                    )
                }
                Card("Hardware") {
                    VStack(spacing: 2) {
                        KeyValueRow(key: "Model name", value: info.marketingName ?? "—")
                        KeyValueRow(key: "Model identifier", value: info.model, mono: true)
                        KeyValueRow(key: "Model number", value: info.modelNumber ?? "—", mono: true)
                        KeyValueRow(key: "Chip", value: info.chip)
                        KeyValueRow(key: "Architecture", value: info.architecture)
                        KeyValueRow(key: "Physical cores", value: "\(info.physicalCores)")
                        KeyValueRow(key: "Logical cores", value: "\(info.logicalCores)")
                        if let p = info.performanceCores { KeyValueRow(key: "Performance cores", value: "\(p)") }
                        if let e = info.efficiencyCores { KeyValueRow(key: "Efficiency cores", value: "\(e)") }
                        KeyValueRow(key: "Memory", value: "\(Format.memory(info.memory)) (\(CountFormat.string(info.memory)) B)")
                        KeyValueRow(key: "Page size", value: "\(Format.count(info.pageSize)) bytes")
                        KeyValueRow(key: "Firmware", value: info.firmware ?? "—", mono: true)
                    }
                }
                Card("Software") {
                    VStack(spacing: 2) {
                        KeyValueRow(key: "macOS", value: info.osVersion)
                        KeyValueRow(key: "Kernel", value: info.kernel ?? "—", mono: true)
                        KeyValueRow(key: "Hostname", value: info.hostname, mono: true)
                        KeyValueRow(key: "Booted", value: Format.date(info.bootTime))
                        KeyValueRow(key: "System Integrity Protection", value: info.sip ?? "—")
                        KeyValueRow(key: "Secure virtual memory", value: info.secureVM ?? "—")
                        KeyValueRow(key: "User", value: NSUserName())
                    }
                }
                if let readings = store.readings {
                    if !readings.gpus.isEmpty {
                        Card("Graphics") {
                            VStack(spacing: 2) {
                                ForEach(readings.gpus, id: \.name) { gpu in
                                    KeyValueRow(key: gpu.name, value: Self.gpuKind(gpu))
                                    switch gpu.memory {
                                    case "unified":
                                        KeyValueRow(key: "Memory", value: "Unified · \(Format.memory(gpu.memoryTotalBytes)), shared with the CPU")
                                    case "shared":
                                        KeyValueRow(key: "Memory", value: "Shared with the CPU · \(Format.memory(gpu.memoryTotalBytes)) RAM")
                                    case "dedicated" where gpu.memoryTotalBytes > 0:
                                        KeyValueRow(key: "Memory", value: "\(Format.memory(gpu.memoryTotalBytes)) VRAM")
                                    default:
                                        EmptyView()
                                    }
                                    KeyValueRow(key: "Utilization", value: "\(Int(gpu.usagePercent.rounded()))%")
                                    KeyValueRow(key: "Memory in use", value: gpu.memoryAllocatedBytes > 0
                                        ? "\(Format.memory(gpu.memoryUsedBytes)) · \(Format.memory(gpu.memoryAllocatedBytes)) set aside"
                                        : Format.memory(gpu.memoryUsedBytes))
                                }
                                if readings.thermal.gpuCelsius > 0 {
                                    KeyValueRow(key: "Temperature", value: String(format: "%.0f °C", readings.thermal.gpuCelsius))
                                }
                            }
                        }
                    }
                    Card("Bluetooth", trailing: readings.bluetooth.isEmpty ? nil : "\(readings.bluetooth.filter(\.connected).count) of \(readings.bluetooth.count) connected") {
                        VStack(spacing: 2) {
                            if readings.bluetooth.isEmpty {
                                Text("No paired devices.").font(Type.text(12)).foregroundStyle(Theme.muted)
                            }
                            ForEach(readings.bluetooth, id: \.name) { device in
                                KeyValueRow(
                                    key: device.kind.isEmpty ? device.name : "\(device.name) · \(device.kind)",
                                    value: device.connected ? (device.battery.isEmpty ? "connected" : "connected · \(device.battery)") : "not connected"
                                )
                            }
                        }
                    }
                    Card("Network proxy") {
                        KeyValueRow(key: "Proxy", value: readings.proxy.enabled ? "\(readings.proxy.kind) \(readings.proxy.host)" : "none")
                    }
                }
                HStack(spacing: 10) {
                    Button("Copy summary") {
                        let text = """
                        \(info.marketingName ?? info.model) (\(info.model))
                        \(info.chip) · \(info.physicalCores) cores · \(Format.memory(info.memory))
                        \(info.osVersion) · \(info.kernel ?? "")
                        """
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(text, forType: .string)
                        ToastCenter.shared.show("System summary copied")
                    }
                    .buttonStyle(EditorialButtonStyle(kind: .secondary))
                    Button("Open System Information") { EngineActions.open("/System/Applications/Utilities/System Information.app") }
                        .buttonStyle(EditorialButtonStyle(kind: .ghost))
                }
                VStack(spacing: 8) {
                    NavRow(icon: "square.grid.3x3", title: "CPU cores", value: "\(info.logicalCores)", route: .monitor(.cores))
                    NavRow(icon: "externaldrive", title: "Volumes", tint: Theme.warning, route: .monitor(.volumes))
                    NavRow(icon: "network", title: "Network interfaces", tint: Theme.success, route: .monitor(.networkOverview))
                    NavRow(icon: "battery.75", title: "Battery", tint: Theme.success, route: .monitor(.battery))
                }
            } else if case .failed(let message) = store.systemInfoState {
                ErrorPanel(message: message) { Task { await store.loadSystemInfo(force: true) } }
            } else {
                LoadingPanel(text: "Reading hardware and software profile…", detail: "Takes a few seconds")
            }
        }
        .task {
            await store.loadSystemInfo()
            await store.loadReadings()
        }
    }
}

// MARK: - Activity

struct MonitorActivityScreen: View {
    @ObservedObject private var log = ActivityLog.shared
    @State private var query = ""
    @State private var module = "All"

    var body: some View {
        let modules = ["All"] + Array(Set(log.entries.map(\.module))).sorted()
        let filtered = log.entries.filter {
            (module == "All" || $0.module == module)
                && (query.isEmpty || $0.title.localizedCaseInsensitiveContains(query) || $0.detail.localizedCaseInsensitiveContains(query))
        }
        let byModule = Dictionary(grouping: log.entries, by: \.module).mapValues { $0.reduce(Int64(0)) { $0 + $1.bytes } }.sorted { $0.value > $1.value }
        ScreenScaffold("Activity", subtitle: "Every cleanup and action MacLean performed") {
            TileGrid {
                StatTile(label: "Actions", value: Format.count(log.entries.count), icon: "clock.arrow.circlepath")
                StatTile(label: "Freed total", value: Format.bytes(log.totalFreed), tint: Theme.success)
                StatTile(label: "Items", value: Format.count(log.entries.reduce(0) { $0 + $1.items }))
                StatTile(label: "Failures", value: Format.count(log.entries.reduce(0) { $0 + $1.failures }), tint: Theme.danger)
                StatTile(label: "Last 7 days", value: Format.bytes(log.entries.filter { $0.date > Date().addingTimeInterval(-7 * 86_400) }.reduce(0) { $0 + $1.bytes }))
            }
            if !byModule.isEmpty {
                Card("Freed by module") {
                    VStack(spacing: 8) {
                        ForEach(byModule, id: \.key) { item in
                            BarRow(label: item.key, value: Double(item.value), total: Double(max(1, byModule.first?.value ?? 1)), valueText: Format.bytes(item.value), tint: Theme.success) {
                                module = item.key
                            }
                        }
                    }
                }
            }
            HStack(spacing: 12) {
                SearchField(text: $query, prompt: "Filter activity")
                EditorialPicker(label: "Module", selection: $module, options: modules, title: { $0 })
                Spacer()
                ConfirmButton(title: "Clear History", message: "Removes all \(log.entries.count) activity records. Files already removed are not affected.", kind: .destructive, disabled: log.entries.isEmpty) {
                    log.clear()
                }
            }
            if log.entries.isEmpty {
                EmptyPanel(icon: "clock", title: "No activity yet", message: "Cleanups, quits and ejects show up here.", actionTitle: "Run Smart Scan") { Navigator.shared.go(.cleanup) }
            } else if filtered.isEmpty {
                EmptyPanel(icon: "magnifyingglass", title: "No matching activity")
            } else {
                Card(trailing: "\(filtered.count) shown") {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        ForEach(filtered) { entry in
                            VStack(alignment: .leading, spacing: 1) {
                                MonitorActivityRow(entry: entry)
                                Text(Format.date(entry.date)).font(Type.mono(9)).foregroundStyle(Theme.faint)
                            }
                            Hairline()
                        }
                    }
                }
            }
        }
    }
}

// MARK: - Sampling

struct MonitorSamplingScreen: View {
    @ObservedObject private var shape = LiveShape.shared

    var body: some View {
        let interval = shape.intervalSeconds
        let paused = shape.paused
        let window = Double(SystemMonitor.historyLength) * interval
        ScreenScaffold("Sampling", subtitle: "How often live metrics are read") {
            TileGrid {
                StatTile(label: "Interval", value: String(format: "%g s", interval), icon: "timer")
                StatTile(label: "State", value: paused ? "Paused" : "Live", tint: paused ? Theme.warning : Theme.success)
                StatTile(label: "History window", value: Format.duration(window), detail: "\(SystemMonitor.historyLength) samples")
                LiveStatTile(
                    label: "Samples taken",
                    value: { Format.count($0.store.sampleCount) }, detail: { "since \(Format.date($0.store.startedAt))" }
                )
            }
            Card("Interval") {
                VStack(alignment: .leading, spacing: 12) {
                    HStack(spacing: 10) {
                        ForEach([0.5, 1.0, 2.0, 5.0], id: \.self) { value in
                            Button(String(format: "%g s", value)) { SettingsStore.shared.setInterval(value) }
                                .buttonStyle(EditorialButtonStyle(kind: interval == value ? .primary : .secondary))
                        }
                    }
                    Text("Faster sampling costs more CPU.")
                        .font(Type.text(11)).foregroundStyle(Theme.muted)
                }
            }
            Card("Live sampling") {
                HStack(spacing: 12) {
                    Button(paused ? "Resume Sampling" : "Pause Sampling") { MonitorStore.shared.setPaused(!paused) }
                        .buttonStyle(EditorialButtonStyle(kind: paused ? .primary : .secondary))
                    Button("Reset Session Peaks") { MonitorStore.shared.resetPeaks() }
                        .buttonStyle(EditorialButtonStyle(kind: .ghost))
                    Spacer()
                    Text(paused ? "Graphs are frozen" : "Updating").font(Type.text(11)).foregroundStyle(Theme.muted)
                }
            }
            Card("Session peaks") {
                VStack(spacing: 2) {
                    LiveKeyValueRow(key: "CPU") { MonitorFmt.cpu1($0.store.peakCPU) }
                    LiveKeyValueRow(key: "Memory used") { Format.memory($0.store.peakMemory) }
                    LiveKeyValueRow(key: "Download") { Format.rate($0.store.peakRx) }
                    LiveKeyValueRow(key: "Upload") { Format.rate($0.store.peakTx) }
                }
            }
            Card("Sampler cost") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "System CPU", color: { _ in Theme.accent }, values: { $0.monitor.cpuHistory })],
                        maxValue: 1, format: { MonitorFmt.cpu($0) }
                    ),
                    height: 90
                )
            }
        }
    }
}
