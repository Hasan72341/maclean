import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Overview

struct ProtectionOverviewScreen: View {
    @ObservedObject private var store = ProtectionStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        ScreenScaffold("Protection", subtitle: "Find malware and keep watch for new threats", liveContent: false) {
            HStack(spacing: 8) {
                if store.scanState.isLoading {
                    Button("View Running Scan") { nav.push(.protection(.scanRun)) }
                        .buttonStyle(EditorialButtonStyle(kind: .secondary))
                } else {
                    Button("Smart Scan") {
                        store.runScan(profileID: "smart")
                        nav.push(.protection(.scanRun))
                    }
                    .buttonStyle(EditorialButtonStyle(kind: .primary))
                }
            }
        } content: {
            LazyVStack(alignment: .leading, spacing: 16) {
                ProtectionOverviewTiles()
                ProtectionDatabaseCard()
                if let error = scanError {
                    ErrorPanel(message: error) { store.runScan(profileID: store.selectedProfile) }
                }

                if store.report != nil {
                    Card("Open findings by severity", trailing: Format.count(store.openFindings.count)) {
                        ProtectionSeverityBar()
                    }
                }

                if store.history.count > 1 {
                    Card("Threat trend", trailing: "\(store.history.count) scans") {
                        LiveChart(series: [
                            .init(values: store.history.reversed().map { Double($0.high) }, color: Theme.danger, label: "High"),
                            .init(values: store.history.reversed().map { Double($0.medium) }, color: Theme.warning, label: "Medium"),
                            .init(values: store.history.reversed().map { Double($0.low) }, color: Theme.info, label: "Low", fill: false),
                        ], capacity: max(2, store.history.count), height: 110)
                    }
                }

                ProtectionOverviewLinks()
            }
        }
        .task {
            // Leave the first frames to navigation. Brief visits can use the
            // cached overview without starting any of these probes.
            do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
            if store.quarantineState == .idle { await store.loadQuarantine() }
            if !Task.isCancelled, store.corpusState == .idle { await store.loadCorpus() }
            if !Task.isCancelled { await store.refreshRealtime() }
        }
    }

    private var scanError: String? {
        if case .failed(let message) = store.scanState { return message }
        return nil
    }
}

struct ProtectionSeverityBar: View {
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        StackedBar(segments: ProtectionUI.severities.map { severity in
            StackedBar.Segment(label: severity.rawValue.capitalized, value: Double(store.count(severity)),
                               color: ProtectionUI.tint(severity), text: Format.count(store.count(severity)))
        })
    }
}

// MARK: - Profiles

struct ProtectionProfilesScreen: View {
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        ScreenScaffold("Scan Profiles", subtitle: "From a quick look to everything") {
            TileGrid {
                StatTile(label: "Profiles", value: "\(ProtectionProfile.all.count)", icon: "slider.horizontal.3")
                StatTile(label: "Selected", value: ProtectionProfile.find(store.selectedProfile)?.title ?? "—", icon: "checkmark.circle")
                StatTile(label: "Last profile", value: store.reportProfile.flatMap { ProtectionProfile.find($0)?.title } ?? "—", icon: "clock")
            }
            VStack(spacing: 8) {
                ForEach(ProtectionProfile.all) { profile in
                    NavRow(icon: profile.icon, title: profile.title, subtitle: profile.summary,
                           value: store.selectedProfile == profile.id ? "Selected" : nil,
                           route: .protection(.profileDetail(profile.id)))
                }
            }
        }
    }
}

struct ProtectionProfileDetailScreen: View {
    let profileID: String
    @ObservedObject private var store = ProtectionStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        if let profile = ProtectionProfile.find(profileID) {
            ScreenScaffold(profile.title, subtitle: profile.summary) {
                Button(store.scanState.isLoading ? "Scan running…" : "Run \(profile.title) Scan") {
                    store.selectedProfile = profile.id
                    store.runScan(profileID: profile.id)
                    nav.push(.protection(.scanRun))
                }
                .buttonStyle(EditorialButtonStyle(kind: .primary))
                .disabled(store.scanState.isLoading || (profile.needsPaths && store.folderPaths.isEmpty))
            } content: {
                Card("About") {
                    Text(profile.detail).font(Type.text(12)).foregroundStyle(Theme.ink).fixedSize(horizontal: false, vertical: true)
                }
                ProtectionScanOptionsCard()
                if profile.needsPaths || !store.folderPaths.isEmpty {
                    ProtectionFolderPickerCard(required: profile.needsPaths)
                }
            }
            } else {
            ScreenScaffold("Profile") { EmptyPanel(icon: "questionmark", title: "Unknown profile") }
        }
    }
}

