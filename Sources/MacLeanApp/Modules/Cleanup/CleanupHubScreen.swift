import MacLeanCore
import SwiftUI

/// Everything one rule found that is equally safe to remove: a row of the list.
struct ReclaimGroup: Identifiable {
    let ruleID: String
    let title: String
    let safe: Bool
    let items: [JunkItem]
    let bytes: Int64

    var id: String { ruleID + (safe ? "/safe" : "/look") }

    /// The one path, or the folder they are all in.
    var location: String {
        guard let first = items.first?.path else { return "" }
        guard items.count > 1 else { return first }
        var shared = (first as NSString).deletingLastPathComponent.split(separator: "/")
        for item in items.dropFirst() {
            let parts = item.path.split(separator: "/")
            while !parts.starts(with: shared) { shared.removeLast() }
        }
        return "/" + shared.joined(separator: "/")
    }

    static func make(from items: [JunkItem], safe isSafe: (JunkItem) -> Bool) -> [ReclaimGroup] {
        struct Key: Hashable { let rule: String, safe: Bool }
        return Dictionary(grouping: items) { Key(rule: $0.ruleID, safe: isSafe($0)) }
            .map { key, list in
                ReclaimGroup(
                    ruleID: key.rule, title: list.first?.ruleTitle ?? key.rule, safe: key.safe,
                    items: list, bytes: list.reduce(0) { $0 + $1.bytes }
                )
            }
            .sorted { ($0.bytes, $1.title) > ($1.bytes, $0.title) }
    }
}

/// The first screen: how much goes, what it is, and the button that does it.
struct CleanupHubScreen: View {
    @ObservedObject private var store = CleanupStore.shared
    @ObservedObject private var settings = SettingsStore.shared
    @ObservedObject private var trace = ScanTrace.shared
    @ObservedObject private var lab = RuleLab.shared
    @EnvironmentObject private var nav: Navigator
    @Environment(\.contentWidth) private var width
    @Environment(\.isCompactWidth) private var compact
    @State private var confirming = false
    /// Whether the small safe groups are listed one by one.
    @State private var unfolded = false

    private enum Phase { case idle, scanning, results, clear }

    private var phase: Phase {
        if store.scanState.isLoading { return .scanning }
        guard store.hasResults else { return .idle }
        return store.visibleItems.isEmpty ? .clear : .results
    }

    /// The list stands beside the wall where both can be read, below it otherwise.
    private var sideBySide: Bool { width >= 820 * min(1.2, max(1, Type.scale)) }
    /// What the page leaves between its margins.
    private var room: CGFloat { width - (compact ? 32 : 56) }
    private var listWidth: CGFloat { min(560, max(350, room * 0.44)) }
    /// As wide as its column, and no taller than can be seen whole.
    private func wallSide(in height: CGFloat) -> CGFloat {
        let column = sideBySide ? room - listWidth - 20 : room
        return min(720, max(300, sideBySide ? min(column, max(400, height - 320)) : column))
    }

    var body: some View {
        GeometryReader { proxy in
            let side = wallSide(in: proxy.size.height)
            ScreenScaffold("Cleanup", subtitle: "What can go, and what only you can judge", liveContent: false) {
                if phase == .scanning {
                    Button("Stop") { store.stopScan() }.buttonStyle(EditorialButtonStyle(kind: .secondary))
                } else if phase != .idle {
                    Button("Rescan") { store.scan() }.buttonStyle(EditorialButtonStyle(kind: .secondary))
                }
            } content: {
                VStack(alignment: .leading, spacing: 4) {
                    headline(side)
                    subline
                }
                if sideBySide {
                    HStack(alignment: .top, spacing: 20) {
                        VStack(alignment: .leading, spacing: 20) {
                            wall(side)
                            below
                        }
                        .frame(width: side)
                        panel
                    }
                } else {
                    wall(side)
                    panel
                    below
                }
            }
            // The page runs on under the button, which is always in reach.
            .safeAreaInset(edge: .bottom, spacing: 0) {
                footer
                    .modifier(Floating(radius: 24))
                    .padding(.horizontal, compact ? 12 : 24)
                    .padding(.bottom, 8)
            }
        }
        .background(Theme.paper)
    }

    private func wall(_ side: CGFloat) -> some View {
        ReclaimWall(tiles: tiles, side: side) { nav.push(.cleanup(CleanupModule.route(for: $0))) }
    }

