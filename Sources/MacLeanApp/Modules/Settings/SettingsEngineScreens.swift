import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Engine

struct SettingsEngineScreen: View {
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        let info = store.engineInfo
        ScreenScaffold("Engine", subtitle: "Version and bundled rule sets") {
            RefreshLine(state: store.engineState) { Task { await store.loadEngine() } }
        } content: {
            TileGrid {
                StatTile(label: "CLI", value: info.cliPath == nil ? "Missing" : "Found", detail: info.cliVersion.isEmpty ? nil : info.cliVersion, tint: info.cliPath == nil ? Theme.warning : Theme.success, icon: "terminal")
                StatTile(label: "Cleanup rules", value: Format.count(info.rulesCount), detail: "\(info.safeRules) safe · \(info.cautionRules) caution", icon: "list.bullet.rectangle")
                StatTile(label: "YARA rule files", value: Format.count(info.yaraRuleFiles.count), detail: Format.bytes(info.yaraRuleBytes), icon: "shield.checkered")
                StatTile(label: "Need root", value: Format.count(info.rootRules), detail: "\(info.scanOnlyRules) scan-only", tint: Theme.warning, icon: "key")
            }

            if store.engineState.isLoading && info.rulesCount == 0 {
                LoadingPanel(text: "Inspecting engine…")
            } else if case .failed(let message) = store.engineState {
                ErrorPanel(message: message) { Task { await store.loadEngine() } }
            }

            Card("Command-line tool") {
                VStack(spacing: 0) {
                    KeyValueRow(key: "Path", value: info.cliPath.map(Format.abbreviated) ?? "not found", mono: true)
                    KeyValueRow(key: "maclean version", value: info.cliVersion.isEmpty ? "—" : info.cliVersion, mono: true)
                    KeyValueRow(key: "Exit status", value: info.cliStatus.map { "\($0)" } ?? "—", mono: true)
                    if !info.cliStderr.isEmpty {
                        KeyValueRow(key: "stderr", value: info.cliStderr, mono: true)
                    }
                    KeyValueRow(key: "/usr/local/bin link", value: store.cliLink.exists ? (store.cliLink.destination.map(Format.abbreviated) ?? "present (not a link)") : "not installed", mono: true)
                }
                HStack {
                    if let path = info.cliPath {
                        Button("Reveal") { EngineActions.reveal(path) }
                    }
                    Spacer()
                }
                .padding(.top, 8)
            }

            Card("Rules by category") {
                VStack(spacing: 6) {
                    ForEach(info.rulesByCategory, id: \.0) { item in
                        BarRow(label: item.0, value: Double(item.1), total: Double(max(1, info.rulesByCategory.first?.1 ?? 1)), valueText: Format.count(item.1)) {
                            Navigator.shared.push(.settings(.rules))
                        }
                    }
                }
            }

            Card("Threat intelligence") {
                VStack(spacing: 0) {
                    KeyValueRow(key: "Corpus URL", value: info.corpusURL, mono: true)
                    KeyValueRow(key: "YARA directory", value: info.yaraDirectory.map(Format.abbreviated) ?? "not found", mono: true)
                    KeyValueRow(key: "Resources", value: info.resourcesDirectory.map(Format.abbreviated) ?? "—", mono: true)
                    ForEach(info.bundledBinaries, id: \.0) { item in
                        KeyValueRow(key: "bin/\(item.0)", value: Format.bytes(item.1), mono: true)
                    }
                }
                HStack(spacing: 10) {
                    Button("Copy corpus URL") { SettingsStore.copy(info.corpusURL) }
                    if let dir = info.yaraDirectory {
                        Button("Reveal rules") { EngineActions.reveal(dir) }
                    }
                    Spacer()
                }
                .padding(.top, 8)
            }

            VStack(spacing: 8) {
                NavRow(icon: "list.bullet.rectangle", title: "Cleanup Rules", value: Format.count(info.rulesCount), route: .settings(.rules))
                NavRow(icon: "shield.checkered", title: "YARA Rules", value: Format.count(info.yaraRuleFiles.count), route: .settings(.yaraRules))
                NavRow(icon: "terminal", title: "Install Command-Line Tool", value: store.cliLink.exists ? "Installed" : "Not linked", route: .settings(.cliInstall))
                NavRow(icon: "stethoscope", title: "Diagnostics", route: .settings(.diagnostics))
            }
        }
        .onAppear { store.loadEngineIfNeeded() }
    }
}

// MARK: - Rules