struct ProtectionScanOptionsCard: View {
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        Card("What to check for") {
            Toggle("Known malware", isOn: $store.useCorpus).font(Type.text(12))
            if store.useCorpus {
                Toggle("Look inside files too (slower)", isOn: $store.corpusYara).font(Type.text(12))
            }
            Toggle("Suspicious Mac software", isOn: $store.bundledRules).font(Type.text(12))
        }
    }
}

/// The one thing to know about the virus database: how new it is.
struct ProtectionDatabaseCard: View {
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        let info = store.corpus?.info
        Card {
            HStack(spacing: 12) {
                Image(systemName: "checkmark.shield").foregroundStyle(Theme.accent)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Virus database").font(Type.text(13, weight: .semibold)).foregroundStyle(Theme.ink)
                    Text(text(info)).font(Type.text(12)).foregroundStyle(Theme.muted)
                }
                Spacer()
                if store.corpusState.isLoading { ProgressView().controlSize(.small) }
                Button("Update Now") { Task { await store.loadCorpus(refresh: true) } }
                    .buttonStyle(EditorialButtonStyle(kind: .secondary)).disabled(store.corpusState.isLoading)
            }
        }
    }

    /// "2026-12-10" as the reader writes dates; anything else as it came.
    static func day(_ text: String) -> String {
        guard let date = try? Date(text.prefix(10), strategy: .iso8601.year().month().day()) else { return text }
        return date.formatted(Date.FormatStyle(date: .abbreviated, time: .omitted, timeZone: .gmt))
    }

    private func text(_ info: CorpusInfo?) -> String {
        if case .failed = store.corpusState { return "Could not update. Check your internet connection and try again." }
        guard let info else { return store.corpusState.isLoading ? "Checking…" : "Not downloaded yet" }
        return ["Version \(info.version ?? "unknown")", info.updateDate.map { "from \(Self.day($0))" }].compactMap { $0 }.joined(separator: " ")
    }
}

struct ProtectionFolderPickerCard: View {
    let required: Bool
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        Card("Folders to scan", trailing: "\(store.folderPaths.count)") {
            if store.folderPaths.isEmpty {
                Text(required ? "Add at least one folder to run this profile." : "Optional extra folders for any profile.")
                    .font(Type.text(12)).foregroundStyle(required ? Theme.warning : Theme.muted)
            }
            ForEach(store.folderPaths, id: \.self) { path in
                HStack {
                    Image(systemName: "folder").foregroundStyle(Theme.accent)
                    Text(Format.abbreviated(path)).font(Type.mono(11)).lineLimit(1).truncationMode(.middle)
                    Spacer()
                    Button("Remove") { store.folderPaths.removeAll { $0 == path } }
                        .buttonStyle(EditorialButtonStyle(kind: .inlineDanger))
                }
            }
            Button("Add Folder…") {
                let panel = NSOpenPanel()
                panel.canChooseDirectories = true
                panel.canChooseFiles = false
                panel.allowsMultipleSelection = true
                if panel.runModal() == .OK {
                    for url in panel.urls where !store.folderPaths.contains(url.path) {
                        store.folderPaths.append(url.path)
                    }
                }
            }
            .buttonStyle(EditorialButtonStyle(kind: .secondary))
        }
    }
}

// MARK: - Scan run

