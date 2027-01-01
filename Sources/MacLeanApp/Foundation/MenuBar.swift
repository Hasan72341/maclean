import AppKit
import Combine
import MacLeanCore
import ServiceManagement
import SwiftUI

/// Preferences for the menu bar extra.
@MainActor
final class MenuBarSettings: ObservableObject {
    static let shared = MenuBarSettings()

    @Published var showInMenuBar: Bool {
        didSet {
            UserDefaults.standard.set(showInMenuBar, forKey: "menubar.show")
            // Never leave the app with neither a Dock icon nor a menu bar item.
            if !showInMenuBar && !showInDock { showInDock = true }
        }
    }
    /// Keep running (menu bar, live numbers, junk scans) after the last window closes.
    @Published var runInBackground: Bool {
        didSet { UserDefaults.standard.set(runInBackground, forKey: "app.runInBackground") }
    }
    /// Show the Dock icon; off makes MacLean a menu-bar-only app.
    @Published var showInDock: Bool {
        didSet {
            UserDefaults.standard.set(showInDock, forKey: "app.showInDock")
            if !showInDock && !showInMenuBar { showInMenuBar = true }
            applyActivationPolicy()
        }
    }
    /// Open the main window when MacLean starts (off: start quietly in the menu bar).
    @Published var openWindowAtLaunch: Bool {
        didSet { UserDefaults.standard.set(openWindowAtLaunch, forKey: "app.openWindowAtLaunch") }
    }
    /// Sections of the menu bar panel.
    @Published var panelSections: Set<PanelSection> {
        didSet { UserDefaults.standard.set(panelSections.map(\.rawValue), forKey: "menubar.sections") }
    }
    /// Show a notification when the realtime agent reports a new threat.
    @Published var notifyThreats: Bool {
        didSet { UserDefaults.standard.set(notifyThreats, forKey: "menubar.notifyThreats") }
    }

    /// Opt-in: watch the Trash and offer (or automatically run) leftover
    /// cleanup when an app is moved there. It is independent of malware
    /// monitoring, so it works with realtime protection stopped.
    @Published var sentinelEnabled: Bool {
        didSet {
            UserDefaults.standard.set(sentinelEnabled, forKey: "sentinel.enabled")
            ProtectionStore.shared.monitor.setSentinel(sentinelEnabled)
        }
    }
    /// Off: a notification asks first. On: safe, auto-selected leftovers are
    /// cleaned without a prompt.
    @Published var sentinelAutoClean: Bool {
        didSet { UserDefaults.standard.set(sentinelAutoClean, forKey: "sentinel.autoClean") }
    }

    enum PanelSection: String, CaseIterable, Identifiable {
        case protection = "Protection"
        case metrics = "Live metrics"
        case battery = "Battery"
        case actions = "Quick actions"
        case apps = "Busiest apps"
        var id: String { rawValue }
        var icon: String {
            switch self {
            case .protection: return "shield"
            case .metrics: return "waveform.path.ecg"
            case .battery: return "battery.75"
            case .actions: return "bolt"
            case .apps: return "square.grid.2x2"
            }
        }
    }

    func applyActivationPolicy() {
        guard NSApp != nil, SmokeTest.directory == nil else { return }
        let wanted: NSApplication.ActivationPolicy = showInDock ? .regular : .accessory
        guard NSApp.activationPolicy() != wanted else { return }
        NSApp.setActivationPolicy(wanted)
        // Switching to .regular needs a re-activation to bring the Dock icon and menus back.
        if wanted == .regular { NSApp.activate(ignoringOtherApps: true) }
    }
    @Published var labelStyle: LabelStyle {
        didSet { UserDefaults.standard.set(labelStyle.rawValue, forKey: "menubar.label") }
    }
    @Published private(set) var launchAtLogin = SMAppService.mainApp.status == .enabled
    @Published var loginError: String?

    enum LabelStyle: String, CaseIterable, Identifiable {
        case icon = "Icon"
        case cpu = "CPU %"
        case memory = "Memory %"
        case free = "Free space"
        var id: String { rawValue }
    }

    init() {
        let defaults = UserDefaults.standard
        showInMenuBar = defaults.object(forKey: "menubar.show") as? Bool ?? true
        runInBackground = defaults.object(forKey: "app.runInBackground") as? Bool ?? true
        showInDock = defaults.object(forKey: "app.showInDock") as? Bool ?? true
        openWindowAtLaunch = defaults.object(forKey: "app.openWindowAtLaunch") as? Bool ?? true
        notifyThreats = defaults.object(forKey: "menubar.notifyThreats") as? Bool ?? true
        sentinelEnabled = defaults.object(forKey: "sentinel.enabled") as? Bool ?? false
        sentinelAutoClean = defaults.object(forKey: "sentinel.autoClean") as? Bool ?? false
        panelSections = Set((defaults.stringArray(forKey: "menubar.sections") ?? PanelSection.allCases.map(\.rawValue)).compactMap(PanelSection.init(rawValue:)))
        labelStyle = LabelStyle(rawValue: UserDefaults.standard.string(forKey: "menubar.label") ?? "") ?? .cpu
    }