    private var panel: some View {
        list
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(CardGround(radius: 20))
    }

    /// What changed since an earlier scan, and the places that scan leaves out.
    @ViewBuilder
    private var below: some View {
        if phase != .scanning {
            ScanChangesCard()
            DeepCleanPanel()
        }
    }

    private func headline(_ side: CGFloat) -> some View {
        // The free space moves without this screen being told, so it is read again now and then.
        TimelineView(.periodic(from: .now, by: phase == .idle ? 2 : 3600)) { _ in
            let size = min(44, max(30, side * 0.085))
            headlineText
                .font(Type.display(size))
                .tracking(size * -0.028)
                .foregroundStyle(Theme.ink)
                .monospacedDigit()
                .lineLimit(1)
                .minimumScaleFactor(0.5)
                .accessibilityAddTraits(.isHeader)
        }
    }

    private var headlineText: Text {
        switch phase {
        case .idle:
            let free = SystemMonitor.shared.latest.disk.available
            return (free > 0 && SystemMonitor.shared.latest.disk.usedFraction >= 0.85 ? Text(Format.bytes(free)).foregroundColor(Theme.danger) + Text(" free").foregroundColor(Theme.ink) : Text(free > 0 ? "\(Format.bytes(free)) free" : "Scan this Mac"))
        case .scanning: return Text("\(Format.bytes(store.totalBytes)) found")
        case .results:
            guard store.selectedBytes > 0 else { return Text("Nothing goes") }
            return Text(Format.bytes(store.selectedBytes)).foregroundColor(Theme.danger) + Text(" goes").foregroundColor(Theme.ink)
        case .clear: return Text("Nothing to clear").foregroundColor(Theme.success)
        }
    }

    /// What is not ticked and was never recommended: only a person can tell.
    private var unsure: Int64 {
        store.visibleItems.reduce(0) { $0 + (store.isRecommended($1) || store.selection.contains($1.path) ? 0 : $1.bytes) }
    }

    private var subline: some View {
        Group {
            switch phase {
            case .idle:
                Text("Red can usually go. ").foregroundColor(Theme.danger).fontWeight(.semibold)
                    + Text("Blue is yours to check. ").foregroundColor(Theme.accent).fontWeight(.semibold)
                    + Text("Scanning changes nothing.")
            case .scanning:
                if let started = store.scanStarted {
                    TimelineView(.periodic(from: started, by: 0.5)) { context in
                        Text("\(scanned) of \(store.progress.count) scanned. ").foregroundColor(Theme.ink).fontWeight(.semibold)
                            + Text("\(Format.duration(context.date.timeIntervalSince(started))) so far. Scanning changes nothing.")
                    }
                }
            case .results:
                Text(settings.permanentDelete ? "Red will be deleted. " : "Red moves to the Trash. ").foregroundColor(Theme.danger).fontWeight(.semibold)
                    + Text("Blue stays").foregroundColor(Theme.accent).fontWeight(.semibold)
                    + Text(unsure > 0 ? ", \(Format.bytes(unsure)) of it needs a look." : ".")
            case .clear:
                Text("No junk found with the current options. ").foregroundColor(Theme.ink).fontWeight(.semibold)
                    + Text("Lower the minimum size in Options to see more.")
            }
        }
        .font(Type.text(15))
        .foregroundColor(Theme.muted)
        .fixedSize(horizontal: false, vertical: true)
    }

    private var scanned: Int { store.progress.filter { $0.phase == .done }.count }

    private var tiles: [ReclaimTile] {
        switch phase {
        case .idle, .clear:
            return Self.standing(store.settings.enabledCategories).map { ReclaimTile(category: $0, note: phase == .clear ? "Nothing found" : "Not scanned", clear: phase == .clear, hint: phase == .idle) }
        case .scanning:
            let rows = Dictionary(uniqueKeysWithValues: store.progress.map { ($0.category, $0) })
            return Self.standing(store.progress.map(\.category)).map { category in
                let row = rows[category]
                switch row?.phase {
                case .done: return ReclaimTile(category: category, bytes: row?.bytes ?? 0, hint: true)
                case .scanning: return ReclaimTile(category: category, note: "Scanning…", hint: true)
                default: return ReclaimTile(category: category, note: "Waiting", waiting: true)
                }
            }
        case .results:
            let selection = store.selection
            return store.tallies(store.visibleItems)
                .filter { $0.bytes > 0 }
                .sorted { $0.bytes > $1.bytes }
                .map { tally in
                    ReclaimTile(
                        category: tally.category, bytes: tally.bytes,
                        selected: store.items(in: tally.category).reduce(0) { $0 + (selection.contains($1.path) ? $1.bytes : 0) }
                    )
                }
        }
    }

