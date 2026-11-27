import AppKit
import MacLeanCore
import SwiftUI

// The process screens. SwiftUI lays out a row for each process and handles its
// clicks; what the row says is drawn live, from the table (see
// `MonitorProcessModels.swift`), so a new process list is one Metal frame and
// not a rebuilt list.

enum MonitorProcessSort: String, CaseIterable, Hashable {
    case cpu = "CPU"
    case memory = "Memory"
    case name = "Name"
    case pid = "PID"

    func sorted(_ list: [ProcessSample]) -> [ProcessSample] {
        switch self {
        case .cpu: return list.sorted { ($0.cpu, $0.memory) > ($1.cpu, $1.memory) }
        case .memory: return list.sorted { $0.memory > $1.memory }
        case .name: return list.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        case .pid: return list.sorted { $0.pid < $1.pid }
        }
    }
}

/// Shared selection + quit footer for process lists.
struct MonitorProcessSelectionFooter: View {
    let table: MonitorProcessTable
    @ObservedObject var picked: MonitorProcessTable.Picked
    @ObservedObject var layout: MonitorProcessTable.Layout
    @Binding var force: Bool
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let visible = table.rows(asking: false)
        let chosen = visible.filter { picked.pids.contains($0.pid) && !monitorIsProtected($0.pid) }
        VStack(alignment: .leading, spacing: 8) {
            Toggle("Force quit (SIGKILL — unsaved work is lost)", isOn: $force).toggleStyle(EditorialToggleStyle())
            SelectionBar(
                selectedCount: chosen.count,
                totalCount: visible.count,
                selectedBytes: chosen.reduce(0) { $0 + $1.memory },
                actionTitle: force ? "Force Quit Selected" : "Quit Selected",
                confirmMessage: force
                    ? "Sends SIGKILL to \(chosen.count) process(es): \(chosen.prefix(6).map(\.name).joined(separator: ", ")). They stop immediately and unsaved work is lost. launchd, the kernel and MacLean are always skipped."
                    : "Sends SIGTERM to \(chosen.count) process(es): \(chosen.prefix(6).map(\.name).joined(separator: ", ")), asking them to exit. launchd, the kernel and MacLean are always skipped.",
                busy: store.actionBusy,
                onSelectAll: { picked.pids = Set(table.rows(asking: false).filter { !monitorIsProtected($0.pid) }.map(\.pid)) },
                onSelectNone: { picked.pids = [] }
            ) {
                let pids = chosen.map(\.pid)
                let names = Dictionary(chosen.map { ($0.pid, $0.name) }, uniquingKeysWith: { a, _ in a })
                let memory = Dictionary(chosen.map { ($0.pid, $0.memory) }, uniquingKeysWith: { a, _ in a })
                Task {
                    await store.signal(pids, force: force, names: names, memory: memory)
                    picked.pids = []
                }
            }
            if !store.lastFailures.isEmpty {
                FailureList(failures: store.lastFailures)
                Text("Processes owned by root or other users need administrator rights — open one and use “Quit as Administrator”.")
                    .font(Type.text(11)).foregroundStyle(Theme.muted)
            }
        }
    }
}

/// One row of a process table: a tick box, the name with a badge, a second
/// line and the figures. SwiftUI gives it its place, its hover and its
/// buttons; everything it says is one live slot, drawn for whichever process
/// is on this row when a frame is drawn. Clicks act on that process too.
struct MonitorProcessRow: View {
    let table: MonitorProcessTable
    let index: Int
    var highlightCPU = true
    @EnvironmentObject private var nav: Navigator
    @State private var hovering = false

    static let titleFont = LiveFont.text(12, weight: .medium)
    static let subtitleFont = LiveFont.mono(10)
    static let valueFont = LiveFont.mono(11, weight: .semibold)
    static let badgeFont = LiveFont.mono(8, weight: .bold)
    /// From the left edge of the row to its text: the box and the gap after it.
    static let indent: CGFloat = 25