struct ProtectionScanRunScreen: View {
    @ObservedObject private var store = ProtectionStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let profile = ProtectionProfile.find(store.scanProfile ?? store.reportProfile ?? store.selectedProfile)
        ScreenScaffold("Scan", subtitle: profile.map { "\($0.title) profile" }) {
            if !store.scanState.isLoading {
                Button("Scan Again") { store.runScan(profileID: profile?.id ?? "smart") }
                    .buttonStyle(EditorialButtonStyle(kind: .secondary))
            }
        } content: {
            if store.scanState.isLoading, let started = store.scanStarted {
                TimelineView(.periodic(from: started, by: 0.5)) { context in
                    let elapsed = context.date.timeIntervalSince(started)
                    TileGrid {
                        StatTile(label: "Elapsed", value: String(format: "%.1f", elapsed), unit: "s", detail: profile?.title, icon: "timer")
                        StatTile(label: "Typical duration", value: typical(profile?.id).map { Format.duration($0) } ?? "—",
                                 detail: "average of previous runs", icon: "clock")
                    }
                }
                LoadingPanel(text: "Looking for threats…")
                        } else if case .failed(let message) = store.scanState {
                ErrorPanel(message: message) { store.runScan(profileID: profile?.id ?? "smart") }
            } else if let report = store.report {
                TileGrid {
                    StatTile(label: "Findings", value: Format.count(report.findings.count),
                             tint: report.findings.contains { $0.severity >= .medium } ? Theme.danger : Theme.success, icon: "exclamationmark.shield")
                    StatTile(label: "Files scanned", value: Format.count(report.scannedFiles), icon: "doc.text.magnifyingglass")
                    StatTile(label: "Duration", value: store.lastDuration.map { Format.duration($0) } ?? "—", icon: "timer")
                }
                Card("Severity") { ProtectionSeverityBar() }
                NavRow(icon: "exclamationmark.triangle", title: "Review all findings", value: Format.count(report.findings.count), route: .protection(.findings))
                if !report.findings.isEmpty {
                    Card("Top findings") {
                        ForEach(store.findingIndex.all.prefix(8)) { entry in
                            ProtectionFindingLine(finding: entry.finding)
                        }
                    }
                } else {
                    EmptyPanel(icon: "checkmark.shield", title: "No findings", message: "The \(profile?.title ?? "") profile did not flag anything.")
                }
            } else {
                EmptyPanel(icon: "shield", title: "No scan yet", message: "Pick a profile to run the first scan.", actionTitle: "Choose Profile") {
                    nav.push(.protection(.profiles))
                }
            }
        }
    }

    private func typical(_ profile: String?) -> TimeInterval? {
        let runs = store.history.filter { $0.profile == profile }.map(\.duration)
        return runs.isEmpty ? nil : runs.reduce(0, +) / Double(runs.count)
    }
}