enum SettingsRuleText {
    static func location(_ location: Location) -> String {
        switch location {
        case .home(let sub): return "~/" + sub
        case .homeEach(let subs): return subs.map { "~/" + $0 }.joined(separator: ", ")
        case .absolute(let path): return path
        case .volumeTrashes: return "/Volumes/*/.Trashes"
        case .containerCaches: return "~/Library/Containers/*/Data/Library/Caches"
        case .containerSubpath(let sub): return "~/Library/Containers/*/Data/" + sub
        case .tool(let id): return "\(id)'s own cleanup"
        }
    }

    static func mode(_ mode: RuleMode) -> String {
        switch mode {
        case .contents: return "Contents of folder"
        case .whole: return "Whole item"
        case .largeFiles(let days): return days.map { "Large files older than \($0) days" } ?? "Large files"
        }
    }

    static func resolvedPath(_ location: Location) -> String? {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        switch location {
        case .home(let sub): return home + "/" + sub
        // The folder the places share, when they share one.
        case .homeEach(let subs):
            let folders = Set(subs.map { ($0 as NSString).deletingLastPathComponent })
            return folders.count == 1 ? home + "/" + folders.first! : home
        case .absolute(let path): return path
        case .containerCaches, .containerSubpath: return home + "/Library/Containers"
        case .volumeTrashes: return "/Volumes"
        case .tool: return nil
        }
    }
}

struct SettingsRulesScreen: View {
    @ObservedObject private var rules = RuleLab.shared
    @State private var query = ""
    @State private var category = "All"
    @State private var risk = "All"

    var body: some View {
        let all = EngineRules.all
        let categories = ["All"] + Array(Set(all.map { $0.category.title })).sorted()
        let list = all.filter { rule in
            (category == "All" || rule.category.title == category)
                && (risk == "All" || rule.risk.rawValue == risk.lowercased() || (risk == "Root" && rule.requiresRoot))
                && (query.isEmpty || rule.title.localizedCaseInsensitiveContains(query) || rule.id.localizedCaseInsensitiveContains(query) || SettingsRuleText.location(rule.location).localizedCaseInsensitiveContains(query))
        }
        ScreenScaffold("Cleanup Rules", subtitle: "Locations the cleaner is allowed to scan and clean") {
            TileGrid {
                StatTile(label: "Shown", value: Format.count(list.count), detail: "of \(Format.count(all.count))", icon: "list.bullet")
                StatTile(label: "Safe", value: Format.count(list.filter { $0.risk == .safe }.count), tint: Theme.success, icon: "checkmark.shield")
                StatTile(label: "Caution", value: Format.count(list.filter { $0.risk == .caution }.count), tint: Theme.warning, icon: "exclamationmark.triangle")
                StatTile(label: "Auto-selected", value: Format.count(list.filter(\.autoselect).count), icon: "checkmark.square")
                StatTile(label: "Need root", value: Format.count(list.filter(\.requiresRoot).count), icon: "key")
            }
            HStack(spacing: 12) {
                SearchField(text: $query, prompt: "Search rules or paths")
                EditorialPicker(label: "Category", selection: $category, options: categories) { $0 }
                EditorialPicker(label: "Risk", selection: $risk, options: ["All", "Safe", "Caution", "Root"]) { $0 }
            }
            if list.isEmpty {
                EmptyPanel(icon: "magnifyingglass", title: "No rules match", actionTitle: "Reset") { query = ""; category = "All"; risk = "All" }
            } else {
                LazyVStack(spacing: 8) {
                    ForEach(list) { rule in
                        NavRow(icon: rule.risk == .caution ? "exclamationmark.triangle" : "checkmark.shield",
                               title: rule.title,
                               subtitle: "\(rule.category.title) · \(SettingsRuleText.location(rule.location))",
                               value: rule.requiresRoot ? "root" : (rule.scanOnly ? "scan only" : nil),
                               tint: rule.risk == .caution ? Theme.warning : Theme.success,
                               route: .settings(.ruleDetail(rule.id)))
                    }
                }
            }
        }
    }
}

struct SettingsRuleDetailScreen: View {
    @ObservedObject private var rules = RuleLab.shared
    let ruleID: String
    @State private var size: SizeInfo?
    @State private var measuring = false