    var body: some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text("0").font(Self.titleFont.font)
                Text("0").font(Self.subtitleFont.font)
            }
            .hidden()
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay {
                LiveSlot(content: .draw(
                    label: "Process",
                    spoken: { [table, index] _ in table.row(index).map { Self.spoken($0, picked: table.isPicked($0.pid)) } ?? "" },
                    { [table, index, highlightCPU] rect, _, canvas in
                        guard let process = table.row(index) else { return }
                        Self.paint(process, picked: table.isPicked(process.pid), highlightCPU: highlightCPU, in: rect, on: &canvas)
                    }
                ))
            }
            .overlay(alignment: .leading) {
                Button { table.toggle(row: index) } label: {
                    Color.clear.frame(width: Self.indent).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Select")
            }
            if hovering {
                Button {
                    guard let process = table.row(index) else { return }
                    if let path = MonitorProbe.executablePath(process.pid) {
                        EngineActions.reveal(path)
                    } else {
                        ToastCenter.shared.show("The executable of \(process.name) cannot be read")
                    }
                } label: { Image(systemName: "magnifyingglass") }
                    .buttonStyle(.plain).foregroundStyle(Theme.muted).help("Reveal in Finder")
            }
            Button(action: open) {
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold))
            }
            .buttonStyle(.plain).foregroundStyle(Theme.faint).help("Details")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 7)
        .background(RoundedRectangle(cornerRadius: 7).fill(hovering ? Theme.line.opacity(0.4) : .clear))
        .contentShape(Rectangle())
        .onHover { hovering = $0 }
        .onTapGesture(count: 2, perform: open)
    }

    private func open() {
        if let process = table.row(index) { nav.push(.monitor(.processDetail(Int(process.pid)))) }
    }

    static func badge(_ process: ProcessSample) -> (text: String, tint: Color)? {
        if monitorIsProtected(process.pid) { return ("PROTECTED", Theme.muted) }
        if process.user == "root" { return ("ROOT", Theme.warning) }
        return nil
    }

    static func figures(_ process: ProcessSample, highlightCPU: Bool) -> String {
        highlightCPU ? "\(MonitorFmt.psCPU(process.cpu))  \(Format.bytes(process.memory))" : Format.bytes(process.memory)
    }

    static func subtitle(_ process: ProcessSample) -> String {
        "pid \(process.pid) · \(process.user) · \(MonitorFmt.psCPU(process.cpu)) CPU"
    }

    static func spoken(_ process: ProcessSample, picked: Bool) -> String {
        "\(process.name), \(subtitle(process)), \(Format.bytes(process.memory))\(picked ? ", selected" : "")"
    }

    /// Draws the row for `process` into the slot.
    @MainActor
    static func paint(_ process: ProcessSample, picked: Bool, highlightCPU: Bool, in rect: CGRect, on canvas: inout LiveCanvas) {
        // The tick box.
        let box = CGRect(x: rect.minX + 1, y: (rect.midY - 6.5).rounded(), width: 13, height: 13)
        if picked {
            canvas.fill(box, radius: 3, color: Theme.accent)
            canvas.text("✓", font: .text(10, weight: .bold), color: .white, in: box, align: .center)
        } else {
            canvas.outline(box, radius: 3, lineWidth: 1.3, color: Theme.faint)
        }

        // The figures, against the right edge.
        let figures = figures(process, highlightCPU: highlightCPU)
        let figuresWidth = min(rect.width / 2, canvas.width(of: figures, font: valueFont) + 1)
        canvas.text(figures, font: valueFont, color: Theme.ink, in: CGRect(x: rect.maxX - figuresWidth, y: rect.minY, width: figuresWidth, height: rect.height), align: .trailing)

        // Two lines of text between them, sharing the height as their fonts do.
        let layout = LiveTextLayout.shared
        let (titleUp, titleDown) = layout.metrics(titleFont)
        let (subtitleUp, subtitleDown) = layout.metrics(subtitleFont)
        let titleHeight = (rect.height - 2) * (titleUp + titleDown) / (titleUp + titleDown + subtitleUp + subtitleDown)
        let left = rect.minX + indent
        let room = rect.maxX - figuresWidth - 8 - left
        guard room > 0 else { return }
        let titleRect = CGRect(x: left, y: rect.minY, width: room, height: titleHeight)

        var titleRoom = room
        if let badge = badge(process) {
            let width = canvas.width(of: badge.text, font: badgeFont) + 10
            titleRoom = max(0, room - width - 6)
            let name = min(titleRoom, canvas.width(of: process.name, font: titleFont) + 1)
            let (up, down) = layout.metrics(badgeFont)
            let frame = CGRect(x: left + name + 6, y: titleRect.midY - (up + down) / 2 - 2, width: width, height: up + down + 4)
            if frame.maxX <= rect.maxX - figuresWidth {
                canvas.fill(frame, radius: 3, color: badge.tint.opacity(0.13))
                canvas.text(badge.text, font: badgeFont, color: badge.tint, in: frame, align: .center)
            }
        }
        canvas.text(process.name, font: titleFont, color: Theme.ink, in: CGRect(x: left, y: titleRect.minY, width: titleRoom, height: titleHeight))
        canvas.text(
            subtitle(process), font: subtitleFont, color: Theme.muted,
            in: CGRect(x: left, y: titleRect.maxY + 2, width: room, height: rect.maxY - titleRect.maxY - 2)
        )
    }
}