    func setLaunchAtLogin(_ on: Bool) {
        do {
            if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
            loginError = nil
        } catch {
            loginError = error.localizedDescription
        }
        launchAtLogin = SMAppService.mainApp.status == .enabled
        if SMAppService.mainApp.status == .requiresApproval {
            loginError = "Approve MacLean in System Settings › General › Login Items."
        }
    }
}

/// MacLean's menu bar mark: the wordmark's "m.", drawn as a
/// template image so macOS tints it for light, dark and highlighted bars.
enum MenuBarIcon {
    static let image: NSImage = {
        let size = NSSize(width: 17, height: 16)
        let image = NSImage(size: size, flipped: false) { _ in
            let font = Typeface.nsFont(16, .heavy)
            let m = NSAttributedString(string: "m", attributes: [.font: font, .foregroundColor: NSColor.black])
            let bounds = m.size()
            m.draw(at: NSPoint(x: 0, y: (size.height - bounds.height) / 2 + 0.5))
            NSColor.black.setFill()
            NSBezierPath(rect: NSRect(x: bounds.width + 0.4, y: 3.5, width: 3, height: 3)).fill()
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = "MacLean"
        return image
    }()
}

/// Keeps SwiftUI's openWindow action reachable from AppKit callbacks
/// (notification clicks) when no window exists.
@MainActor enum WindowOpener {
    static var action: OpenWindowAction?
}

/// Owns the menu bar item and the panel's popover. The panel lives in the
/// app's own `NSPopover`, so macOS's `MenuBarAgent` only draws the small status
/// button instead of compositing the whole live panel.
@MainActor
final class MenuBarController: NSObject, NSPopoverDelegate {
    static let shared = MenuBarController()
    private var statusItem: NSStatusItem?
    private var popover: NSPopover?
    private var panel: NSHostingController<MenuBarPanel>?
    private var watches: Set<AnyCancellable> = []

    func start() {
        guard statusItem == nil else { return }
        let readout = MenuBarReadout.shared.attached()
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.target = self
        item.button?.action = #selector(togglePanel)
        item.button?.sendAction(on: [.leftMouseUp])
        item.button?.toolTip = "MacLean"
        item.isVisible = MenuBarSettings.shared.showInMenuBar
        statusItem = item

        let popover = NSPopover()
        popover.behavior = .transient
        popover.animates = false
        popover.delegate = self
        self.popover = popover

        readout.$shown
            .sink { [weak self] shown in MainActor.assumeIsolated { self?.apply(shown) } }
            .store(in: &watches)
        MenuBarSettings.shared.$showInMenuBar
            .sink { [weak self] show in MainActor.assumeIsolated { self?.statusItem?.isVisible = show } }
            .store(in: &watches)
        apply(readout.shown)
    }

    func closePanel() {
        popover?.performClose(nil)
    }

    @objc private func togglePanel() {
        guard let button = statusItem?.button, let popover else { return }
        if popover.isShown {
            popover.performClose(nil)
            return
        }
        let controller = NSHostingController(rootView: MenuBarPanel())
        controller.view.layoutSubtreeIfNeeded()
        let fitting = controller.view.fittingSize
        let height = fitting.height > 1 ? fitting.height : 520
        popover.contentViewController = controller
        popover.contentSize = NSSize(width: 360, height: max(280, min(height, 760)))
        panel = controller
        NSApp.activate(ignoringOtherApps: true)
        popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
    }

    func popoverDidClose(_ notification: Notification) {
        popover?.contentViewController = nil
        panel = nil
    }

    private func apply(_ shown: MenuBarReadout.Shown) {
        guard let button = statusItem?.button else { return }
        if shown.alerts > 0 {
            let image = NSImage(
                systemSymbolName: "exclamationmark.shield.fill",
                accessibilityDescription: "MacLean alert"
            )
            image?.isTemplate = true
            button.image = image
        } else {
            button.image = MenuBarIcon.image
        }
        var parts: [String] = []
        if shown.alerts > 0 { parts.append("\(shown.alerts)") }
        if !shown.text.isEmpty { parts.append(shown.text) }
        if shown.updateAvailable { parts.append("↓") }
        button.title = parts.joined(separator: " ")
        button.imagePosition = .imageLeading
        button.font = NSFont.monospacedDigitSystemFont(ofSize: 11, weight: .regular)
        button.setAccessibilityLabel("MacLean")
    }
}

/// The status item's look, used by the Settings preview. The live item itself
/// is an AppKit button drawn by `MenuBarController`.
struct MenuBarLabel: View {
    @ObservedObject var readout = MenuBarReadout.shared.attached()

