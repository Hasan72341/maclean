import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Startup list

enum PerformanceStartupSort: String, CaseIterable, Hashable {
    case name = "Name"
    case location = "Location"
    case status = "Status"
}

struct PerformanceStartupListScreen: View {
    @ObservedObject private var settings = SettingsStore.shared
    let filter: PerformanceStartupFilter
    @ObservedObject private var store = PerformanceStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var query = ""
    @State private var sort: PerformanceStartupSort = .location
    @State private var selected: Set<String> = []
    @State private var failures: [(path: String, reason: String)] = []

    private var items: [StartupItem] {
        var list = store.items(filter)
        if !query.isEmpty {
            list = list.filter { $0.label.localizedCaseInsensitiveContains(query) || $0.program.localizedCaseInsensitiveContains(query) || $0.path.localizedCaseInsensitiveContains(query) }
        }
        switch sort {
        case .name: return list.sorted { $0.label.localizedCaseInsensitiveCompare($1.label) == .orderedAscending }
        case .location: return list.sorted { ($0.path as NSString).deletingLastPathComponent == ($1.path as NSString).deletingLastPathComponent ? $0.label < $1.label : $0.path < $1.path }
        case .status: return list.sorted { rank($0) > rank($1) }
        }
    }

    private func rank(_ item: StartupItem) -> Int {
        (item.broken ? 4 : 0) + ((store.launchStatus[item.label]?.pid ?? 0) > 0 ? 2 : 0) + (store.launchStatus[item.label] != nil ? 1 : 0)
    }

    private var groups: [(String, [StartupItem])] {
        let list = items
        let dirs = list.map { ($0.path as NSString).deletingLastPathComponent }
        var seen: [String] = []
        for dir in dirs where !seen.contains(dir) { seen.append(dir) }
        return seen.map { dir in (dir, list.filter { ($0.path as NSString).deletingLastPathComponent == dir }) }
    }