/// The rows of a table. It alone hears how many there are, so a process
/// starting or stopping lays out one row more or less and nothing else.
struct MonitorProcessRows: View {
    let table: MonitorProcessTable
    @ObservedObject var layout: MonitorProcessTable.Layout
    var highlightCPU = true
    /// Build rows only as they are scrolled to: for the list of every process.
    var lazy = true

    var body: some View {
        if lazy {
            LazyVStack(spacing: 0) { rows }
        } else {
            VStack(spacing: 0) { rows }
        }
    }

    private var rows: some View {
        ForEach(0..<layout.rows, id: \.self) { index in
            MonitorProcessRow(table: table, index: index, highlightCPU: highlightCPU)
        }
    }
}

// MARK: - Top CPU / memory

struct MonitorTopProcessesScreen: View {
    enum Mode { case cpu, memory }
    let mode: Mode
    @StateObject private var table: MonitorProcessTable
    @State private var force = false

    init(mode: Mode) {
        self.mode = mode
        _table = StateObject(wrappedValue: MonitorProcessTable(sort: mode == .cpu ? .cpu : .memory, limit: 25))
    }

    var body: some View {
        let list = table
        let limit = Binding(get: { list.limit ?? 25 }, set: { list.limit = $0 })
        ScreenScaffold(mode == .cpu ? "Top CPU" : "Top Memory", subtitle: "Live from ps · refreshed every 3 samples") {
            TileGrid {
                if mode == .cpu {
                    LiveStatTile(label: "System CPU", icon: "cpu", tint: Theme.accent, value: { MonitorFmt.cpu($0.s.cpu.total) }, history: { $0.monitor.cpuHistory })
                    LiveStatTile(label: "Sum of processes", value: { _ in MonitorFmt.psCPU(LiveProcesses.shared.totals.cpu) }, detail: { _ in "100% = one full core" })
                    LiveStatTile(
                        label: "Busiest", tint: Theme.danger,
                        value: { _ in LiveProcesses.shared.byCPU.first.map { MonitorFmt.psCPU($0.cpu) } ?? "—" },
                        detail: { _ in LiveProcesses.shared.byCPU.first?.name ?? "" }
                    )
                    LiveStatTile(label: "Above 10%", tint: Theme.warning, value: { _ in "\(LiveProcesses.shared.all.filter { $0.cpu > 10 }.count)" })
                } else {
                    LiveStatTile(label: "Used memory", icon: "memorychip", tint: Theme.info, value: { Format.bytes($0.s.memory.used) }, history: { $0.monitor.memoryHistory })
                    LiveStatTile(label: "Sum of RSS", value: { _ in Format.bytes(LiveProcesses.shared.totals.memory) }, detail: { _ in "shared pages counted per process" })
                    LiveStatTile(
                        label: "Largest", tint: Theme.danger,
                        value: { _ in LiveProcesses.shared.byMemory.first.map { Format.bytes($0.memory) } ?? "—" },
                        detail: { _ in LiveProcesses.shared.byMemory.first?.name ?? "" }
                    )
                    LiveStatTile(label: "Over 500 MB", tint: Theme.warning, value: { _ in "\(LiveProcesses.shared.all.filter { $0.memory > 500_000_000 }.count)" })
                }
            }
            Card(mode == .cpu ? "Top 10 share" : "Top 10 resident size") {
                VStack(spacing: 8) {
                    ForEach(0..<10, id: \.self) { rank in
                        MonitorRankedProcessBar(rank: rank, order: mode == .cpu ? .cpu : .memory, tint: mode == .cpu ? Theme.accent : Theme.info)
                    }
                }
            }
            MonitorTopRows(table: table, layout: table.layout, mode: mode, limit: limit, force: $force)
        }
        .task { await SystemMonitor.shared.refreshProcesses() }
    }
}