    var body: some View {
        let shown = readout.shown
        HStack(spacing: 3) {
            if shown.alerts > 0 {
                Image(systemName: "exclamationmark.shield.fill")
                Text("\(shown.alerts)").monospacedDigit()
            } else {
                Image(nsImage: MenuBarIcon.image)
            }
            switch shown.style {
            case .icon: EmptyView()
            case .cpu, .memory: Text(shown.text).monospacedDigit()
            case .free: Text(shown.text)
            }
            if shown.updateAvailable { Image(systemName: "arrow.down.circle.fill") }
        }
    }
}

/// The popover shown from the menu bar.
struct MenuBarPanel: View {
    @ObservedObject private var updater = Updater.shared
    @ObservedObject private var cleanup = CleanupStore.shared
    @ObservedObject private var store = MonitorStore.shared
    @ObservedObject private var protection = ProtectionStore.shared.monitor
    @ObservedObject private var settings = MenuBarSettings.shared
    @State private var snapshot = SystemMonitor.shared.latest
    @State private var busy: String?
    @State private var note: String?
    /// The row whose delete button was pressed once and waits for the second press.
    @State private var asked: (row: String, at: Date)?

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            if updater.updateAvailable || updater.phase.busy { updateRow }
            if settings.panelSections.contains(.protection) { protectionCard }
            if settings.panelSections.contains(.metrics) { metrics }
            if settings.panelSections.contains(.battery), snapshot.battery != nil { batteryRow }
            if settings.panelSections.contains(.actions) { actions }
            sentinelRow
            if settings.panelSections.contains(.apps) {
                MenuBarBusiestApps(
                    showAll: { open(.dashboard, .monitor(.processList)) },
                    show: { open(.dashboard, .monitor(.processDetail(Int($0)))) }
                )
            }
            if let note {
                Text(note).font(Type.text(11)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
            }
            footer
        }
        .padding(14)
        .frame(width: 360)
        .background(Theme.paper)
        .onReceive(SystemMonitor.shared.snapshotUpdates) { snapshot = $0 }
        .task {
            // Keep protection status fresh while the panel is open.
            while !Task.isCancelled {
                protection.connect()
                protection.refresh()
                try? await Task.sleep(nanoseconds: 3_000_000_000)
            }
        }
        .onAppear {
            SystemMonitor.shared.start()
            snapshot = SystemMonitor.shared.latest
            Task { await store.loadTrash(force: true) }
        }
    }

    // MARK: Sections

    private var header: some View {
        HStack(spacing: 10) {
            HStack(spacing: 0) {
                Wordmark(size: 20)
            }
            Spacer()
            VStack(alignment: .trailing, spacing: 0) {
                Text("\(snapshot.healthScore)")
                    .font(Type.number(16, weight: .semibold))
                    .foregroundStyle(Self.health(snapshot.healthScore))
                Text("Health").font(Type.number(8)).foregroundStyle(Theme.faint)
            }
            .contentShape(Rectangle())
            .help("System health from CPU, memory pressure, disk space, thermal state and swap")
            .actsAsButton("Health \(snapshot.healthScore)") { open(.dashboard, .monitor(.healthScore)) }
        }
    }

    private var metrics: some View {
        LazyVGrid(columns: [GridItem(.flexible(), spacing: 8), GridItem(.flexible(), spacing: 8)], spacing: 8) {
            tile(
                "CPU", value: Self.percent(snapshot.cpu.total),
                detail: "load \(String(format: "%.2f", snapshot.loadAverage.first ?? 0))",
                tint: Self.tint(snapshot.cpu.total), history: SystemMonitor.shared.cpuHistory, max: 1
            ) { open(.dashboard, .monitor(.topCPU)) }
            tile(
                "Memory", value: Format.memory(snapshot.memory.used),
                detail: "\(snapshot.memory.pressureTitle) · of \(Format.memory(snapshot.memory.total))",
                tint: Theme.pressure(snapshot.memory.pressureLevel), history: SystemMonitor.shared.memoryHistory, max: 1
            ) { open(.dashboard, .monitor(.memoryOverview)) }
            tile(
                "Disk free", value: Format.bytes(Self.free(snapshot)),
                detail: "\(Self.percent(snapshot.disk.usedFraction)) used of \(Format.bytes(snapshot.disk.total))",
                tint: Self.tint(snapshot.disk.usedFraction), history: SystemMonitor.shared.diskWriteHistory, max: nil
            ) { open(.space, nil) }
            tile(
                "Network", value: "↓ \(Format.rate(snapshot.network.rxPerSec))",
                detail: "↑ \(Format.rate(snapshot.network.txPerSec))",
                tint: Theme.info, history: SystemMonitor.shared.netRxHistory, max: nil
            ) { open(.dashboard, .monitor(.networkOverview)) }
        }
    }