    var body: some View {
        let all = store.items(filter)
        ScreenScaffold(filter.title, subtitle: filter.subtitle) {
            RefreshLine(state: store.startupState) { Task { await store.loadStartup() } }
        } content: {
            TileGrid {
                StatTile(label: "Items", value: Format.count(all.count), icon: filter.icon)
                StatTile(label: "Running", value: Format.count(all.filter { (store.launchStatus[$0.label]?.pid ?? 0) > 0 }.count),
                         tint: Theme.success, icon: "play.circle")
                StatTile(label: "Ready", value: Format.count(all.filter { store.launchStatus[$0.label] != nil }.count),
                         detail: "start when needed", icon: "checkmark.circle")
                StatTile(label: "Broken", value: Format.count(all.filter(\.broken).count), detail: "program missing",
                         tint: all.contains(where: \.broken) ? Theme.warning : Theme.success, icon: "exclamationmark.triangle")
                StatTile(label: "Need admin", value: Format.count(all.filter { !store.isUserDomain($0) }.count),
                         detail: "system-wide locations", icon: "lock")
            }

            if filter == .all {
                WrapRow(spacing: 8, lineSpacing: 8) {
                    ForEach([PerformanceStartupFilter.userAgents, .globalAgents, .daemons, .running, .broken], id: \.self) { f in
                        Button("\(f.title) (\(store.items(f).count))") { nav.push(.performance(PerformanceStartupFilter.route(f))) }
                            .buttonStyle(EditorialButtonStyle(kind: .secondary))
                    }
                    Button("By App") { nav.push(.apps(.loginItems)) }
                        .buttonStyle(EditorialButtonStyle(kind: .secondary))
                }
            }

            HStack {
                SearchField(text: $query, prompt: "Filter by name")
                Picker("Sort", selection: $sort) {
                    ForEach(PerformanceStartupSort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .flexibleWidth(240)
                Spacer()
                Text("\(Format.count(items.count)) shown").font(Type.number(10)).foregroundStyle(Theme.faint)
            }

            FailureList(failures: failures)

            switch store.startupState {
            case .loading where store.startupItems.isEmpty, .idle:
                LoadingPanel(text: "Reading startup items…")
            case .failed(let message):
                ErrorPanel(message: message) { Task { await store.loadStartup() } }
            default:
                if items.isEmpty {
                    EmptyPanel(icon: "checkmark.seal", title: query.isEmpty ? "Nothing here" : "No matches",
                               message: query.isEmpty ? "Nothing of this kind was found on this Mac." : "Try a different filter.")
                } else {
                    ForEach(groups, id: \.0) { group in
                        Card(Self.place(group.0), trailing: "\(group.1.count) items") {
                            VStack(spacing: 0) {
                                ForEach(group.1, id: \.path) { item in row(item) }
                            }
                        }
                    }
                }
            }

            if !selected.isEmpty || !items.isEmpty {
                let chosen = store.startupItems.filter { selected.contains($0.path) }
                SelectionBar(selectedCount: chosen.count, totalCount: items.count,
                             selectedBytes: chosen.reduce(0) { $0 + PerformanceStartupListScreen.size($1.path) },
                             actionTitle: "Remove Selected",
                             confirmMessage: "Selected items stop and their files \(settings.removal.done). System items (\(chosen.filter { !store.isUserDomain($0) }.count)) need your administrator password.",
                             busy: store.busy,
                             onSelectAll: { selected = Set(items.map(\.path)) },
                             onSelectNone: { selected = [] }) {
                    Task {
                        let summary = await store.remove(chosen)
                        failures = summary.failures
                        selected = []
                    }
                }
            }
        }
        .onAppear { store.loadStartupIfNeeded() }
    }

    /// Who a startup folder is for, in place of its path.
    static func place(_ folder: String) -> String {
        if folder.hasSuffix("/LaunchDaemons") { return "System services" }
        guard folder.hasSuffix("/LaunchAgents") else { return Format.abbreviated(folder) }
        return folder.hasPrefix("/Library") ? "For all users" : "For you"
    }

    static func size(_ path: String) -> Int64 {
        (try? FileManager.default.attributesOfItem(atPath: path)[.size] as? NSNumber)?.int64Value ?? 0
    }

    private func row(_ item: StartupItem) -> some View {
        let status = store.launchStatus[item.label]
        let running = (status?.pid ?? 0) > 0
        let badge: String? = item.broken ? "broken" : running ? "running" : status != nil ? "ready" : nil
        let tint: Color = item.broken ? Theme.warning : running ? Theme.success : Theme.info
        return CheckRow(
            isOn: Binding(get: { selected.contains(item.path) }, set: { on in
                if on { selected.insert(item.path) } else { selected.remove(item.path) }
            }),
            title: item.label,
            subtitle: "\(item.scope) · \(item.program.isEmpty ? Format.abbreviated(item.path) : Format.abbreviated(item.program))",
            value: nil,
            badge: badge,
            badgeTint: tint,
            onOpen: { nav.push(.performance(.startupItemDetail(item.path))) },
            onReveal: { EngineActions.reveal(item.path) }
        )
    }
}

// MARK: - Startup item detail

struct PerformanceStartupDetailScreen: View {
    @ObservedObject private var settings = SettingsStore.shared
    let path: String
    @ObservedObject private var store = PerformanceStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var working = false
    @State private var failures: [(path: String, reason: String)] = []

    var body: some View {
        let item = store.item(path: path)
        let info = store.plistInfo[path]
        let label = info?.label ?? item?.label ?? URL(fileURLWithPath: path).deletingPathExtension().lastPathComponent
        let status = store.launchStatus[label]
        let dump = store.serviceDump[path] ?? ""
        let loaded = status != nil || !dump.isEmpty
        let exists = FileManager.default.fileExists(atPath: path)
        ScreenScaffold(label, subtitle: Format.abbreviated(path)) {
            Button("Reveal") { EngineActions.reveal(path) }.buttonStyle(EditorialButtonStyle(kind: .secondary)).disabled(!exists)
            Button("Reload") { Task { await store.loadPlist(path: path) } }.buttonStyle(EditorialButtonStyle(kind: .ghost))
        } content: {
            TileGrid {
                StatTile(label: "State", value: !exists ? "Removed" : (status?.pid ?? 0) > 0 ? "Running" : loaded ? "Ready" : "Off",
                         tint: (status?.pid ?? 0) > 0 ? Theme.success : loaded ? Theme.info : Theme.muted, icon: "power")
                StatTile(label: "Starts at login", value: info?.runAtLoad.map { $0 ? "Yes" : "No" } ?? "—", icon: "bolt")
                StatTile(label: "Program", value: item?.broken == true ? "Missing" : "Present",
                         tint: item?.broken == true ? Theme.warning : Theme.success, icon: "terminal")
            }

            if info == nil {
                LoadingPanel(text: "Reading…")
            }

            Card("Details", trailing: item.map { $0.scope }) {
                KeyValueRow(key: "Opens", value: Format.abbreviated(info?.program.isEmpty == false ? info!.program : (item?.program ?? "—")), mono: true)
                if let interval = info?.startInterval { KeyValueRow(key: "Runs every", value: Format.duration(TimeInterval(interval))) }
                KeyValueRow(key: "Changed", value: Format.date(info?.modified))
                KeyValueRow(key: "Needs your password", value: item?.requiresRoot == true ? "Yes" : "No")
            }

            Card("Actions") {
                HStack(spacing: 10) {
                    if let item {
                        if loaded {
                            ConfirmButton(title: "Turn Off", message: "Stops it for now. It may start again when you next log in.", kind: .secondary, disabled: working || !exists) {
                                act { await store.disable(item) }
                            }
                        } else {
                            Button("Turn On") { act { await store.enable(item) } }
                                .buttonStyle(EditorialButtonStyle(kind: .secondary)).disabled(working || !exists)
                        }
                        ConfirmButton(title: "Remove", message: store.isUserDomain(item)
                                      ? "It stops, and \(URL(fileURLWithPath: path).lastPathComponent) \(settings.removal.verbSingular)."
                                      : "It stops for every user of this Mac, and its file \(settings.removal.verbSingular). Needs your administrator password.",
                                      kind: .destructive, disabled: working || !exists) {
                            working = true
                            Task {
                                let summary = await store.remove([item])
                                failures = summary.failures
                                working = false
                                if summary.failures.isEmpty { nav.pop() }
                            }
                        }
                    }
                    if let program = info?.program, program.hasPrefix("/"), FileManager.default.fileExists(atPath: program) {
                        Button("Reveal program") { EngineActions.reveal(program) }.buttonStyle(EditorialButtonStyle(kind: .ghost))
                    }
                    Spacer()
                    if working { ProgressView().controlSize(.small) }
                }
            }

            FailureList(failures: failures)

        }
        .task {
            store.loadStartupIfNeeded()
            await store.loadPlist(path: path)
        }
    }

    private func act(_ work: @escaping @MainActor () async -> ProcessResult) {
        working = true
        Task {
            _ = await work()
            working = false
        }
    }
}

// MARK: - Login items

struct PerformanceLoginItemsScreen: View {
    @ObservedObject private var store = PerformanceStore.shared
    @State private var selected: Set<String> = []
    @State private var query = ""

    private var items: [PerformanceLoginItem] {
        query.isEmpty ? store.loginItems : store.loginItems.filter { $0.name.localizedCaseInsensitiveContains(query) || $0.path.localizedCaseInsensitiveContains(query) }
    }

    var body: some View {
        ScreenScaffold("Login Items", subtitle: "Apps and helpers that open automatically when you log in") {
            RefreshLine(state: store.loginState) { Task { await store.loadLoginItems() } }
        } content: {
            TileGrid {
                StatTile(label: "Login items", value: Format.count(store.loginItems.count), icon: "person.crop.square")
                StatTile(label: "Hidden", value: Format.count(store.loginItems.filter(\.hidden).count), detail: "launch hidden", icon: "eye.slash")
                StatTile(label: "Missing", value: Format.count(store.loginItems.filter { !$0.exists }.count),
                         detail: "target not found", icon: "questionmark.folder")
                StatTile(label: "Bundled bytes", value: Format.bytes(store.loginItems.reduce(Int64(0)) { $0 + $1.bytes }),
                         detail: "of item targets", icon: "internaldrive")
            }

            Card {
                HStack(spacing: 10) {
                    Image(systemName: "info.circle").foregroundStyle(Theme.info)
                    Text("Background items that apps register themselves are in System Settings.")
                        .font(Type.text(11)).foregroundStyle(Theme.muted)
                    Spacer()
                    Button("Open Login Items Settings") {
                        SystemPane.loginItems.open()
                    }
                    .buttonStyle(EditorialButtonStyle(kind: .secondary))
                }
            }

            SearchField(text: $query, prompt: "Filter login items")
            FailureList(failures: store.lastFailures)

            switch store.loginState {
            case .idle, .loading:
                LoadingPanel(text: "Asking System Events…", detail: "macOS may ask you to allow MacLean to control System Events.")
            case .failed(let message):
                ErrorPanel(message: "System Events refused: \(message). Allow MacLean under System Settings › Privacy & Security › Automation.") {
                    Task { await store.loadLoginItems() }
                }
            case .loaded:
                if items.isEmpty {
                    EmptyPanel(icon: "checkmark.seal", title: "No login items", message: "Nothing opens automatically at login.")
                } else {
                    Card(nil) {
                        VStack(spacing: 0) {
                            ForEach(items) { item in
                                CheckRow(isOn: Binding(get: { selected.contains(item.id) }, set: { on in
                                    if on { selected.insert(item.id) } else { selected.remove(item.id) }
                                }), title: item.name, subtitle: item.path.isEmpty ? "path unavailable" : Format.abbreviated(item.path),
                                         value: item.exists ? Format.bytes(item.bytes) : nil,
                                         badge: item.hidden ? "hidden" : (!item.exists ? "missing" : nil),
                                         badgeTint: item.hidden ? Theme.info : Theme.warning,
                                         deletes: false,
                                         onReveal: item.path.isEmpty ? nil : { EngineActions.reveal(item.path) })
                            }
                        }
                    }
                }
            }

            if !store.loginItems.isEmpty {
                let chosen = store.loginItems.filter { selected.contains($0.id) }
                SelectionBar(selectedCount: chosen.count, totalCount: items.count, selectedBytes: 0,
                             actionTitle: "Remove from Login Items",
                             confirmMessage: "Removes them from your login items. The apps stay installed.",
                             busy: store.busy,
                             onSelectAll: { selected = Set(items.map(\.id)) },
                             onSelectNone: { selected = [] }) {
                    Task {
                        await store.removeLoginItems(chosen)
                        selected = []
                    }
                }
            }
        }
        .onAppear { store.loadLoginIfNeeded() }
    }
}