/// The table of a top-processes screen, once there is a list to show.
private struct MonitorTopRows: View {
    let table: MonitorProcessTable
    @ObservedObject var layout: MonitorProcessTable.Layout
    let mode: MonitorTopProcessesScreen.Mode
    @Binding var limit: Int
    @Binding var force: Bool

    var body: some View {
        if layout.waiting {
            LoadingPanel(text: "Sampling processes…")
        } else {
            HStack {
                LiveSectionHeader(title: "Top \(layout.rows)") { _ in "of \(Format.count(LiveProcesses.shared.all.count)) processes" }
                Spacer()
                EditorialPicker(label: "Show", selection: $limit, options: [10, 25, 50, 100], title: { "\($0)" })
            }
            MonitorProcessRows(table: table, layout: layout, highlightCPU: mode == .cpu, lazy: false)
            MonitorProcessSelectionFooter(table: table, picked: table.picked, layout: layout, force: $force)
            NavRow(
                icon: "list.bullet.rectangle", title: "All processes", subtitle: "search and sort every process",
                liveValue: { _ in Format.count(LiveProcesses.shared.all.count) }, liveSample: "0,000", route: .monitor(.processList)
            )
        }
    }
}

// MARK: - All processes

struct MonitorProcessListScreen: View {
    let userFilter: String?
    @StateObject private var table: MonitorProcessTable
    @State private var force = false

    init(userFilter: String?) {
        self.userFilter = userFilter
        _table = StateObject(wrappedValue: MonitorProcessTable(sort: .cpu, userFilter: userFilter))
    }

    /// How many processes are running, for under the title; nothing while the list is frozen.
    private var running: LiveValue<String>? {
        guard !table.isFrozen else { return nil }
        let list = table
        return { _ in "Live list · \(Format.count(list.totals.running)) running" }
    }

    var body: some View {
        // The slots hold the table itself, not this view.
        let list = table
        ScreenScaffold(
            userFilter.map { "Processes · \($0)" } ?? "Processes",
            subtitle: table.isFrozen ? "Frozen snapshot · live updates paused for this list" : nil
        ) {
            TileGrid {
                LiveStatTile(
                    label: "Shown", icon: "list.bullet",
                    value: { _ in Format.count(list.totals.shown) }, detail: { _ in "of \(Format.count(list.totals.base))" }
                )
                LiveStatTile(label: "CPU total", tint: Theme.accent, value: { _ in MonitorFmt.psCPU(list.totals.cpu) })
                LiveStatTile(label: "Memory total", tint: Theme.info, value: { _ in Format.bytes(list.totals.memory) })
                LiveStatTile(label: "Users", value: { _ in "\(list.totals.users)" })
            }
            HStack(spacing: 12) {
                SearchField(text: $table.query, prompt: "Name, pid or user")
                EditorialPicker(label: "Sort", selection: $table.sort, options: MonitorProcessSort.allCases, title: { $0.rawValue })
                Button(table.isFrozen ? "Go Live" : "Freeze") {
                    if table.isFrozen { table.goLive() } else { table.freeze() }
                }
                .buttonStyle(EditorialButtonStyle(kind: .secondary))
                Button("Refresh") { Task { await table.refreshNow() } }
                    .buttonStyle(EditorialButtonStyle(kind: .ghost))
            }
            MonitorListRows(table: table, layout: table.layout, query: table.query, force: $force)
        }
        .liveSubtitle(running)
        .task { await SystemMonitor.shared.refreshProcesses() }
    }
}

/// The table of the all-processes screen, or what stands in for it.
private struct MonitorListRows: View {
    let table: MonitorProcessTable
    @ObservedObject var layout: MonitorProcessTable.Layout
    let query: String
    @Binding var force: Bool

    var body: some View {
        if layout.waiting {
            LoadingPanel(text: "Sampling processes…")
        } else if layout.rows == 0 {
            EmptyPanel(icon: "magnifyingglass", title: "No matching processes", message: "Nothing matches “\(query)”.", actionTitle: "Clear search") { table.query = "" }
        } else {
            MonitorProcessRows(table: table, layout: layout)
            MonitorProcessSelectionFooter(table: table, picked: table.picked, layout: layout, force: $force)
        }
    }
}

// MARK: - By user

struct MonitorProcessUsersScreen: View {
    @StateObject private var groups = MonitorUserGroups()