    private var protectionCard: some View {
        let status = protection.status
        let running = status?.running == true
        let connecting = status == nil && protection.agentInstalled
        let alerts = status?.alertCount ?? protection.alerts.count
        return HStack(spacing: 10) {
            Image(systemName: alerts > 0 ? "exclamationmark.shield.fill" : (running ? "checkmark.shield.fill" : (connecting ? "shield" : "shield.slash")))
                .font(.system(size: 20))
                .foregroundStyle(alerts > 0 ? Theme.danger : (running ? Theme.success : (connecting ? Theme.muted : Theme.warning)))
            VStack(alignment: .leading, spacing: 2) {
                Text(alerts > 0 ? "\(alerts) threat alert\(alerts == 1 ? "" : "s")" : (running ? "Real-time protection on" : (connecting ? "Real-time protection" : "Real-time protection off")))
                    .font(Type.text(12, weight: .semibold)).foregroundStyle(Theme.ink)
                Text(running ? "Watching \(status?.watchedPaths.count ?? 0) folders\(status?.lastScan.map { " · checked " + Format.relative($0) } ?? "")"
                     : (connecting ? "Connecting…" : (protection.agentInstalled ? "Off" : "Not set up")))
                    .font(Type.text(11)).foregroundStyle(Theme.muted).lineLimit(1)
            }
            Spacer()
            if alerts > 0 {
                Button("Review") { open(.protection, .protection(.alerts)) }.buttonStyle(MenuButtonStyle(kind: .primary))
            } else if !running && !connecting {
                Button("Turn On") { protection.start() }.buttonStyle(MenuButtonStyle(kind: .primary))
                    .disabled(!protection.agentInstalled)
            }
        }
        .padding(10)
        .background(Box().fill(Theme.canvas))
        .overlay(Box().stroke(alerts > 0 ? Theme.danger.opacity(0.6) : Theme.line))
    }

