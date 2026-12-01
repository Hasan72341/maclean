import MacLeanCore
import SwiftUI

/// Build folders grouped by project, biggest project first, the way `mo purge`
/// lays them out: a project's total and how much of it is picked, each folder's
/// kind, size and age, and why a folder was left unpicked.
struct ProjectPurgeList: View {
    @ObservedObject private var settings = SettingsStore.shared
    let items: [Artifact]
    @ObservedObject private var store = SpaceStore.shared
    @State private var sort: Sort = .size
    @State private var collapsed = Set<String>()
    @State private var failures: [(path: String, reason: String)] = []

    enum Sort: String, CaseIterable { case size = "Size", age = "Oldest", name = "Name" }

    /// The project a build folder belongs to: the nearest folder at or above
    /// the engine's project folder that holds `.git`, so the `__pycache__`
    /// folders of one repository sit together. Same rule as `maclean purge`.
    @MainActor static func project(of root: String) -> String {
        if let known = projectCache[root] { return known }
        var folder = URL(fileURLWithPath: root)
        var found = root
        // A repository at home or above is a dotfiles repository, not the
        // project: it would lump every project without its own .git together.
        let home = FileManager.default.homeDirectoryForCurrentUser.standardizedFileURL.path
        for _ in 0..<8 {
            if folder.path == "/" || home.hasPrefix(folder.standardizedFileURL.path) { break }
            if FileManager.default.fileExists(atPath: folder.appendingPathComponent(".git").path) {
                found = folder.path
                break
            }
            folder.deleteLastPathComponent()
        }
        projectCache[root] = found
        return found
    }

    @MainActor private static var projectCache: [String: String] = [:]

    struct Project: Identifiable {
        let path: String
        let items: [Artifact]
        var id: String { path }
        var name: String { (path as NSString).lastPathComponent }
        var bytes: Int64 { items.reduce(0) { $0 + $1.bytes } }
        var lastActive: Date? { items.compactMap(\.modified).max() }
    }