    /// The account at `rank` by memory.
    @MainActor
    private static func group(at rank: Int) -> LiveProcesses.UserGroup? {
        let groups = LiveProcesses.shared.groups()
        return rank < groups.count ? groups[rank] : nil
    }

    var body: some View {
        let names = groups.names
        let me = NSUserName()
        ScreenScaffold("Processes by User") {
            TileGrid {
                LiveStatTile(label: "Accounts", icon: "person.2", value: { _ in "\(LiveProcesses.shared.groups().count)" })
                LiveStatTile(label: "Yours", tint: Theme.accent, value: { _ in Format.count(LiveProcesses.shared.group(me)?.count ?? 0) }, detail: { _ in me })
                LiveStatTile(label: "root", tint: Theme.warning, value: { _ in Format.count(LiveProcesses.shared.group("root")?.count ?? 0) })
                LiveStatTile(
                    label: "System services",
                    value: { _ in Format.count(LiveProcesses.shared.groups().filter { $0.user.hasPrefix("_") }.reduce(0) { $0 + $1.count }) },
                    detail: { _ in "underscore accounts" }
                )
            }
            if names.isEmpty {
                LoadingPanel(text: "Sampling processes…")
            } else {
                Card("Memory by account") {
                    VStack(spacing: 8) {
                        ForEach(0..<min(12, names.count), id: \.self) { rank in
                            LiveBarRow(
                                label: { _ in Self.group(at: rank).map { "\($0.user) · \($0.count) proc" } ?? "" },
                                tint: { _ in Self.group(at: rank)?.user == me ? Theme.accent : Theme.info },
                                valueText: { _ in Self.group(at: rank).map { "\(Format.bytes($0.memory)) · \(MonitorFmt.psCPU($0.cpu))" } ?? "" },
                                fraction: { _ in
                                    guard let group = Self.group(at: rank), let first = Self.group(at: 0), first.memory > 0 else { return 0 }
                                    return Double(group.memory) / Double(first.memory)
                                }
                            )
                        }
                    }
                }
                VStack(spacing: 8) {
                    ForEach(names, id: \.self) { user in
                        NavRow(
                            icon: user == "root" ? "lock.shield" : "person", title: user,
                            liveSubtitle: { _ in
                                LiveProcesses.shared.group(user).map { "\($0.count) processes · \(MonitorFmt.psCPU($0.cpu)) CPU" } ?? ""
                            },
                            liveValue: { _ in LiveProcesses.shared.group(user).map { Format.bytes($0.memory) } ?? "" }, liveSample: "000.0 GB",
                            tint: user == me ? Theme.accent : Theme.muted, route: .monitor(.userProcesses(user))
                        )
                    }
                }
            }
        }
        .liveSubtitle { _ in
            "\(LiveProcesses.shared.groups().count) accounts own \(Format.count(LiveProcesses.shared.all.count)) processes"
        }
    }
}

// MARK: - Process detail

struct MonitorProcessDetailScreen: View {
    let pid: Int32
    @StateObject private var focus: MonitorProcessFocus
    // For the quit buttons and what they reported.
    @ObservedObject private var store = MonitorStore.shared
    @State private var permissionDenied = false
    /// The app's icon, fetched once: asking for it is slow.
    @State private var icon: NSImage?

    init(pid: Int32) {
        self.pid = pid
        _focus = StateObject(wrappedValue: MonitorProcessFocus(pid: pid))
    }

    @MainActor
    private static func sample(_ pid: Int32) -> ProcessSample? { LiveProcesses.shared.process(pid) }

