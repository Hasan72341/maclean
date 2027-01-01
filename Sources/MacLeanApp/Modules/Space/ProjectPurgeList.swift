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
    /// The projects that were opened. Everything starts folded.
    @State private var opened = Set<String>()
    @State private var memo = Memo()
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

    struct Project: Identifiable, Equatable {
        let path: String
        let items: [Artifact]
        let bytes: Int64
        let lastActive: Date?
        var id: String { path }
        var name: String { (path as NSString).lastPathComponent }

        init(path: String, items: [Artifact]) {
            self.path = path
            self.items = items
            bytes = items.reduce(0) { $0 + $1.bytes }
            lastActive = items.compactMap(\.modified).max()
        }
    }

    /// One line of the list: a project, or a build folder of the one above it.
    /// Some projects have hundreds of folders, so a line is what the list
    /// builds and drops as it scrolls, not a whole project.
    struct Row: Identifiable, Equatable {
        enum Content: Equatable { case project(Project, open: Bool), folder(Artifact, in: String) }
        let content: Content
        /// The last line of its project: it closes the card.
        let last: Bool

        var id: String {
            switch content {
            case .project(let project, _): return "project " + project.path
            case .folder(let item, _): return item.path
            }
        }
    }

    static func rows(_ projects: [Project], opened: Set<String>) -> [Row] {
        projects.flatMap { project -> [Row] in
            let open = opened.contains(project.path) && !project.items.isEmpty
            let head = Row(content: .project(project, open: open), last: !open)
            guard open else { return [head] }
            return [head] + project.items.enumerated().map { index, item in
                Row(content: .folder(item, in: project.path), last: index == project.items.count - 1)
            }
        }
    }

    /// The list as filtered, grouped, sorted and laid out in rows, kept until
    /// something it is made from changes. A tick does not change it.
    @MainActor
    private final class Memo {
        private struct Key: Equatable {
            var items: [Artifact]
            var query: String
            var kind: String
            var sort: Sort
            var opened: Set<String>
        }

        private var key: Key?
        private var value: (visible: [Artifact], rows: [Row]) = ([], [])

        func list(_ items: [Artifact], query: String, kind: String, sort: Sort, opened: Set<String>) -> (visible: [Artifact], rows: [Row]) {
            let next = Key(items: items, query: query, kind: kind, sort: sort, opened: opened)
            if next != key {
                key = next
                let visible = ProjectPurgeList.filter(items, query: query, kind: kind)
                value = (visible, ProjectPurgeList.rows(ProjectPurgeList.group(visible, by: sort), opened: opened))
            }
            return value
        }
    }

    var body: some View {
        let (visible, rows) = memo.list(items, query: store.purgeQuery, kind: store.purgeKind, sort: sort, opened: opened)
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
            if rows.isEmpty {
                EmptyPanel(icon: "checkmark.circle", title: items.isEmpty ? "No build folders found" : "Nothing matches",
                           message: items.isEmpty ? "Nothing rebuildable in the folders searched." : nil)
            }
            // Only the rows in sight exist: there can be hundreds.
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(rows) { row in
                    PurgeRow(row: row, picked: picked(row)) { path in
                        if opened.remove(path) == nil { opened.insert(path) }
                    }
                    .equatable()
                }
            }
            FailureList(failures: failures)
            RemovalModeNote()
            if hidden > 0 {
                Label("\(hidden) selected item\(hidden == 1 ? " is" : "s are") hidden by the filter and will not be touched.", systemImage: "eye.slash")
                    .font(Type.text(12)).foregroundStyle(Theme.look)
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

    /// How many of the folders a row stands for are picked.
    private func picked(_ row: Row) -> Int {
        switch row.content {
        case .project(let project, _): return project.items.reduce(0) { $0 + (store.purgeSelection.contains($1.path) ? 1 : 0) }
        case .folder(let item, _): return store.purgeSelection.contains(item.path) ? 1 : 0
        }
    }

    static func filter(_ items: [Artifact], query: String, kind: String) -> [Artifact] {
        let needle = query.trimmingCharacters(in: .whitespaces).lowercased()
        return items.filter { item in
            (kind == "All kinds" || item.group == kind)
                && (needle.isEmpty || item.path.lowercased().contains(needle) || item.group.lowercased().contains(needle))
        }
    }

    static func group(_ list: [Artifact], by sort: Sort) -> [Project] {
        let projects = Dictionary(grouping: list) { project(of: $0.allowedRoot) }
            .map { Project(path: $0.key, items: $0.value.sorted { $0.bytes > $1.bytes }) }
        switch sort {
        case .size: return projects.sorted { $0.bytes > $1.bytes }
        case .age: return projects.sorted { ($0.lastActive ?? .distantFuture) < ($1.lastActive ?? .distantFuture) }
        case .name: return projects.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        }
    }
}

/// A row of the list with its slice of the card. All rows of a kind are
/// equally tall, so the list knows how long it is without building them.
/// Drawn again only when what it shows changes.
private struct PurgeRow: View, Equatable {
    let row: ProjectPurgeList.Row
    let picked: Int
    let fold: (String) -> Void

    nonisolated static func == (a: PurgeRow, b: PurgeRow) -> Bool {
        a.picked == b.picked && a.row == b.row
    }