struct ProtectionFindingLine: View {
    let finding: ProtectionFinding
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        Button { nav.push(.protection(.findingDetail(finding.protectionID))) } label: {
            HStack(spacing: 10) {
                RiskBadge(text: finding.severity.label, tint: ProtectionUI.tint(finding.severity))
                VStack(alignment: .leading, spacing: 2) {
                    Text(finding.title).font(Type.text(12, weight: .medium)).foregroundStyle(Theme.ink).lineLimit(1)
                    Text(Format.abbreviated(finding.path)).font(Type.mono(10)).foregroundStyle(Theme.muted).lineLimit(1).truncationMode(.middle)
                }
                Spacer()
                Text(finding.kind).font(Type.text(10)).foregroundStyle(Theme.faint)
                Image(systemName: "chevron.right").font(.system(size: 10)).foregroundStyle(Theme.faint)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

// MARK: - Findings

struct ProtectionFindingsScreen: View {
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        let kinds = store.findingIndex.byKind.map { ($0.key, $0.value.count) }.sorted { $0.1 > $1.1 }
        ScreenScaffold("Findings", subtitle: store.reportDate.map { "Scan \(Format.date($0))" }, liveContent: false) {
            RefreshLine(state: store.scanState) { store.runScan(profileID: store.reportProfile ?? store.selectedProfile) }
        } content: {
            TileGrid {
                ForEach(ProtectionUI.severities, id: \.self) { severity in
                    StatTile(label: severity.rawValue.capitalized, value: Format.count(store.count(severity)),
                             tint: ProtectionUI.tint(severity), icon: "circle.fill")
                }
                StatTile(label: "Reviewed", value: Format.count(store.handledFindings.count), detail: "quarantined or dismissed", icon: "checkmark.circle")
            }
            if store.report == nil {
                EmptyPanel(icon: "shield", title: "No scan results", message: "Run a scan to see findings.")
            } else {
                Card("Severity") { ProtectionSeverityBar() }
                SectionHeader(title: "By severity")
                VStack(spacing: 8) {
                    ForEach(ProtectionUI.severities, id: \.self) { severity in
                        NavRow(icon: "circle.fill", title: severity.rawValue.capitalized, value: Format.count(store.count(severity)),
                               tint: ProtectionUI.tint(severity), route: .protection(.findingsSeverity(severity.rawValue)))
                    }
                }
                if !kinds.isEmpty {
                    Card("By detector", trailing: "\(kinds.count) kinds") {
                        ForEach(kinds, id: \.0) { kind, count in
                            BarRow(label: kind, value: Double(count), total: Double(kinds.first?.1 ?? 1), valueText: Format.count(count)) {
                                Navigator.shared.push(.protection(.findingsKind(kind)))
                            }
                        }
                    }
                }
                ProtectionFindingSelectList(findings: store.openFindings, revision: store.findingRevision)
            }
        }
        .task(id: store.findingReportRevision) { await store.loadFindingFiles() }
    }
}

enum ProtectionFindingFilter {
    case severity(String)
    case kind(String)
}

struct ProtectionFindingListScreen: View {
    let filter: ProtectionFindingFilter
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        let list = switch filter {
        case .severity(let name): Severity(rawValue: name).flatMap { store.findingIndex.bySeverity[$0] } ?? []
        case .kind(let kind): store.findingIndex.byKind[kind] ?? []
        }
        ScreenScaffold(title, subtitle: "\(list.count) open findings", liveContent: false) {
            TileGrid {
                StatTile(label: "Findings", value: Format.count(list.count), icon: "exclamationmark.triangle")
                StatTile(label: "Need admin", value: Format.count(list.count { $0.finding.requiresRoot }), icon: "lock")
                StatTile(label: "Files present", value: store.findingFiles.map { files in
                    Format.count(list.count { files[$0.finding.path] != nil })
                } ?? (list.isEmpty ? "0" : "…"), icon: "doc")
                StatTile(label: "Locations", value: Format.count(Set(list.map { ($0.finding.path as NSString).deletingLastPathComponent }).count), icon: "folder")
            }
            if list.isEmpty {
                EmptyPanel(icon: "checkmark.shield", title: "Nothing here")
            } else {
                ProtectionFindingSelectList(findings: list, revision: store.findingRevision)
            }
        }
        .task(id: store.findingReportRevision) { await store.loadFindingFiles() }
    }

    private var title: String {
        switch filter {
        case .severity(let s): return "\(s.capitalized) Findings"
        case .kind(let k): return k
        }
    }
}

/// Searchable, selectable finding list with bulk quarantine.
struct ProtectionFindingSelectList: View {
    let findings: [ProtectionFindingIndex.Entry]
    let revision: Int
    @ObservedObject private var store = ProtectionStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var query = ""
    @State private var searchResult: (key: SearchKey, entries: [ProtectionFindingIndex.Entry])?
    @State private var selected: Set<String> = []
    @State private var failures: [(path: String, reason: String)] = []
    @State private var working = false

    private struct SearchKey: Equatable {
        let query: String
        let revision: Int
    }

    var body: some View {
        let key = SearchKey(query: query.trimmingCharacters(in: .whitespacesAndNewlines), revision: revision)
        let list = key.query.isEmpty ? findings : (searchResult?.key == key ? searchResult?.entries : nil)
        let files = store.findingFiles
        VStack(alignment: .leading, spacing: 10) {
            SearchField(text: $query, prompt: "Filter findings")
            FailureList(failures: failures)
            if let list {
                let candidates = files.map { files in
                    list.filter { !$0.finding.requiresRoot && files[$0.finding.path] != nil }
                } ?? []
                if !candidates.isEmpty {
                    let chosen = selected.isEmpty ? [] : candidates.filter { selected.contains($0.id) }
                    SelectionBar(
                        selectedCount: chosen.count,
                        totalCount: candidates.count,
                        selectedBytes: selectedBytes(chosen, in: files ?? [:]),
                        actionTitle: "Quarantine Selected",
                        confirmMessage: "Selected files are moved into MacLean's quarantine folder. You can restore them later.",
                        busy: working,
                        onSelectAll: { selected = Set(candidates.map(\.id)) },
                        onSelectNone: { selected = [] },
                        action: { quarantine(chosen) }
                    )
                }
                if list.isEmpty, !key.query.isEmpty {
                    EmptyPanel(icon: "magnifyingglass", title: "No matching findings")
                }
                let groups = Dictionary(grouping: list, by: { $0.finding.severity })
                LazyVStack(alignment: .leading, spacing: 8) {
                    ForEach(ProtectionUI.severities, id: \.self) { severity in
                        if let group = groups[severity] {
                            Section {
                                ForEach(group) { entry in
                                    row(entry, file: files?[entry.finding.path], checked: files != nil)
                                }
                            } header: {
                                SectionHeader(title: severity.rawValue.capitalized, detail: Format.count(group.count))
                            }
                        }
                    }
                }
            } else {
                LoadingPanel(text: "Filtering findings…")
            }
        }
        .task(id: key) {
            guard !key.query.isEmpty else { searchResult = nil; return }
            do { try await Task.sleep(for: .milliseconds(100)) } catch { return }
            let rows = findings
            let matches = await engine(priority: .utility) {
                rows.filter {
                    let finding = $0.finding
                    return finding.title.localizedCaseInsensitiveContains(key.query)
                        || finding.path.localizedCaseInsensitiveContains(key.query)
                        || finding.detail.localizedCaseInsensitiveContains(key.query)
                }
            }
            guard !Task.isCancelled else { return }
            searchResult = (key, matches)
        }
    }