    var body: some View {
        let pid = pid
        let shape = focus.shape
        ScreenScaffold(shape.name, subtitle: shape.alive ? "pid \(pid)\(shape.path.map { " · \($0)" } ?? "")" : "pid \(pid) · no longer running") {
            HStack(spacing: 14) {
                if let icon {
                    Image(nsImage: icon).resizable().frame(width: 48, height: 48)
                } else {
                    Image(systemName: "gearshape.2").font(.system(size: 30)).foregroundStyle(Theme.muted).frame(width: 48, height: 48)
                }
                VStack(alignment: .leading, spacing: 3) {
                    Text(shape.name).font(Type.display(22, weight: .semibold)).foregroundStyle(Theme.ink)
                    Text(shape.identifier).font(Type.mono(10)).foregroundStyle(Theme.muted).textSelection(.enabled)
                }
                Spacer()
                if !shape.alive { RiskBadge(text: "exited", tint: Theme.muted) }
                if monitorIsProtected(pid) { RiskBadge(text: "protected", tint: Theme.muted) }
            }
            TileGrid {
                LiveStatTile(
                    label: "CPU", icon: "cpu", tint: Theme.accent,
                    value: { _ in Self.sample(pid).map { MonitorFmt.psCPU($0.cpu) } ?? "—" },
                    detail: { "avg \(MonitorFmt.psCPU(MonitorFmt.average($0.store.processCPU[pid] ?? [])))" },
                    history: { $0.store.processCPU[pid] ?? [] }
                )
                LiveStatTile(
                    label: "Memory (RSS)", icon: "memorychip", tint: Theme.info,
                    value: { source in
                        Self.sample(pid).map { Format.bytes($0.memory) } ?? source.store.details[pid]?.residentBytes.map { Format.bytes($0) } ?? "—"
                    },
                    detail: { "peak \(MonitorFmt.bytes($0.store.processMemory[pid]?.max() ?? 0))" },
                    history: { $0.store.processMemory[pid] ?? [] }
                )
                LiveStatTile(
                    label: "Threads",
                    value: { $0.store.details[pid]?.threads.map { Format.count($0) } ?? "—" },
                    detail: { $0.store.details[pid]?.threads == nil ? "needs same-user access" : "" }
                )
                LiveStatTile(
                    label: "Running for",
                    value: { [start = shape.startDate] _ in start.map { Format.duration(Date().timeIntervalSince($0)) } ?? "—" },
                    detail: { [started = shape.startDate.map { Format.date($0) } ?? ""] _ in started }
                )
                StatTile(label: "User", value: shape.user ?? "—", detail: shape.uid.map { "uid \($0)" })
                LiveStatTile(label: "Virtual", value: { $0.store.details[pid]?.virtualBytes.map { Format.bytes($0) } ?? "—" })
            }
            Card("CPU · this process") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [.init(label: "CPU", color: { _ in Theme.accent }, values: { $0.store.processCPU[pid] ?? [] })],
                            liveMax: { max(100, ($0.store.processCPU[pid]?.max() ?? 0) * 1.1) },
                            capacity: MonitorStore.historyLength, format: { MonitorFmt.psCPU($0) }
                        ),
                        height: 140
                    )
                    LiveStatsLine(values: { $0.store.processCPU[pid] ?? [] }, format: { MonitorFmt.psCPU($0) })
                }
            }
            .liveCardNote(like: "120 samples") { "\($0.store.processCPU[pid]?.count ?? 0) samples" }
            Card("Memory · this process") {
                VStack(alignment: .leading, spacing: 8) {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [.init(label: "RSS", color: { _ in Theme.info }, values: { $0.store.processMemory[pid] ?? [] })],
                            capacity: MonitorStore.historyLength, format: { MonitorFmt.bytes($0) }
                        ),
                        height: 140
                    )
                    LiveStatsLine(values: { $0.store.processMemory[pid] ?? [] }, format: { MonitorFmt.bytes($0) })
                }
            }
            Card("Details") {
                VStack(alignment: .leading, spacing: 2) {
                    KeyValueRow(key: "PID", value: "\(pid)", mono: true)
                    KeyValueRow(key: "Executable", value: shape.path ?? "unavailable (owned by another user)", mono: true)
                    KeyValueRow(key: "Bundle", value: shape.bundlePath ?? "—", mono: true)
                    KeyValueRow(key: "Started", value: Format.date(shape.startDate))
                    KeyValueRow(key: "Nice", value: shape.nice.map { "\($0)" } ?? "—")
                    KeyValueRow(key: "Active app", value: shape.activity)
                    if let path = shape.path {
                        HStack {
                            Button("Reveal in Finder") { EngineActions.reveal(shape.bundlePath ?? path) }
                                .buttonStyle(EditorialButtonStyle(kind: .inline))
                            Button("Copy path") {
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(path, forType: .string)
                            }
                            .buttonStyle(EditorialButtonStyle(kind: .inline))
                        }
                        .padding(.top, 6)
                    }
                }
            }
            treeSection(shape)
            actions(shape)
            if let output = store.lastCommand, output.command.contains("kill") {
                MonitorCommandCard(output: output)
            }
        }
        .task(id: pid) {
            icon = NSRunningApplication(processIdentifier: pid)?.icon
            while !Task.isCancelled {
                await store.refreshDetails(pid)
                await store.loadParents()
                try? await Task.sleep(nanoseconds: 2_000_000_000)
            }
        }
    }

    @ViewBuilder
    private func treeSection(_ shape: MonitorProcessFocus.Shape) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            SectionHeader(title: "Process tree", detail: "\(shape.childCount) children")
            if let parent = shape.parent {
                NavRow(
                    icon: "arrow.up.circle", title: "Parent: \(shape.parentName ?? "pid \(parent)")", subtitle: "pid \(parent)",
                    liveValue: { _ in Self.sample(parent).map { Format.bytes($0.memory) } ?? "" }, liveSample: "000.0 GB",
                    tint: Theme.muted, route: .monitor(.processDetail(Int(parent)))
                )
            }
            ForEach(Array(zip(shape.children, shape.childNames)), id: \.0) { child, name in
                NavRow(
                    icon: "arrow.turn.down.right", title: name,
                    liveSubtitle: { _ in "pid \(child)\(Self.sample(child).map { " · \(MonitorFmt.psCPU($0.cpu)) CPU" } ?? "")" },
                    liveValue: { _ in Self.sample(child).map { Format.bytes($0.memory) } ?? "" }, liveSample: "000.0 GB",
                    tint: Theme.info, route: .monitor(.processDetail(Int(child)))
                )
            }
            if shape.childCount > shape.children.count {
                Text("+\(shape.childCount - shape.children.count) more children").font(Type.text(11)).foregroundStyle(Theme.muted)
            }
        }
    }

    @ViewBuilder
    private func actions(_ shape: MonitorProcessFocus.Shape) -> some View {
        let name = shape.name
        Card("Actions") {
            VStack(alignment: .leading, spacing: 10) {
                if monitorIsProtected(pid) {
                    Text(pid == getpid() ? "This is MacLean itself — use Quit from the menu instead." : "pid \(pid) is a core system process and cannot be signalled.")
                        .font(Type.text(12)).foregroundStyle(Theme.muted)
                } else if !shape.alive {
                    Text("The process has exited.").font(Type.text(12)).foregroundStyle(Theme.muted)
                } else {
                    HStack(spacing: 10) {
                        ConfirmButton(title: "Quit", message: "Send SIGTERM to \(name) (pid \(pid)) asking it to exit cleanly.", kind: .secondary, disabled: store.actionBusy) {
                            run(force: false, name: name)
                        }
                        ConfirmButton(title: "Force Quit", message: "Send SIGKILL to \(name) (pid \(pid)). It stops immediately and unsaved work is lost.", kind: .destructive, disabled: store.actionBusy) {
                            run(force: true, name: name)
                        }
                        if store.actionBusy { ProgressView().controlSize(.small) }
                    }
                    if permissionDenied || (shape.user ?? NSUserName()) != NSUserName() {
                        Text("Owned by \(shape.user ?? "another user"). Quitting needs administrator rights.")
                            .font(Type.text(11)).foregroundStyle(Theme.warning)
                        HStack(spacing: 10) {
                            ConfirmButton(title: "Quit as Administrator", message: "macOS asks for your password once per session, then runs: kill -15 \(pid)", kind: .secondary, disabled: store.actionBusy) {
                                Task { await store.adminSignal(pid, force: false, name: name) }
                            }
                            ConfirmButton(title: "Force Quit as Administrator", message: "macOS asks for your password once per session, then runs: kill -9 \(pid). Killing system daemons can destabilise macOS until they relaunch.", kind: .destructive, disabled: store.actionBusy) {
                                Task { await store.adminSignal(pid, force: true, name: name) }
                            }
                        }
                        MonitorCopyCommand(command: "sudo kill -15 \(pid)")
                    }
                    if !store.lastFailures.isEmpty {
                        FailureList(failures: store.lastFailures)
                    }
                }
            }
        }
    }

    private func run(force: Bool, name: String) {
        Task {
            let memory = SystemMonitor.shared.cachedProcesses.first { $0.pid == pid }?.memory ?? 0
            await store.signal([pid], force: force, names: [pid: name], memory: [pid: memory])
            permissionDenied = store.lastFailures.contains { $0.reason.contains("Permission") }
            await store.refreshDetails(pid)
        }
    }
}