    /// The graph keeps the last minute, against `max` or, without one, its own largest value.
    private func tile(
        _ title: String, value: String, detail: String, tint: Color,
        history: [Double], max: Double?, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(Type.number(9)).foregroundStyle(Theme.muted)
                Text(value)
                    .font(Type.number(15, weight: .semibold))
                    .foregroundStyle(Theme.ink)
                    .lineLimit(1)
                    .minimumScaleFactor(0.7)
                Text(detail).font(Type.text(10)).foregroundStyle(Theme.muted).lineLimit(1)
                MenuSparkline(values: history, peak: max, tint: Theme.lead(tint))
                    .frame(height: 22)
            }
            .padding(9)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Box().fill(Theme.canvas))
            .overlay(Box().stroke(Theme.line))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var batteryRow: some View {
        HStack(spacing: 8) {
            if let battery = snapshot.battery {
                let level = battery.percent <= 10 ? 0 : (battery.percent <= 50 ? 1 : 2)
                Image(systemName: battery.isCharging ? "battery.100.bolt" : ["battery.0", "battery.25", "battery.75"][level])
                    .foregroundStyle(battery.percent < 20 && !battery.onAC ? Theme.danger : Theme.success)
                Text("\(battery.percent)%").font(Type.number(12, weight: .semibold)).foregroundStyle(Theme.ink)
                Text(Self.batteryState(battery)).font(Type.text(11)).foregroundStyle(Theme.muted)
                Spacer()
                if let health = battery.healthFraction {
                    Text("health \(Int((health * 100).rounded()))%\(battery.cycleCount.map { " · \($0) cycles" } ?? "")")
                        .font(Type.number(10)).foregroundStyle(Theme.muted)
                }
            }
        }
        .padding(.horizontal, 4)
    }

    /// One menu-bar switch for the Sentinel, and an auto-clean switch once
    /// it is on. The same settings live in Settings › Menu Bar & Background.
    private var sentinelRow: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(icon: "folder.badge.questionmark")
                    .foregroundStyle(Theme.accent)
                VStack(alignment: .leading, spacing: 1) {
                    Text("Sentinel")
                        .font(Type.text(12, weight: .semibold))
                        .foregroundStyle(Theme.ink)
                    Text("Clean leftovers when apps move to Trash")
                        .font(Type.number(10))
                        .foregroundStyle(Theme.muted)
                        .lineLimit(1)
                }
                Spacer()
                Toggle("", isOn: $settings.sentinelEnabled)
                    .toggleStyle(.switch)
                    .controlSize(.small)
                    .labelsHidden()
                    .tint(Theme.accent)
            }
            if settings.sentinelEnabled {
                Toggle("Clean automatically", isOn: $settings.sentinelAutoClean)
                    .toggleStyle(.checkbox)
                    .font(Type.text(11))
                    .foregroundStyle(Theme.muted)
            }
        }
        .padding(10)
        .background(Box().fill(Theme.canvas))
        .overlay(Box().stroke(Theme.line))
    }

    private static func batteryState(_ b: BatterySample) -> String {
        b.isCharging ? "charging" : (b.onAC ? "on power" : (b.minutesRemaining.map { "\($0 / 60)h \($0 % 60)m left" } ?? "on battery"))
    }

    private var actions: some View {
        VStack(spacing: 6) {
            actionRow(icon: Glyph.system.rawValue, title: junkTitle, detail: junkDetail,
                      button: cleanup.scanState.isLoading ? "Stop" : (cleanup.recommendedBytes > 0 ? "Clean" : "Scan"),
                      confirm: !cleanup.scanState.isLoading && cleanup.recommendedBytes > 0
                          ? SelectionDockView.label(SettingsStore.shared.removal.actionTitle, bytes: cleanup.recommendedBytes) : nil,
                      busy: cleanup.cleaning || busy == "junk") {
                if cleanup.scanState.isLoading { cleanup.stopScan() }
                else if cleanup.recommendedBytes > 0 { cleanJunk() }
                else { cleanup.scan() }
            }
            actionRow(icon: "memorychip", title: "Free up memory", detail: "",
                      liveDetail: { "\(Format.memory($0.memory.cached)) cached · \(Format.memory($0.memory.swapUsed)) swap" },
                      button: "Free", busy: busy == "ram") {
                busy = "ram"
                Task {
                    let before = SystemMonitor.shared.latest.memory.free
                    await store.purgeMemory()
                    let gained = SystemMonitor.shared.latest.memory.free - before
                    note = gained > 0 ? "Freed \(Format.memory(gained)) of memory." : "Memory purge finished."
                    busy = nil
                }
            }
            actionRow(icon: Glyph.bin.rawValue, title: "Trash",
                      detail: store.trash.map { "\(Format.bytes($0.bytes)) · \(Format.count($0.files)) files" } ?? "Measuring…",
                      button: "Empty", confirm: SelectionDockView.label("Delete", bytes: store.trash?.bytes ?? 0), busy: busy == "trash", disabled: (store.trash?.bytes ?? 0) == 0) {
                busy = "trash"
                Task {
                    let freed = store.trash?.bytes ?? 0
                    await store.emptyTrash()
                    note = store.lastFailures.isEmpty ? "Emptied the Trash · \(Format.bytes(freed)) freed." : "Some items could not be removed from the Trash."
                    busy = nil
                }
            }
        }
    }

    private var junkTitle: String {
        if cleanup.cleaning { return "Cleaning…" }
        if cleanup.scanState.isLoading { return "Scanning for junk…" }
        if cleanup.recommendedBytes > 0 { return "\(Format.bytes(cleanup.recommendedBytes)) of junk found" }
        if cleanup.hasResults { return "No junk to clean" }
        return "System junk"
    }

    private var junkDetail: String {
        if cleanup.scanState.isLoading {
            return "\(cleanup.currentCategory?.title ?? "Preparing") · \(Format.bytes(cleanup.totalBytes)) so far"
        }
        if let run = cleanup.lastClean, !cleanup.hasResults || cleanup.recommendedBytes == 0 {
            return "Last clean freed \(Format.bytes(run.bytes)) \(Format.relative(run.date))"
        }
        if cleanup.recommendedBytes > 0 {
            return "\(cleanup.recommended.count) safe items · caches, logs, temporary files"
        }
        return "Caches, logs and temporary files"
    }

    private func cleanJunk() {
        busy = "junk"
        let targets = cleanup.recommended
        let bytes = cleanup.recommendedBytes
        Task {
            await cleanup.clean(targets, title: "Menu bar: clean junk")
            note = "Cleaned \(Format.bytes(cleanup.lastClean?.bytes ?? bytes)) of junk."
            busy = nil
        }
    }

    /// A row with one button. With `confirm` the button deletes: the first press
    /// turns it red and says how much goes, the second one does it.
    private func actionRow(
        icon: String, title: String, detail: String, liveDetail: ((MetricsSnapshot) -> String)? = nil,
        button: String, confirm: String? = nil, busy: Bool, disabled: Bool = false, action: @escaping () -> Void
    ) -> some View {
        let waiting = confirm != nil && asked?.row == icon
        return HStack(spacing: 10) {
            Image(icon: icon).frame(width: 18).foregroundStyle(Theme.accent)
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(Type.text(12, weight: .semibold)).foregroundStyle(Theme.ink)
                if let liveDetail {
                    Text(liveDetail(snapshot)).font(Type.number(10)).foregroundStyle(Theme.muted).lineLimit(1)
                } else {
                    Text(waiting ? (confirm.flatMap(SelectionDockView.consequence) ?? detail) : detail)
                        .font(Type.text(11)).foregroundStyle(Theme.muted).lineLimit(1)
                }
            }
            Spacer()
            if busy {
                ProgressView().controlSize(.small)
            } else {
                Button(waiting ? (confirm ?? button) : button) {
                    guard confirm != nil else { return action() }
                    if let asked, asked.row == icon {
                        // A double-click is one press, not a yes.
                        guard Date().timeIntervalSince(asked.at) > 0.6 else { return }
                        self.asked = nil
                        action()
                    } else {
                        let now = Date()
                        asked = (icon, now)
                        Task {
                            try? await Task.sleep(nanoseconds: 6_000_000_000)
                            if asked?.at == now { asked = nil }
                        }
                    }
                }
                .buttonStyle(MenuButtonStyle(kind: waiting ? .danger : .secondary))
                .disabled(disabled)
            }
        }
        .padding(.vertical, 2)
    }

    private var updateRow: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Image(systemName: "arrow.down.circle.fill").font(.system(size: 18)).foregroundStyle(Theme.accent)
                VStack(alignment: .leading, spacing: 1) {
                    Text("MacLean \(updater.release?.version ?? "") is available").font(Type.text(12, weight: .semibold)).foregroundStyle(Theme.ink)
                    Text("You have \(Updater.currentVersion)").font(Type.number(10)).foregroundStyle(Theme.muted)
                }
                Spacer()
                switch updater.phase {
                case .downloading:
                    Button("Cancel") { updater.cancelDownload() }.buttonStyle(MenuButtonStyle(kind: .secondary))
                case .verifying, .installing, .checking:
                    ProgressView().controlSize(.small)
                default:
                    Button("Update") { updater.install() }.buttonStyle(MenuButtonStyle(kind: .primary))
                }
            }
            switch updater.phase {
            case .downloading(let received, let total, let rate):
                UpdateProgressBar(received: received, total: total, rate: rate, compact: true)
            case .verifying:
                Text("Verifying…").font(Type.text(10)).foregroundStyle(Theme.muted)
            case .installing:
                Text("Installing, MacLean will reopen…").font(Type.text(10)).foregroundStyle(Theme.muted)
            case .failed(let message):
                Text(message).font(Type.text(10)).foregroundStyle(Theme.danger)
            default:
                EmptyView()
            }
        }
        .padding(10)
        .background(Box().fill(Theme.accent.opacity(0.10)))
        .overlay(Box().stroke(Theme.accent.opacity(0.35)))
    }

    private var footer: some View {
        HStack {
            Button("Open MacLean") { openMain() }.buttonStyle(MenuButtonStyle(kind: .primary))
            Spacer()
            Button { open(.settings, .settings(.menuBar)) } label: { Image(systemName: "gearshape") }
                .buttonStyle(IconButtonStyle()).foregroundStyle(Theme.muted).help("Menu bar settings")
            Button("Quit") { NSApp.terminate(nil) }.buttonStyle(.plain).font(Type.text(11)).foregroundStyle(Theme.muted)
                .keyboardShortcut("q")
        }
    }

    // MARK: Helpers

    private static func free(_ s: MetricsSnapshot) -> Int64 { s.disk.availableImportant > 0 ? s.disk.availableImportant : s.disk.available }
    private static func percent(_ v: Double) -> String { "\(Int((v * 100).rounded()))%" }
    private static func tint(_ v: Double) -> Color { Theme.load(v) }
    private static func health(_ score: Int) -> Color { Theme.health(score) }

    private func open(_ section: AppSection, _ route: Route?) {
        Navigator.shared.go(section, route)
        openMain()
    }

    private func openMain() {
        MenuBarController.shared.closePanel()
        Self.showMainWindow()
    }

    static func showMainWindow() {
        NSApp.activate(ignoringOtherApps: true)
        if let window = NSApp.windows.first(where: { $0.identifier?.rawValue.hasPrefix("main") == true || $0.title == "MacLean" }) {
            if window.isMiniaturized { window.deminiaturize(nil) }
            window.makeKeyAndOrderFront(nil)
        } else {
            WindowOpener.action?(id: "main")
        }
    }
}