    var body: some View {
        let rule = EngineRules.all.first { $0.id == ruleID }
        ScreenScaffold(rule?.title ?? ruleID, subtitle: rule.map { $0.category.title }) {
            if let rule {
                let path = SettingsRuleText.resolvedPath(rule.location)
                TileGrid {
                    StatTile(label: "Risk", value: rule.risk.rawValue.capitalized, tint: rule.risk == .caution ? Theme.warning : Theme.success, icon: "shield")
                    StatTile(label: "Current size", value: measuring ? "…" : (size.map { Format.bytes($0.bytes) } ?? "—"), detail: size.map { "\(Format.count($0.files)) files" }, icon: "internaldrive")
                    StatTile(label: "Auto-select", value: rule.autoselect ? "Yes" : "No", icon: "checkmark.square")
                    StatTile(label: "Root", value: rule.requiresRoot ? "Required" : "No", tint: rule.requiresRoot ? Theme.warning : Theme.ink, icon: "key")
                }
                Card("Definition") {
                    VStack(spacing: 0) {
                        KeyValueRow(key: "Identifier", value: rule.id, mono: true)
                        KeyValueRow(key: "Category", value: rule.category.title)
                        KeyValueRow(key: "Location", value: SettingsRuleText.location(rule.location), mono: true)
                        KeyValueRow(key: "Mode", value: SettingsRuleText.mode(rule.mode))
                        KeyValueRow(key: "Scan only", value: rule.scanOnly ? "Yes — reported, never removed" : "No")
                        KeyValueRow(key: "Excludes", value: rule.excludes.isEmpty ? "—" : rule.excludes.joined(separator: ", "), mono: true)
                        KeyValueRow(key: "Measured", value: size?.modified.map { "modified \(Format.relative($0))" } ?? "—")
                    }
                }
                HStack(spacing: 10) {
                    if let path, FileManager.default.fileExists(atPath: path) {
                        Button("Reveal in Finder") { EngineActions.reveal(path) }
                        Button("Measure") { Task { await measure(path, force: true) } }.disabled(measuring)
                    } else {
                        Text("Location not present on this Mac").font(Type.text(12)).foregroundStyle(Theme.muted)
                    }
                    Spacer()
                    Button("Clean in Cleanup") { Navigator.shared.go(.cleanup) }.buttonStyle(EditorialButtonStyle(kind: .primary))
                }
            } else {
                EmptyPanel(icon: "questionmark", title: "Rule not found")
            }
        }
        .task {
            if let rule, let path = SettingsRuleText.resolvedPath(rule.location), FileManager.default.fileExists(atPath: path) {
                await measure(path)
            }
        }
    }

    private func measure(_ path: String, force: Bool = false) async {
        measuring = true
        size = await SettingsStore.shared.measureCached(URL(fileURLWithPath: path), ttl: 60, force: force)
        measuring = false
    }
}

// MARK: - YARA rules

struct SettingsYaraRulesScreen: View {
    @ObservedObject private var store = SettingsStore.shared
    @State private var query = ""

    var body: some View {
        let files = store.engineInfo.yaraRuleFiles
        let list = query.isEmpty ? files : files.filter { ($0 as NSString).lastPathComponent.localizedCaseInsensitiveContains(query) }
        ScreenScaffold("YARA Rules", subtitle: store.engineInfo.yaraDirectory.map(Format.abbreviated) ?? "Bundled signature-base rules") {
            RefreshLine(state: store.engineState) { Task { await store.loadEngine() } }
        } content: {
            TileGrid {
                StatTile(label: "Rule files", value: Format.count(files.count), icon: "doc.text")
                StatTile(label: "Total size", value: Format.bytes(store.engineInfo.yaraRuleBytes), icon: "internaldrive")
                StatTile(label: "Shown", value: Format.count(list.count), icon: "line.3.horizontal.decrease")
            }
            HStack(spacing: 10) {
                SearchField(text: $query, prompt: "Filter rule files")
                if let dir = store.engineInfo.yaraDirectory {
                    Button("Reveal folder") { EngineActions.reveal(dir) }
                }
                Button("Scan with these") { Navigator.shared.go(.protection) }.buttonStyle(EditorialButtonStyle(kind: .primary))
            }
            if store.engineState.isLoading && files.isEmpty {
                LoadingPanel(text: "Locating rule files…")
            } else if files.isEmpty {
                EmptyPanel(icon: "shield.slash", title: "No bundled YARA rules found", message: "The rules directory was not located in the app resources.")
            } else {
                VStack(spacing: 6) {
                    ForEach(list, id: \.self) { path in
                        HStack(spacing: 10) {
                            Image(systemName: "doc.text").foregroundStyle(Theme.accent)
                            Text((path as NSString).lastPathComponent).font(Type.mono(12)).foregroundStyle(Theme.ink)
                            Spacer()
                            Button("Open") { EngineActions.open(path) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                            Button("Reveal") { EngineActions.reveal(path) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                        }
                        .padding(.horizontal, 12).padding(.vertical, 7)
                        .background(RoundedRectangle(cornerRadius: 8).fill(Theme.canvas))
                        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Theme.line))
                    }
                }
            }
        }
        .onAppear { store.loadEngineIfNeeded() }
    }
}