    private func row(_ entry: ProtectionFindingIndex.Entry, file: ProtectionFindingFile?, checked: Bool) -> some View {
        let finding = entry.finding
        let selectable = !finding.requiresRoot && file != nil
        return CheckRow(
            isOn: Binding(
                get: { selected.contains(entry.id) && selectable },
                set: { on in
                    guard !working, selectable else { return }
                    if on { selected.insert(entry.id) } else { selected.remove(entry.id) }
                }
            ),
            title: finding.title,
            subtitle: entry.displayPath,
            value: file?.label,
            badge: finding.requiresRoot ? "Admin" : (checked && file == nil ? "No file" : finding.kind),
            badgeTint: ProtectionUI.tint(finding.severity),
            deletes: false,
            selectable: selectable,
            tracksHover: false,
            onOpen: { nav.push(.protection(.findingDetail(entry.id))) },
            onReveal: file == nil ? nil : { EngineActions.reveal(finding.path) }
        )
    }

    private func selectedBytes(_ chosen: [ProtectionFindingIndex.Entry], in files: [String: ProtectionFindingFile]) -> Int64 {
        var bytes: Int64 = 0
        for path in Set(chosen.map { $0.finding.path }) {
            guard let size = files[path]?.bytes else { return 0 }
            bytes += size
        }
        return bytes
    }

    private func quarantine(_ chosen: [ProtectionFindingIndex.Entry]) {
        guard !working, !chosen.isEmpty else { return }
        working = true
        Task {
            failures = await store.quarantineFindings(chosen)
            selected = []
            working = false
        }
    }
}

struct ProtectionFindingDetailScreen: View {
    let findingID: String
    @ObservedObject private var store = ProtectionStore.shared
    @State private var info: (exists: Bool, bytes: Int64, modified: Date?, isDir: Bool)?
    @State private var error: String?
    @State private var working = false