    var body: some View {
        let visible = filtered
        let projects = grouped(visible)
        // Only what is on screen is acted on: a pick the filter hides is kept
        // for later but never removed unseen.
        let chosen = visible.filter { store.purgeSelection.contains($0.path) }
        let hidden = items.reduce(0) { $0 + (store.purgeSelection.contains($1.path) ? 1 : 0) } - chosen.count
        let projectCount = Set(chosen.map { Self.project(of: $0.allowedRoot) }).count
        let removal = settings.removal
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                SearchField(text: $store.purgeQuery, prompt: "Filter projects or folders")
                Picker("", selection: $store.purgeKind) {
                    ForEach(["All kinds"] + kinds, id: \.self) { Text($0).tag($0) }
                }
                .frame(width: 190)
                Picker("", selection: $sort) {
                    ForEach(Sort.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented).frame(width: 210)
            }
            if projects.isEmpty {
                EmptyPanel(icon: "checkmark.circle", title: items.isEmpty ? "No build folders found" : "Nothing matches",
                           message: items.isEmpty ? "Nothing rebuildable in the folders searched." : nil)
            }
            ForEach(projects) { project in
                projectCard(project)
            }
            FailureList(failures: failures)
            RemovalModeNote()
            if hidden > 0 {
                Label("\(hidden) selected item\(hidden == 1 ? " is" : "s are") hidden by the filter and will not be touched.", systemImage: "eye.slash")
                    .font(Type.text(12)).foregroundStyle(Theme.warning)
            }
            SelectionBar(
                selectedCount: chosen.count, totalCount: visible.count,
                selectedBytes: chosen.reduce(0) { $0 + $1.bytes },
                actionTitle: removal.actionTitle,
                confirmMessage: "\(chosen.count) build folder\(chosen.count == 1 ? "" : "s") in \(projectCount) project\(projectCount == 1 ? "" : "s") \(removal.verbPlural).\(hidden > 0 ? " \(hidden) selected but hidden by the filter \(hidden == 1 ? "is" : "are") left alone." : "") Your build tool recreates them.",
                busy: store.cleaning || store.projectArtifactsState.isLoading,
                onSelectAll: { store.purgeSelection.formUnion(visible.map(\.path)) },
                onSelectNone: { store.purgeSelection.subtract(visible.map(\.path)) }
            ) {
                let picked = chosen
                guard !store.cleaning, !picked.isEmpty else { return }
                Task {
                    let summary = await store.clean(picked, title: "Project build files \(removal.doneShort)", permanent: removal.permanent)
                    failures = summary.failures
                }
            }
        }
    }

    /// The kinds found, plus the one picked if a rescan no longer finds it,
    /// so the picker never shows a blank choice.
    private var kinds: [String] {
        var all = Set(items.map(\.group))
        if store.purgeKind != "All kinds" { all.insert(store.purgeKind) }
        return all.sorted()
    }

    private var filtered: [Artifact] {
        let needle = store.purgeQuery.trimmingCharacters(in: .whitespaces).lowercased()
        let kind = store.purgeKind
        return items.filter { item in
            (kind == "All kinds" || item.group == kind)
                && (needle.isEmpty || item.path.lowercased().contains(needle) || item.group.lowercased().contains(needle))
        }
    }

    private func grouped(_ list: [Artifact]) -> [Project] {
        let projects = Dictionary(grouping: list) { Self.project(of: $0.allowedRoot) }
            .map { Project(path: $0.key, items: $0.value.sorted { $0.bytes > $1.bytes }) }
        switch sort {
        case .size: return projects.sorted { $0.bytes > $1.bytes }
        case .age: return projects.sorted { ($0.lastActive ?? .distantFuture) < ($1.lastActive ?? .distantFuture) }
        case .name: return projects.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        }
    }

    @ViewBuilder
    private func projectCard(_ project: Project) -> some View {
        let keys = project.items.map(\.path)
        let picked = keys.filter { store.purgeSelection.contains($0) }
        let open = !collapsed.contains(project.path)
        Card {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 10) {
                    Button {
                        if picked.count == keys.count { store.purgeSelection.subtract(keys) } else { store.purgeSelection.formUnion(keys) }
                    } label: {
                        Image(systemName: picked.isEmpty ? "square" : (picked.count == keys.count ? "checkmark.square.fill" : "minus.square.fill"))
                            .font(.system(size: 15)).foregroundStyle(picked.isEmpty ? Theme.muted : Theme.accent)
                    }
                    .buttonStyle(.plain)
                    .help(picked.count == keys.count ? "Unpick this project" : "Pick everything in this project")
                    VStack(alignment: .leading, spacing: 2) {
                        Text(project.name).font(Type.text(13, weight: .semibold)).foregroundStyle(Theme.ink)
                        Text("\(Format.abbreviated(project.path)) · last active \(Format.relative(project.lastActive))")
                            .font(Type.mono(10)).foregroundStyle(Theme.muted).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer()
                    Text("\(picked.count)/\(keys.count) picked").font(Type.mono(10)).foregroundStyle(Theme.muted)
                    Text(Format.bytes(project.bytes)).font(Type.mono(12, weight: .semibold)).foregroundStyle(Theme.ink).monospacedDigit()
                    Button { if open { collapsed.insert(project.path) } else { collapsed.remove(project.path) } } label: {
                        Image(systemName: open ? "chevron.up" : "chevron.down").foregroundStyle(Theme.muted)
                    }
                    .buttonStyle(.plain)
                    Button { EngineActions.reveal(project.path) } label: { Image(systemName: "folder").foregroundStyle(Theme.muted) }
                        .buttonStyle(.plain).help("Show the project in Finder")
                }
                if open {
                    ForEach(project.items, id: \.path) { item in
                        let flag = flag(item)
                        CheckRow(
                            isOn: Binding(get: { store.purgeSelection.contains(item.path) },
                                          set: { on in if on { store.purgeSelection.insert(item.path) } else { store.purgeSelection.remove(item.path) } }),
                            title: relative(item, in: project),
                            subtitle: [item.group, age(item.modified), notes(item)].compactMap { $0 }.joined(separator: " · "),
                            value: Format.bytes(item.bytes),
                            badge: flag?.0,
                            badgeTint: flag?.1 ?? Theme.warning,
                            onReveal: { EngineActions.reveal(item.path) }
                        )
                        .padding(.leading, 24)
                    }
                }
            }
        }
    }

    private func relative(_ item: Artifact, in project: Project) -> String {
        item.path.hasPrefix(project.path + "/") ? String(item.path.dropFirst(project.path.count + 1)) : (item.path as NSString).lastPathComponent
    }

    /// The engine's reasons, without the project name it starts with.
    private func notes(_ item: Artifact) -> String? {
        let parts = item.detail.components(separatedBy: " · ").dropFirst()
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    private func flag(_ item: Artifact) -> (String, Color)? {
        let detail = item.detail.lowercased()
        if detail.contains("in use") { return ("IN USE", Theme.danger) }
        if detail.contains("recently active") { return ("RECENT", Theme.warning) }
        if detail.contains("cloud") { return ("CLOUD", Theme.info) }
        if !item.autoselect { return ("REVIEW", Theme.warning) }
        return nil
    }

    /// Mole's compact ages: <1d, 12d, 3mo, 2y.
    private func age(_ date: Date?) -> String? {
        guard let date else { return nil }
        let days = Int(Date().timeIntervalSince(date) / 86_400)
        if days < 1 { return "<1d" }
        if days < 60 { return "\(days)d" }
        if days < 730 { return "\(days / 30)mo" }
        return "\(days / 365)y"
    }
}