/// The three busiest processes in the menu bar panel.
///
/// Taken from the monitor's process list each time there is a new one, and
/// asked for at the pace of a summary: the list costs a run of `ps`, and
/// three rows do not need one every three seconds.
struct MenuBarBusiestApps: View {
    struct Row: Identifiable, Equatable {
        var pid: Int32
        var name: String
        var cpu: Double
        var memory: Int64
        /// The app the process belongs to, for its icon.
        var bundle: String?
        var id: Int32 { pid }
    }

    let showAll: () -> Void
    let show: (Int32) -> Void
    @State private var rows: [Row] = []

    /// The `count` busiest of `list`, busiest first; equally busy ones in the order of their pids.
    nonisolated static func busiest(_ list: [ProcessSample], count: Int = 3) -> [ProcessSample] {
        Array(list.sorted { ($0.cpu, $1.pid) > ($1.cpu, $0.pid) }.prefix(count))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text("Busiest apps").font(Type.number(9)).foregroundStyle(Theme.muted)
                Spacer()
                Button("All", action: showAll).buttonStyle(.plain).font(Type.number(9)).foregroundStyle(Theme.accent)
            }
            if rows.isEmpty {
                Text("Reading processes…").font(Type.text(11)).foregroundStyle(Theme.faint)
            }
            ForEach(rows) { row in
                HStack(spacing: 8) {
                    if let bundle = row.bundle {
                        AppsIcon(path: bundle, size: 16)
                    } else {
                        Image(systemName: "gearshape").font(.system(size: 10)).foregroundStyle(Theme.faint).frame(width: 16, height: 16)
                    }
                    Text(row.name).font(Type.text(11)).foregroundStyle(Theme.ink).lineLimit(1)
                    Spacer()
                    Text(String(format: "%.0f%%", row.cpu)).font(Type.number(10, weight: .semibold)).foregroundStyle(Theme.ink)
                    Text(Format.memory(row.memory)).font(Type.number(10)).foregroundStyle(Theme.muted).frame(width: 64, alignment: .trailing)
                }
                .contentShape(Rectangle())
                .actsAsButton("\(row.name), \(Int(row.cpu)) percent CPU, \(Format.memory(row.memory))") { show(row.pid) }
            }
        }
        // Reading the summary is what asks the monitor for the next list.
        .onAppear { take(SystemMonitor.shared.processSummary) }
        .onReceive(SystemMonitor.shared.processUpdates) { list in
            take(list)
            _ = SystemMonitor.shared.processSummary
        }
    }

    private func take(_ list: [ProcessSample]) {
        let known = Dictionary(rows.map { ($0.pid, $0.bundle) }, uniquingKeysWith: { first, _ in first })
        let next = Self.busiest(list).map { process in
            Row(
                pid: process.pid, name: process.name, cpu: process.cpu, memory: process.memory,
                // Looked up once for a process, not with every list.
                bundle: known[process.pid] ?? NSRunningApplication(processIdentifier: process.pid)?.bundleURL?.path
            )
        }
        if next != rows { rows = next }
    }
}