    var body: some View {
        if let finding = store.finding(findingID) {
            let handled = store.handledFindings.contains(findingID)
            ScreenScaffold(finding.title) {
                HStack(spacing: 8) {
                    if info?.exists == true {
                        Button("Reveal") { EngineActions.reveal(finding.path) }.buttonStyle(EditorialButtonStyle(kind: .secondary))
                    }
                    Button("Copy Path") { ProtectionUI.copy(finding.path) }.buttonStyle(EditorialButtonStyle(kind: .ghost))
                }
            } content: {
                TileGrid {
                    StatTile(label: "Severity", value: finding.severity.rawValue.capitalized, tint: ProtectionUI.tint(finding.severity), icon: "exclamationmark.shield")
                    StatTile(label: "Size", value: info.map { $0.exists ? Format.bytes($0.bytes) : "Missing" } ?? "…", icon: "doc")
                    StatTile(label: "Modified", value: info?.modified.map { Format.relative($0) } ?? "—", detail: Format.date(info?.modified), icon: "calendar")
                    StatTile(label: "Status", value: handled ? "Reviewed" : "Open", tint: handled ? Theme.success : Theme.warning, icon: "checkmark.circle")
                }
                Card("Details") {
                    KeyValueRow(key: "Path", value: finding.path, mono: true)
                    KeyValueRow(key: "Type", value: info.map { $0.isDir ? "Folder" : "File" } ?? "—")
                    if !finding.detail.isEmpty {
                        Text(finding.detail).font(Type.text(12)).foregroundStyle(Theme.ink).textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                if let error { ErrorPanel(message: error) }
                Card("Actions") {
                    if finding.requiresRoot {
                        Text("This item is in a system folder, so MacLean leaves it alone. Delete it in Finder with your password.")
                            .font(Type.text(12)).foregroundStyle(Theme.muted)
                    }
                    HStack(spacing: 10) {
                        ConfirmButton(
                            title: "Quarantine",
                            message: "Move \(URL(fileURLWithPath: finding.path).lastPathComponent) into MacLean's quarantine? It can be restored later.",
                            kind: .primary,
                            disabled: working || info?.exists != true || finding.requiresRoot || handled
                        ) {
                            working = true
                            Task {
                                error = await store.quarantinePath(finding.path, reason: "\(finding.severity.label): \(finding.title)", findingID: findingID)
                                working = false
                                await load(finding.path)
                            }
                        }
                        Button(handled ? "Reviewed" : "Mark as Reviewed") { store.markHandled(findingID) }
                            .buttonStyle(EditorialButtonStyle(kind: .secondary)).disabled(handled)
                        if working { ProgressView().controlSize(.small) }
                    }
                }
            }
            .task { await load(finding.path) }
        } else {
            ScreenScaffold("Finding") { EmptyPanel(icon: "questionmark", title: "Finding no longer in the report") }
        }
    }

    private func load(_ path: String) async {
        let result = await engine { () -> (Bool, Int64, Date?, Bool) in
            let entry = EngineFiles.measure(path)
            return (entry.exists, entry.bytes, entry.modified, entry.isDirectory)
        }
        info = (result.0, result.1, result.2, result.3)
    }
}

// MARK: - History

struct ProtectionHistoryScreen: View {
    @ObservedObject private var store = ProtectionStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let entries = store.history
        let chrono = Array(entries.reversed())
        ScreenScaffold("Scan History", subtitle: "\(entries.count) scans recorded") {
            ConfirmButton(title: "Clear History", message: "Remove all \(entries.count) history entries? Scan results are not affected.", kind: .ghost, disabled: entries.isEmpty) {
                store.clearHistory()
            }
        } content: {
            TileGrid {
                StatTile(label: "Scans", value: Format.count(entries.count), icon: "clock.arrow.circlepath")
                StatTile(label: "Avg duration", value: entries.isEmpty ? "—" : Format.duration(entries.map(\.duration).reduce(0, +) / Double(entries.count)),
                         history: chrono.map(\.duration), icon: "timer")
                StatTile(label: "Files scanned", value: Format.count(entries.reduce(0) { $0 + $1.scannedFiles }), detail: "all scans",
                         history: chrono.map { Double($0.scannedFiles) }, icon: "doc.text.magnifyingglass")
                StatTile(label: "High findings", value: Format.count(entries.reduce(0) { $0 + $1.high }), tint: Theme.danger,
                         history: chrono.map { Double($0.high) }, icon: "exclamationmark.shield")
            }
            if entries.isEmpty {
                EmptyPanel(icon: "clock", title: "No scans yet", actionTitle: "Choose Profile") { nav.push(.protection(.profiles)) }
            } else {
                if chrono.count > 1 {
                    Card("Findings per scan") {
                        LiveChart(series: [
                            .init(values: chrono.map { Double($0.total) }, color: Theme.accent, label: "Total"),
                            .init(values: chrono.map { Double($0.high + $0.medium) }, color: Theme.danger, label: "High + Medium"),
                        ], capacity: chrono.count, height: 120)
                    }
                }
                let byProfile = Dictionary(grouping: entries, by: \.profile)
                Card("Runs by profile") {
                    ForEach(ProtectionProfile.all) { profile in
                        BarRow(label: profile.title, value: Double(byProfile[profile.id]?.count ?? 0), total: Double(entries.count),
                               valueText: "\(byProfile[profile.id]?.count ?? 0) runs")
                    }
                }
                Card("Runs") {
                    ForEach(entries) { entry in
                        HStack(spacing: 10) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text("\(ProtectionProfile.find(entry.profile)?.title ?? entry.profile) · \(Format.date(entry.date))")
                                    .font(Type.text(12, weight: .medium)).foregroundStyle(Theme.ink)
                                Text("\(Format.count(entry.scannedFiles)) files · \(Format.duration(entry.duration))")
                                    .font(Type.text(11)).foregroundStyle(Theme.muted)
                            }
                            Spacer()
                            if entry.high > 0 { RiskBadge(text: "\(entry.high) high", tint: Theme.danger) }
                            if entry.medium > 0 { RiskBadge(text: "\(entry.medium) MED", tint: Theme.warning) }
                            Text("\(entry.total)").font(Type.number(12, weight: .semibold)).monospacedDigit()
                        }
                    }
                }
            }
        }
    }
}