    private var store: SpaceStore { .shared }
    private static let gap: CGFloat = 12

    var body: some View {
        let scale = max(1, Type.scale)
        switch row.content {
        case .project(let project, let open):
            head(project, open: open)
                .padding(.horizontal, 16)
                .frame(height: 62 * scale)
                .background(CardSlice(top: true, bottom: row.last))
                .padding(.bottom, row.last ? Self.gap : 0)
        case .folder(let item, let project):
            folder(item, in: project)
                .padding(.leading, 40)
                .padding(.trailing, 16)
                .frame(height: 48 * scale)
                .padding(.bottom, row.last ? 8 : 0)
                .background(CardSlice(top: false, bottom: row.last))
                .padding(.bottom, row.last ? Self.gap : 0)
        }
    }

    private func head(_ project: ProjectPurgeList.Project, open: Bool) -> some View {
        let all = picked == project.items.count
        return HStack(spacing: 10) {
            Button {
                let keys = project.items.map(\.path)
                if all { store.purgeSelection.subtract(keys) } else { store.purgeSelection.formUnion(keys) }
            } label: {
                Image(systemName: picked == 0 ? "square" : (all ? "checkmark.square.fill" : "minus.square.fill"))
                    .font(.system(size: 15)).foregroundStyle(picked == 0 ? Theme.muted : Theme.red)
            }
            .buttonStyle(IconButtonStyle())
            .help(all ? "Unpick this project" : "Pick everything in this project")
            .accessibilityLabel("Everything in \(project.name)")
            .accessibilityValue("\(picked) of \(project.items.count) picked")
            // The name opens the project too, not only the small arrow.
            Button { fold(project.path) } label: { title(project) }
                .buttonStyle(.plain)
                .help(open ? "Hide the folders" : "Show the folders")
                .accessibilityValue(open ? "Open" : "Folded")
            Button { fold(project.path) } label: {
                Image(systemName: open ? "chevron.up" : "chevron.down").foregroundStyle(Theme.muted)
            }
            .buttonStyle(IconButtonStyle())
            .help(open ? "Hide the folders" : "Show the folders")
            .accessibilityLabel("\(open ? "Fold" : "Open") \(project.name)")
            Button { EngineActions.reveal(project.path) } label: { Image(systemName: "folder").foregroundStyle(Theme.muted) }
                .buttonStyle(IconButtonStyle()).help("Show the project in Finder")
                .accessibilityLabel("Show \(project.name) in Finder")
        }
    }

    private func title(_ project: ProjectPurgeList.Project) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(project.name).font(Type.text(13, weight: .semibold)).foregroundStyle(Theme.ink).lineLimit(1)
                Text.rowDetail("\(Format.abbreviated(project.path)) · last active \(Format.relative(project.lastActive))")
                    .foregroundStyle(Theme.muted).lineLimit(1).truncationMode(.middle)
            }
            Spacer()
            Text("\(picked)/\(project.items.count) picked").font(Type.number(10)).foregroundStyle(Theme.muted)
            Text(Format.bytes(project.bytes)).font(Type.number(12, weight: .semibold)).foregroundStyle(Theme.ink)
        }
        .frame(maxHeight: .infinity)
        .contentShape(Rectangle())
    }

    private func folder(_ item: Artifact, in project: String) -> some View {
        let flag = flag(item)
        return CheckRow(
            isOn: Binding(get: { picked > 0 },
                          set: { on in if on { store.purgeSelection.insert(item.path) } else { store.purgeSelection.remove(item.path) } }),
            title: item.path.hasPrefix(project + "/") ? String(item.path.dropFirst(project.count + 1)) : (item.path as NSString).lastPathComponent,
            subtitle: [item.group, age(item.modified), notes(item)].compactMap { $0 }.joined(separator: " · "),
            value: Format.bytes(item.bytes),
            badge: flag?.0,
            badgeTint: flag?.1 ?? Theme.look,
            onReveal: { EngineActions.reveal(item.path) }
        )
    }

    /// The engine's reasons, without the project name it starts with.
    private func notes(_ item: Artifact) -> String? {
        let parts = item.detail.components(separatedBy: " · ").dropFirst()
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    private func flag(_ item: Artifact) -> (String, Color)? {
        let detail = item.detail.lowercased()
        if detail.contains("in use") { return ("In use", Theme.look) }
        if detail.contains("recently active") { return ("Recent", Theme.look) }
        if detail.contains("cloud") { return ("Cloud", Theme.info) }
        if !item.autoselect { return ("Review", Theme.look) }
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

/// The part of a card that lies behind one row of it. The card is drawn
/// longer than the row and cut off where the next row goes on.
private struct CardSlice: View {
    let top: Bool
    let bottom: Bool

    var body: some View {
        CardGround()
            .padding(.top, top ? 0 : -40)
            .padding(.bottom, bottom ? 0 : -40)
            .mask {
                Rectangle()
                    .padding(.horizontal, -16)
                    .padding(.top, top ? -12 : 0)
                    .padding(.bottom, bottom ? -16 : 0)
            }
            // A mask hides but still takes clicks: without this the overhang
            // swallowed those meant for the row above.
            .allowsHitTesting(false)
    }
}