struct MenuButtonStyle: ButtonStyle {
    enum Kind { case primary, secondary, danger }
    var kind: Kind
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(Type.text(11, weight: .semibold))
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .foregroundStyle(kind == .secondary ? Theme.ink : (Theme.onRed))
            .background(Box().fill(
                kind == .primary ? Theme.blue : (kind == .danger ? Theme.red : Theme.line.opacity(0.6))))
            .opacity(enabled ? (configuration.isPressed ? 0.75 : 1) : 0.4)
    }
}

/// A small history line for the menu bar panel, drawn with SwiftUI instead of
/// the live Metal surface: the panel only changes with a 2-second sample, so a
/// second renderer and its per-frame work would be pure overhead.
private struct MenuSparkline: View {
    let values: [Double]
    let peak: Double?
    let tint: Color

    var body: some View {
        Canvas { context, size in
            let points = Array(values.suffix(60))
            guard points.count > 1 else { return }
            let top = max(peak ?? (points.max() ?? 1), 0.0001)
            var line = Path()
            for (index, value) in points.enumerated() {
                let x = size.width * CGFloat(index) / CGFloat(points.count - 1)
                let y = size.height * (1 - CGFloat(min(max(value / top, 0), 1)))
                if index == 0 {
                    line.move(to: CGPoint(x: x, y: y))
                } else {
                    line.addLine(to: CGPoint(x: x, y: y))
                }
            }
            var fill = line
            fill.addLine(to: CGPoint(x: size.width, y: size.height))
            fill.addLine(to: CGPoint(x: 0, y: size.height))
            fill.closeSubpath()
            context.fill(fill, with: .color(tint.opacity(0.15)))
            context.stroke(line, with: .color(tint), lineWidth: 1.2)
        }
        .allowsHitTesting(false)
    }
}

/// Posts a notification when the realtime agent reports new threat alerts,
/// so threats surface even when MacLean's window is closed.
@MainActor
final class ThreatWatcher {
    static let shared = ThreatWatcher()
    private var task: Task<Void, Never>?
    private var seenAlertIDs: Set<UUID> = []
    private var lastThreatCount: Int?
    private var primed = false

    func start() {
        guard task == nil else { return }
        ProtectionStore.shared.monitor.connect()
        ProtectionStore.shared.monitor.setSentinel(MenuBarSettings.shared.sentinelEnabled)
        task = Task { [weak self] in
            while !Task.isCancelled {
                self?.check()
                try? await Task.sleep(nanoseconds: 20_000_000_000)
            }
        }
    }