// MARK: - CLI install

struct SettingsCLIInstallScreen: View {
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        let status = store.shellStatus
        let ready = status?.onPathIsCurrent == true
        let ourLinks = status?.links.filter(\.ours) ?? []
        ScreenScaffold("Command-Line Tool", subtitle: "Use maclean from Terminal: the same engine the app runs") {
            RefreshLine(state: store.engineState) {
                Task {
                    await store.loadEngine()
                    await store.loadShellStatus()
                    await store.loadCLIHistory()
                }
            }
        } content: {
            let unread = status == nil ? (store.shellStatusError == nil ? "…" : "—") : nil
            TileGrid {
                StatTile(label: "In Terminal", value: unread ?? (ready ? "Ready" : (status?.onPath == nil ? "Not set up" : "Other copy")),
                         detail: status?.onPath.map(Format.abbreviated) ?? (store.shellStatusError == nil ? "type maclean in a new window" : "could not check"),
                         tint: ready ? Theme.success : Theme.warning, icon: "terminal")
                StatTile(label: "Tab completion", value: unread ?? (status?.completionInstalled == true ? "On" : "Off"),
                         detail: status.map { "\($0.shell) · \(Format.abbreviated($0.completionFile))" },
                         tint: status?.completionInstalled == true ? Theme.success : Theme.ink, icon: "keyboard")
                StatTile(label: "Version", value: store.engineInfo.cliVersion.isEmpty ? "—" : store.engineInfo.cliVersion,
                         detail: store.engineInfo.cliPath.map(Format.abbreviated), icon: "shippingbox")
            }

            if let command = store.installCommand() {
                Card("maclean on your PATH", trailing: ready ? "ready" : nil) {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(pathText(status))
                            .font(Type.text(12)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                        ForEach(status?.links ?? [], id: \.path) { link in
                            HStack(spacing: 8) {
                                Image(systemName: link.current ? "checkmark.circle.fill" : "link").foregroundStyle(link.current ? Theme.success : Theme.muted)
                                Text("\(Format.abbreviated(link.path)) → \(Format.abbreviated(link.target))")
                                    .font(Type.mono(11)).foregroundStyle(Theme.ink).lineLimit(1).truncationMode(.middle)
                                if !link.ours { RiskBadge(text: "NOT MACLEAN'S", tint: Theme.warning) }
                            }
                        }
                        HStack(spacing: 10) {
                            if !ready {
                                ConfirmButton(
                                    title: ourLinks.isEmpty ? "Add to PATH" : "Repair Link",
                                    message: "Links \(SettingsStore.linkPath) to this app's maclean, with mc as a short alias.\(SettingsStore.canWrite("/usr/local/bin") ? "" : " Needs Touch ID or your password.")",
                                    kind: .primary,
                                    disabled: store.cliInstallBusy
                                ) { Task { await store.installCLI() } }
                            }
                            if !ourLinks.isEmpty {
                                ConfirmButton(
                                    title: "Remove Link",
                                    message: "Removes \(ourLinks.map { Format.abbreviated($0.path) }.joined(separator: ", ")). The app is not affected.",
                                    kind: .destructive,
                                    disabled: store.cliInstallBusy
                                ) { Task { await store.uninstallCLI() } }
                            }
                            Button("Copy command") { SettingsStore.copy(command) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                            if store.cliInstallBusy { ProgressView().controlSize(.small) }
                        }
                    }
                }
            } else if store.engineState.isLoading {
                LoadingPanel(text: "Locating the maclean CLI…")
            } else {
                ErrorPanel(message: "The maclean engine was not found in the app. Build it with `scripts/build-rust.sh` or reinstall MacLean.") {
                    Task { await store.loadEngine() }
                }
            }

            if let error = store.shellStatusError {
                ErrorPanel(message: "Could not check what Terminal runs: \(error)",
                           solution: status == nil ? "PATH and tab completion can't be shown or changed until this works." : "Showing the last answer.") {
                    Task { await store.loadShellStatus() }
                }
            }

            if let status {
                Card("Tab completion", trailing: status.shell) {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(status.completionInstalled
                             ? "Tab completes maclean's commands. Set up in \(Format.abbreviated(status.completionFile))."
                             : "Adds a block to \(Format.abbreviated(status.completionFile)) so Tab completes maclean's commands in new \(status.shell) windows.")
                            .font(Type.text(12)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 10) {
                            if status.completionInstalled {
                                Button("Turn Off") { Task { await store.setCompletion(false) } }
                                    .buttonStyle(EditorialButtonStyle(kind: .secondary)).disabled(store.cliInstallBusy)
                            } else {
                                Button("Turn On") { Task { await store.setCompletion(true) } }
                                    .buttonStyle(EditorialButtonStyle(kind: .primary)).disabled(store.cliInstallBusy)
                                if status.onPath == nil {
                                    Text("Works once maclean is on your PATH.").font(Type.text(11)).foregroundStyle(Theme.warning)
                                }
                            }
                        }
                    }
                }
            }

            if !store.cliInstallOutput.isEmpty {
                Card("Output") {
                    Text(store.cliInstallOutput).font(Type.mono(11)).foregroundStyle(Theme.ink).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }

            CLIHistoryCard()

            Card("Try it") {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach([
                        "maclean status", "maclean scan", "maclean clean --dry-run", "maclean purge --dry-run",
                        "maclean brew --outdated", "maclean lens ~/Downloads", "maclean help",
                    ], id: \.self) { line in
                        HStack {
                            Text("$ " + line).font(Type.mono(12)).foregroundStyle(Theme.ink)
                            Spacer()
                            Button("Copy") { SettingsStore.copy(line) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                        }
                    }
                }
            }
        }
        .onAppear {
            store.loadEngineIfNeeded()
            store.refreshCLILink()
            Task {
                await store.loadShellStatus()
                if store.cliHistory == nil { await store.loadCLIHistory() }
            }
        }
    }