struct ProtectionOverviewTiles: View {
    @ObservedObject private var store = ProtectionStore.shared
    @ObservedObject private var monitor = ProtectionStore.shared.monitor

    var body: some View {
        let history = store.history.reversed().map { Double($0.high + $0.medium) }
            TileGrid {
                StatTile(label: "Last scan", value: store.reportDate.map { Format.relative($0) } ?? "Never",
                         detail: store.reportProfile.flatMap { ProtectionProfile.find($0)?.title }.map { "\($0) profile" } ?? "run a scan to begin",
                         icon: "clock")
                StatTile(label: "Threats", value: Format.count(store.threatCount),
                         detail: "\(store.count(.high)) high · \(store.count(.medium)) medium",
                         tint: store.threatCount > 0 ? Theme.danger : Theme.success,
                         history: history.count > 1 ? history : nil, icon: "exclamationmark.shield")
                StatTile(label: "Files scanned", value: Format.count(store.report?.scannedFiles ?? 0),
                         detail: store.lastDuration.map { "in \(Format.duration($0))" } ?? "last report", icon: "doc.text.magnifyingglass")
                StatTile(label: "Realtime", value: monitor.status?.running == true ? "On" : "Off",
                         detail: monitor.agentInstalled ? "\(monitor.status?.watchedPaths.count ?? 0) folders watched" : "not set up",
                         tint: monitor.status?.running == true ? Theme.success : Theme.warning, icon: "dot.radiowaves.left.and.right")
                StatTile(label: "Quarantine", value: Format.count(store.quarantine.count),
                         detail: Format.bytes(store.quarantineBytes), icon: "lock.doc")
            }

    }
}

struct ProtectionOverviewLinks: View {
    @ObservedObject private var store = ProtectionStore.shared
    @ObservedObject private var monitor = ProtectionStore.shared.monitor

    var body: some View {
        LazyVStack(alignment: .leading, spacing: 16) {
            SectionHeader(title: "Malware scan")
            VStack(spacing: 8) {
                NavRow(icon: "slider.horizontal.3", title: "Scan profiles", subtitle: "Fast, Default, Smart, Protected, Folders, Paranoid",
                       value: "\(ProtectionProfile.all.count)", route: .protection(.profiles))
                NavRow(icon: "exclamationmark.triangle", title: "Findings", subtitle: "Grouped by severity with quarantine actions",
                       value: Format.count(store.openFindings.count), tint: store.threatCount > 0 ? Theme.danger : Theme.accent,
                       route: .protection(.findings))
                NavRow(icon: "clock.arrow.circlepath", title: "Scan history", subtitle: "Every scan with counts and durations",
                       value: Format.count(store.history.count), route: .protection(.history))
                if store.scanState.isLoading || store.report != nil {
                    NavRow(icon: "waveform.path.ecg", title: "Current scan", subtitle: store.scanState.isLoading ? "Running now" : "Last result",
                           route: .protection(.scanRun))
                }
            }

            SectionHeader(title: "Defense")
            VStack(spacing: 8) {
                NavRow(icon: "lock.doc", title: "Quarantine", subtitle: "Restore or delete isolated files",
                       value: "\(store.quarantine.count) · \(Format.bytes(store.quarantineBytes))", route: .protection(.quarantine))
                NavRow(icon: "dot.radiowaves.left.and.right", title: "Realtime monitor", subtitle: monitor.status?.running == true ? "Watching for changes" : "Not running",
                       value: monitor.status?.running == true ? "On" : "Off", route: .protection(.realtime))
                NavRow(icon: "bell.badge", title: "Alerts", subtitle: "Files flagged while you work",
                       value: Format.count(store.alerts.count), route: .protection(.alerts))
            }
        }
    }
}