    /// Before sizes are known the wall keeps one order, the usual one for a developer's disk.
    private static func standing(_ categories: [JunkCategory]) -> [JunkCategory] {
        let usual: [JunkCategory] = [.dev, .ai, .large, .trash, .system, .browser, .updates]
        return usual.filter(categories.contains)
    }

    // MARK: The list

    @ViewBuilder
    private var list: some View {
        VStack(alignment: .leading, spacing: 26) {
            if case .failed(let message) = store.scanState {
                ErrorPanel(message: message) { store.scan() }
            }
            if let failure = lab.failure {
                ErrorPanel(message: "The cleanup rules could not be read. " + failure, retry: lab.retrying ? nil : { lab.retry() })
            }
            switch phase {
            case .idle: coverage
            case .scanning: scanning
            case .results: checklist
            case .clear: coverage
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var coverage: some View {
        let enabled = store.settings.enabledCategories
        return ReclaimSection(title: phase == .clear ? "What was scanned" : "What gets scanned", detail: "Every category") {
            ForEach(JunkCategory.allCases, id: \.self) { category in
                let on = enabled.contains(category)
                HStack(alignment: .top, spacing: 12) {
                    CategoryArtwork(category: category)
                        .fill(on ? (phase == .clear ? Theme.success : (category.usuallyGoes ? Theme.red : Theme.blue)) : Theme.lineStrong)
                        .frame(width: 26, height: 20)
                        .padding(.top, 1)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(category.title + (on ? "" : " (off in Options)")).font(Type.text(14, weight: .semibold)).foregroundStyle(on ? Theme.ink : Theme.muted)
                        Text(CleanupText.blurb(category)).font(Type.text(12)).foregroundStyle(Theme.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 9)
                .overlay(alignment: .bottom) { Hairline() }
                .accessibilityElement(children: .combine)
            }
        }
    }

    private var scanning: some View {
        VStack(alignment: .leading, spacing: 26) {
            ReclaimSection(title: "Scanning", detail: "\(scanned) of \(store.progress.count)") {
                ForEach(store.progress) { row in progressRow(row) }
            }
        }
    }

    private func progressRow(_ row: CleanupCategoryProgress) -> some View {
        HStack(spacing: 12) {
            CategoryArtwork(category: row.category)
                .fill(row.phase == .pending ? Theme.lineStrong : (row.category.usuallyGoes ? Theme.red : Theme.blue))
                .frame(width: 26, height: 20)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(row.category.title).font(Type.text(14, weight: .semibold)).foregroundStyle(row.phase == .pending ? Theme.muted : Theme.ink)
                Group {
                    switch row.phase {
                    case .pending: Text("Waiting")
                    case .scanning: Text("Scanning…")
                    case .done: Text("\(Format.count(row.items)) items, \(Format.count(row.files)) files")
                    }
                }
                .font(Type.text(12)).foregroundStyle(Theme.muted)
            }
            Spacer(minLength: 8)
            switch row.phase {
            case .pending: EmptyView()
            case .scanning: ProgressView().controlSize(.small)
            case .done: Text(Format.bytes(row.bytes)).font(Type.number(14, weight: .bold)).foregroundStyle(Theme.ink)
            }
        }
        .frame(minHeight: 44)
        .overlay(alignment: .bottom) { Hairline() }
        .accessibilityElement(children: .combine)
    }

    private var checklist: some View {
        let groups = ReclaimGroup.make(from: store.visibleItems, safe: store.isRecommended)
        let safe = groups.filter(\.safe), look = groups.filter { !$0.safe }
        // The small safe ones are folded, so what needs a look is in sight too.
        let fold = look.isEmpty || safe.count <= 6 ? safe.count : 5
        return VStack(alignment: .leading, spacing: 30) {
            if !safe.isEmpty { section("Safe to delete", safe, showing: fold) }
            if !look.isEmpty { section("Needs a look", look) }
        }
    }

    private func section(_ title: String, _ groups: [ReclaimGroup], showing: Int = .max) -> some View {
        let count = groups.reduce(0) { $0 + $1.items.count }
        let bytes = groups.reduce(0) { $0 + $1.bytes }
        return ReclaimSection(title: title, detail: "\(Format.count(count)) items, \(Format.bytes(bytes))") {
            LazyVStack(spacing: 0) {
                ForEach(unfolded ? groups[...] : groups.prefix(showing)) { group in
                    ReclaimRow(
                        group: group,
                        picked: group.items.reduce(0) { $0 + (store.selection.contains($1.path) ? 1 : 0) },
                        locked: store.cleaning,
                        toggle: { all in all ? store.deselect(group.items) : store.select(group.items) },
                        open: {
                            if group.items.count == 1, let item = group.items.first {
                                nav.push(.cleanup(.itemDetail(item.path)))
                            } else {
                                nav.push(.cleanup(.ruleGroup(group.ruleID)))
                            }
                        }
                    )
                }
                if groups.count > showing {
                    let rest = groups.dropFirst(showing).flatMap(\.items)
                    ReclaimFold(
                        count: groups.count - showing, bytes: rest.reduce(0) { $0 + $1.bytes },
                        picked: rest.filter { store.selection.contains($0.path) }.count, of: rest.count,
                        open: unfolded
                    ) { unfolded.toggle() }
                }
            }
        }
    }

    // MARK: The button

    private var footer: some View {
        HStack(alignment: .center, spacing: 20) {
            switch phase {
            case .idle, .clear:
                Text(lastScan + "You choose what goes after the scan.")
                    .font(Type.text(13)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                Button(phase == .clear ? "Scan again" : "Scan this Mac") { store.scan() }
                    .buttonStyle(EditorialButtonStyle(kind: .primary, large: true))
                    .keyboardShortcut(.defaultAction)
                    .fixedSize()
            case .scanning:
                Text("What is found so far is kept if you stop.")
                    .font(Type.text(13)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                Button("Stop") { store.stopScan() }
                    .buttonStyle(EditorialButtonStyle(kind: .secondary, large: true))
                    .fixedSize()
            case .results:
                consequence
                Spacer(minLength: 0)
                if store.cleaning { ProgressView().controlSize(.small) }
                Button(actionTitle) { confirming = true }
                    .buttonStyle(EditorialButtonStyle(kind: .destructive, large: true))
                    .keyboardShortcut(.delete, modifiers: .command)
                    .disabled(store.selectedItems.isEmpty || store.cleaning)
                    .fixedSize()
                    .help("\(actionTitle) (⌘⌫)")
                    .confirmationDialog(actionTitle + "?", isPresented: $confirming) {
                        Button(actionTitle, role: .destructive) { clean() }
                        Button("Cancel", role: .cancel) {}
                    } message: {
                        Text("\(Format.count(store.selectedItems.count)) items. " + store.confirmMessage)
                    }
            }
        }
        .padding(.leading, 22)
        .padding(.trailing, 12)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity)
    }

    private var lastScan: String {
        guard let last = store.scanLog.first else { return "" }
        return "Last scan \(Format.relative(last.date)) found \(Format.bytes(last.bytes)). "
    }

    private var actionTitle: String {
        if store.cleaning { return settings.permanentDelete ? "Deleting…" : "Moving…" }
        let amount = Format.bytes(store.selectedBytes)
        return settings.permanentDelete ? "Delete \(amount)" : "Move \(amount) to Trash"
    }

    private var consequence: some View {
        Button {
            Navigator.shared.go(.settings, .settings(.general))
        } label: {
            VStack(alignment: .leading, spacing: 1) {
                Text(settings.permanentDelete ? "Deleted permanently" : "Moved to the Trash")
                    .font(Type.text(14, weight: .bold)).foregroundStyle(Theme.ink)
                TimelineView(.periodic(from: .now, by: 5)) { _ in
                    Text(settings.permanentDelete ? spaceLeft : "Space returns when the Trash is emptied.")
                }
                    .font(Type.text(13)).foregroundStyle(Theme.muted)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Change this in Settings, General")
    }

    /// About, because files that share their blocks free less than they measure.
    private var spaceLeft: String {
        let free = SystemMonitor.shared.latest.disk.available
        guard free > 0, store.selectedBytes > 0 else { return "Nothing is ticked." }
        return "Leaves about \(Format.bytes(free + store.selectedBytes)) free."
    }

    private func clean() {
        let targets = store.selectedItems
        Task {
            await store.clean(targets, title: "Clean selection")
            nav.push(.cleanup(.cleanResult))
        }
    }

}

/// A heavy heading on a rule, with what it amounts to at the far end.
private struct ReclaimSection<Content: View>: View {
    let title: String
    let detail: String
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline) {
                Text(title).font(Type.text(16, weight: .bold)).foregroundStyle(Theme.ink).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 8)
                Text(detail).font(Type.number(14, weight: .medium)).foregroundStyle(Theme.muted).lineLimit(1)
            }
            .padding(.bottom, 7)
            content()
        }
    }
}

/// The small groups of a section as one line that opens.
private struct ReclaimFold: View {
    let count: Int
    let bytes: Int64
    let picked: Int
    let of: Int
    let open: Bool
    let toggle: () -> Void
    @State private var hovering = false

    private var state: String {
        picked == of ? "all ticked" : (picked == 0 ? "none ticked" : "\(Format.count(picked)) of \(Format.count(of)) items ticked")
    }

    var body: some View {
        Button(action: toggle) {
            HStack(spacing: 12) {
                Image(systemName: open ? "chevron.up" : "chevron.down")
                    .font(.system(size: 11, weight: .semibold))
                    .frame(width: 16)
                Text(open ? "Show fewer" : "\(Format.count(count)) smaller, \(state)").font(Type.text(14, weight: .semibold))
                Spacer(minLength: 8)
                if !open { Text(Format.bytes(bytes)).font(Type.number(14, weight: .bold)).padding(.trailing, 28) }
            }
            .foregroundStyle(Theme.ink)
            .frame(minHeight: 46)
            .background(Box().fill(hovering ? Theme.hover : .clear).padding(.horizontal, -8))
            .overlay(alignment: .bottom) { Hairline() }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

/// One rule's findings: tick it and it goes.
private struct ReclaimRow: View {
    let group: ReclaimGroup
    let picked: Int
    let locked: Bool
    /// Told whether everything in the group is ticked now.
    let toggle: (Bool) -> Void
    let open: () -> Void
    @State private var hovering = false

    private var all: Bool { picked == group.items.count }

    var body: some View {
        HStack(spacing: 0) {
            Button { toggle(all) } label: {
                HStack(spacing: 12) {
                    box
                    VStack(alignment: .leading, spacing: 1) {
                        Text(group.title).font(Type.text(14, weight: .semibold)).foregroundStyle(Theme.ink).lineLimit(1)
                        Text(Format.abbreviated(group.location)).font(Type.mono(11)).foregroundStyle(Theme.muted)
                            .lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: 8)
                    VStack(alignment: .trailing, spacing: 1) {
                        Text(Format.bytes(group.bytes)).font(Type.number(14, weight: .bold)).foregroundStyle(Theme.ink)
                        if group.items.count > 1 {
                            Text(picked > 0 && !all ? "\(Format.count(picked)) of \(Format.count(group.items.count))" : "\(Format.count(group.items.count)) items")
                                .font(Type.number(11)).foregroundStyle(Theme.muted)
                        }
                    }
                    .fixedSize()
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(locked)
            .accessibilityLabel("\(group.title), \(Format.bytes(group.bytes))")
            .accessibilityValue(all ? "Selected" : (picked > 0 ? "\(picked) of \(group.items.count) selected" : "Not selected"))
            Button(action: open) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(hovering ? Theme.ink : Theme.faint)
                    .frame(width: 28, height: 40)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("See what is in it")
            .accessibilityLabel("Details of \(group.title)")
        }
        .frame(minHeight: 46)
        .background(Box().fill(hovering ? Theme.hover : .clear).padding(.horizontal, -8))
        .overlay(alignment: .bottom) { Hairline() }
        .onHover { hovering = $0 }
    }

    private var box: some View {
        ZStack {
            Box().fill(picked > 0 ? Theme.red : .clear)
            Box().strokeBorder(picked > 0 ? Theme.red : (hovering ? Theme.ink : Theme.lineStrong), lineWidth: 1.5)
            if picked > 0 {
                Image(systemName: all ? "checkmark" : "minus")
                    .font(.system(size: 9, weight: .heavy))
                    .foregroundStyle(Theme.onRed)
            }
        }
        .frame(width: 16, height: 16)
    }
}