    private func pathText(_ status: ShellStatus?) -> String {
        guard let status else {
            return store.shellStatusError == nil ? "Checking what a new Terminal window runs…" : "Could not check what a new Terminal window runs."
        }
        if status.onPathIsCurrent {
            return "Type maclean in any new Terminal window. It runs \(Format.abbreviated(status.binary))."
        }
        if let other = status.onPath {
            return "Terminal runs another maclean at \(Format.abbreviated(other)), not this app's."
        }
        return "Terminal can't find maclean yet."
    }
}

/// Every run of the maclean engine, from the app or Terminal, newest first.
struct CLIHistoryCard: View {
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        let sessions = (store.cliHistory?.sessions ?? []).sorted { ($0.startedAt ?? "") > ($1.startedAt ?? "") }
        Card("Recent engine runs", trailing: sessions.isEmpty ? nil : "\(sessions.count)") {
            VStack(alignment: .leading, spacing: 8) {
                if store.cliHistoryState.isLoading && sessions.isEmpty {
                    ProgressView().controlSize(.small)
                } else if case .failed(let message) = store.cliHistoryState {
                    Text(message).font(Type.text(12)).foregroundStyle(Theme.danger)
                } else if sessions.isEmpty {
                    Text("Nothing yet. Cleans, purges and other changes made with maclean show up here.")
                        .font(Type.text(12)).foregroundStyle(Theme.muted)
                }
                ForEach(sessions.prefix(15)) { session in
                    HStack(spacing: 10) {
                        Text(session.command).font(Type.mono(12)).foregroundStyle(Theme.ink).frame(width: 110, alignment: .leading)
                        Text(session.startedAt ?? "—").font(Type.mono(11)).foregroundStyle(Theme.muted)
                        Spacer()
                        if let failed = session.failedTasks, failed > 0 {
                            RiskBadge(text: "\(failed) FAILED", tint: Theme.danger)
                        }
                        Text(summary(session)).font(Type.mono(11)).foregroundStyle(Theme.muted)
                    }
                }
                if let log = store.cliHistory?.logs?.operations {
                    HStack {
                        Spacer()
                        Button("Show log in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: log)]) }
                            .buttonStyle(EditorialButtonStyle(kind: .inline))
                            .disabled(!FileManager.default.fileExists(atPath: log))
                    }
                }
            }
        }
    }

    private func summary(_ session: CLISession) -> String {
        let items = session.items ?? 0
        let size = session.size.flatMap { $0 == "0B" ? nil : $0 }
        return ["\(items) item\(items == 1 ? "" : "s")", size].compactMap { $0 }.joined(separator: " · ")
    }
}