    private func check() {
        let client = ProtectionStore.shared.monitor
        client.connect()
        client.refresh()
        let alerts = client.alerts
        let settings = MenuBarSettings.shared

        // Wait for the first real answer, then treat what is already on disk
        // as history: this watcher notifies only about events that happen
        // while MacLean is running.
        if !primed {
            guard client.status != nil else { return }
            seenAlertIDs = Set(alerts.map(\.id))
            lastThreatCount = alerts.filter { $0.kind != "app-trashed" }.count
            primed = true
            return
        }

        // Threats and Trash events share the alert list but not their
        // notifications: an app moved to Trash is not malware.
        let threats = alerts.filter { $0.kind != "app-trashed" }
        let previousThreats = lastThreatCount
        lastThreatCount = threats.count
        if primed, let previous = previousThreats, threats.count > previous, settings.notifyThreats {
            let newest = threats.first
            Notifier.post(
                title: threats.count - previous == 1 ? "MacLean found a threat" : "MacLean found \(threats.count - previous) threats",
                body: newest.map { "\($0.title) · \(($0.path as NSString).lastPathComponent)" } ?? "Open MacLean › Protection › Alerts to review."
            )
        }

        if primed, settings.sentinelEnabled {
            for alert in alerts where !seenAlertIDs.contains(alert.id) && alert.kind == "app-trashed" {
                if settings.sentinelAutoClean {
                    Task { await Sentinel.shared.clean(alert) }
                } else {
                    let bundleID = Bundle(url: URL(fileURLWithPath: alert.path))?.bundleIdentifier ?? ""
                    Notifier.post(
                        title: "App moved to Trash",
                        body: alert.detail,
                        category: Notifier.sentinelCategory,
                        identifier: "sentinel-\(alert.id.uuidString)",
                        userInfo: ["appID": bundleID]
                    )
                }
            }
        }

        seenAlertIDs.formUnion(alerts.map(\.id))
    }
}

@preconcurrency import UserNotifications

enum Notifier {
    static let updateCategory = "maclean.update"
    static let updateAction = "maclean.update.install"
    static let sentinelCategory = "maclean.sentinel"
    static let sentinelReview = "maclean.sentinel.review"

    /// Registers the "Update" and "Review Leftovers" buttons and routes
    /// clicks back into the app.
    @MainActor static func configure() {
        let center = UNUserNotificationCenter.current()
        center.delegate = NotificationHandler.shared
        let update = UNNotificationAction(identifier: updateAction, title: "Update", options: [.foreground])
        let later = UNNotificationAction(identifier: "maclean.update.later", title: "Later", options: [])
        let review = UNNotificationAction(identifier: sentinelReview, title: "Review Leftovers", options: [.foreground])
        let sentinelLater = UNNotificationAction(identifier: "maclean.sentinel.later", title: "Later", options: [])
        center.setNotificationCategories([
            UNNotificationCategory(identifier: updateCategory, actions: [update, later], intentIdentifiers: [], options: []),
            UNNotificationCategory(identifier: sentinelCategory, actions: [review, sentinelLater], intentIdentifiers: [], options: []),
        ])
    }

    static func post(
        title: String,
        body: String,
        category: String? = nil,
        identifier: String? = nil,
        userInfo: [String: String] = [:]
    ) {
        let center = UNUserNotificationCenter.current()
        center.requestAuthorization(options: [.alert, .sound]) { granted, _ in
            guard granted else { return }
            let content = UNMutableNotificationContent()
            content.title = title
            content.body = body
            content.sound = .default
            content.userInfo = userInfo
            if let category { content.categoryIdentifier = category }
            UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: identifier ?? UUID().uuidString, content: content, trigger: nil))
        }
    }
}

final class NotificationHandler: NSObject, UNUserNotificationCenterDelegate, @unchecked Sendable {
    static let shared = NotificationHandler()

    /// Show banners even while MacLean is the frontmost app.
    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .sound, .list])
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        let category = response.notification.request.content.categoryIdentifier
        let action = response.actionIdentifier
        DispatchQueue.main.async {
            MainActor.assumeIsolated {
                if category == Notifier.updateCategory {
                    if action == "maclean.update.later" { return }
                    MenuBarPanel.showMainWindow()
                    Updater.shared.showPopup = true
                    if action == Notifier.updateAction { Updater.shared.install() }
                } else if category == Notifier.sentinelCategory {
                    if action == "maclean.sentinel.later" { return }
                    MenuBarPanel.showMainWindow()
                    let info = response.notification.request.content.userInfo
                    if let appID = info["appID"] as? String, !appID.isEmpty {
                        Navigator.shared.go(.apps, .apps(.orphanGroup(appID)))
                    } else {
                        Navigator.shared.go(.apps, .apps(.orphans))
                    }
                } else if action == UNNotificationDefaultActionIdentifier {
                    Navigator.shared.go(.protection, nil)
                    MenuBarPanel.showMainWindow()
                }
            }
        }
        completionHandler()
    }
}