// MARK: - Diagnostics

struct SettingsDiagnosticsScreen: View {
    @ObservedObject private var store = SettingsStore.shared
    @State private var text = ""

    var body: some View {
        ScreenScaffold("Diagnostics", subtitle: "System and app report") {
            Button("Regenerate") { text = store.diagnosticsText() }
            Button("Copy") { SettingsStore.copy(text) }
            Button("Save…") { SettingsStore.save(text: text, suggestedName: "maclean-diagnostics.txt") }
                .buttonStyle(EditorialButtonStyle(kind: .primary))
        } content: {
            TileGrid {
                LiveStatTile(label: "Health", icon: "heart", unit: "/100", value: { "\($0.s.healthScore)" }, history: { $0.monitor.healthHistory })
                LiveStatTile(label: "CPU", icon: "cpu", value: { Format.percent($0.s.cpu.total) }, history: { $0.monitor.cpuHistory })
                LiveStatTile(
                    label: "Memory", icon: "memorychip",
                    value: { Format.percent($0.s.memory.usedFraction) }, detail: { $0.s.memory.pressureTitle },
                    history: { $0.monitor.memoryHistory }
                )
                LiveStatTile(
                    label: "Disk free", icon: "internaldrive",
                    value: { Format.bytes($0.s.disk.available) }, detail: { "of \(Format.bytes($0.s.disk.total))" }
                )
                StatTile(label: "Report", value: Format.count(text.split(separator: "\n").count), unit: "lines", icon: "doc.plaintext")
            }
            Card("Report") {
                if text.isEmpty {
                    LoadingPanel(text: "Collecting…")
                } else {
                    Text(text).font(Type.mono(11)).foregroundStyle(Theme.ink).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            }
        }
        .task {
            if store.engineState == .idle { await store.loadEngine() }
            if store.accessState == .idle { await store.checkAccess() }
            text = store.diagnosticsText()
        }
    }
}

// MARK: - Licenses

struct SettingsLicensesScreen: View {
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        ScreenScaffold("Licenses", subtitle: "Third-party components bundled with MacLean") {
            RefreshLine(state: store.licenseState) { Task { await store.loadLicenses() } }
        } content: {
            TileGrid {
                StatTile(label: "Notices", value: Format.count(store.licenses.count), icon: "doc.text")
                StatTile(label: "Total text", value: Format.bytes(store.licenses.reduce(0) { $0 + $1.bytes }), icon: "textformat")
            }
            if store.licenseState.isLoading && store.licenses.isEmpty {
                LoadingPanel(text: "Locating license files…")
            } else if store.licenses.isEmpty {
                EmptyPanel(icon: "doc.questionmark", title: "No license files found", message: "Bundled resources were not located.")
            } else {
                VStack(spacing: 8) {
                    ForEach(store.licenses) { license in
                        NavRow(icon: "doc.text", title: license.name, subtitle: license.summary, value: Format.bytes(license.bytes), route: .settings(.licenseDetail(license.name)))
                    }
                }
            }
            Card {
                Text("MacLean bundles YARA (BSD-3-Clause), OpenSSL and a macOS subset of the signature-base YARA rules.")
                    .font(Type.text(12)).foregroundStyle(Theme.muted)
            }
        }
        .onAppear { store.loadLicensesIfNeeded() }
    }
}

struct SettingsLicenseDetailScreen: View {
    let name: String
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        let license = store.licenses.first { $0.name == name }
        ScreenScaffold(name, subtitle: license.map { Format.abbreviated($0.path) }) {
            if let license {
                Button("Copy") { SettingsStore.copy(license.text) }
                Button("Reveal") { EngineActions.reveal(license.path) }
            }
        } content: {
            if let license {
                TileGrid {
                    StatTile(label: "Size", value: Format.bytes(license.bytes), icon: "doc")
                    StatTile(label: "Lines", value: Format.count(license.text.split(separator: "\n", omittingEmptySubsequences: false).count), icon: "text.alignleft")
                    StatTile(label: "Words", value: Format.count(license.text.split(whereSeparator: { $0.isWhitespace }).count), icon: "textformat")
                }
                Card {
                    Text(license.text).font(Type.mono(11)).foregroundStyle(Theme.ink).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            } else if store.licenseState.isLoading {
                LoadingPanel(text: "Loading…")
            } else {
                EmptyPanel(icon: "doc.questionmark", title: "License not found")
            }
        }
        .onAppear { store.loadLicensesIfNeeded() }
    }
}
