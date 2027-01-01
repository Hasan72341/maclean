import MacLeanCore
import SwiftUI

// MARK: - What a scan remembers

/// How much one rule found in one scan.
struct RuleSize: Codable, Equatable, Sendable {
    var title: String
    var category: JunkCategory
    var bytes: Int64
    /// Sizing did not reach everything, so `bytes` says too little.
    var partial: Bool

    /// Sizes per rule, by rule id.
    static func measure(_ items: [JunkItem]) -> [String: RuleSize] {
        var sizes: [String: RuleSize] = [:]
        for item in items {
            sizes[item.ruleID, default: RuleSize(title: item.ruleTitle, category: item.category, bytes: 0, partial: false)].bytes += item.bytes
            if item.partial == true { sizes[item.ruleID]?.partial = true }
        }
        return sizes
    }
}

/// What a scan was asked to look for. Two scans are only comparable where both
/// looked, and only when both used the same limits.
struct ScanScope: Codable, Equatable, Sendable {
    var categories: [JunkCategory]
    var minBytes: Int64
    var largeBytes: Int64
}

// MARK: - The difference between two scans

/// What grew and what went between an earlier scan and the newest one.
struct ScanChanges {
    struct Row: Identifiable, Equatable {
        let ruleID: String
        let title: String
        let category: JunkCategory
        let now: Int64
        let delta: Int64
        var id: String { ruleID }
    }

    /// Smaller differences are noise: a log line, a cookie.
    static let noise: Int64 = 1_000_000

    /// Growth first, the largest on top, then what went.
    let rows: [Row]
    let grown: Int64
    let gone: Int64
    var net: Int64 { grown - gone }

    /// Nil when the two cannot be compared fairly.
    init?(from old: CleanupScanRecord, to new: CleanupScanRecord) {
        guard let before = old.left ?? old.sizes, let after = new.left ?? new.sizes,
              let was = old.scope, let scope = new.scope,
              was.minBytes == scope.minBytes, was.largeBytes == scope.largeBytes else { return nil }
        let both = Set(was.categories).intersection(scope.categories)
        guard !both.isEmpty else { return nil }
        var rows: [Row] = []
        for id in Set(before.keys).union(after.keys) {
            guard let known = after[id] ?? before[id], both.contains(known.category),
                  before[id]?.partial != true, after[id]?.partial != true else { continue }
            let now = after[id]?.bytes ?? 0
            let delta = now - (before[id]?.bytes ?? 0)
            guard abs(delta) >= Self.noise else { continue }
            rows.append(Row(ruleID: id, title: known.title, category: known.category, now: now, delta: delta))
        }
        self.rows = rows.sorted {
            if ($0.delta > 0) != ($1.delta > 0) { return $0.delta > 0 }
            return abs($0.delta) == abs($1.delta) ? $0.title < $1.title : abs($0.delta) > abs($1.delta)
        }
        grown = rows.reduce(0) { $0 + max(0, $1.delta) }
        gone = rows.reduce(0) { $0 + max(0, -$1.delta) }
    }

    /// The scans the newest can be compared with, newest first. Of several in a
    /// row with the same result only the oldest is kept: it says the most.
    static func baselines(in log: [CleanupScanRecord]) -> [CleanupScanRecord] {
        guard let newest = log.first else { return [] }
        var kept: [CleanupScanRecord] = []
        for record in log.dropFirst() where ScanChanges(from: record, to: newest) != nil {
            if let last = kept.last, last.left == nil, record.left == nil,
               ScanChanges(from: record, to: last)?.rows.isEmpty == true {
                kept[kept.count - 1] = record
            } else {
                kept.append(record)
            }
        }
        return kept
    }

    /// The latest scan after which something changed, else the oldest one.
    static func usual(_ baselines: [CleanupScanRecord], newest: CleanupScanRecord) -> CleanupScanRecord? {
        baselines.first { ScanChanges(from: $0, to: newest)?.rows.isEmpty == false } ?? baselines.last
    }
}

// MARK: - The card

/// What grew since an earlier scan, or came back after a cleanup. Every row
/// opens the folders behind it.
struct ScanChangesCard: View {
    @ObservedObject private var store = CleanupStore.shared
    @EnvironmentObject private var nav: Navigator
    /// The scan the person chose to compare with.
    @State private var chosen: UUID?
    @State private var unfolded = false
    private static let few = 5

    var body: some View {
        if let newest = store.scanLog.first {
            let baselines = ScanChanges.baselines(in: store.scanLog)
            let base = baselines.first { $0.id == chosen } ?? ScanChanges.usual(baselines, newest: newest)
            Card {
                if let base, let changes = ScanChanges(from: base, to: newest) {
                    header(changes, base: base, baselines: baselines)
                    list(changes)
                } else {
                    Text("What changed").font(Type.text(14, weight: .bold)).foregroundStyle(Theme.ink)
                    Text("After your next scan, this shows which folders grew and what came back after a cleanup.")
                        .font(Type.text(13)).foregroundStyle(Theme.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    private func header(_ changes: ScanChanges, base: CleanupScanRecord, baselines: [CleanupScanRecord]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(headline(changes, base: base))
                .font(Type.display(24)).tracking(-0.4).foregroundStyle(Theme.ink)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 4) {
                Text("Since").font(Type.text(13)).foregroundStyle(Theme.muted)
                if baselines.count > 1 {
                    Menu {
                        ForEach(baselines.prefix(12)) { record in
                            Button { chosen = record.id; unfolded = false } label: {
                                if record.id == base.id { Image(systemName: "checkmark") }
                                Text("\(Self.name(record)), \(Format.bytes(record.found))")
                            }
                        }
                    } label: {
                        Text(Self.name(base)).font(Type.text(13, weight: .semibold))
                    }
                    .menuStyle(.borderlessButton).fixedSize().tint(Theme.ink)
                    .accessibilityLabel("Compare with another scan")
                    .accessibilityValue(Self.name(base))
                } else {
                    Text(Self.name(base)).font(Type.text(13, weight: .semibold)).foregroundStyle(Theme.ink)
                }
            }
        }
    }

    @ViewBuilder
    private func list(_ changes: ScanChanges) -> some View {
        let peak = changes.rows.map { abs($0.delta) }.max() ?? 1
        // One row more takes no more room than the button that would hide it.
        let folds = changes.rows.count > Self.few + 1
        let shown = unfolded || !folds ? changes.rows[...] : changes.rows.prefix(Self.few)
        if !shown.isEmpty {
            VStack(spacing: 0) {
                ForEach(shown) { row in
                    ScanChangeRow(row: row, share: Double(abs(row.delta)) / Double(peak)) {
                        open(row)
                    }
                }
            }
            if folds {
                Button(unfolded ? "Show fewer" : "Show \(changes.rows.count - Self.few) more") { unfolded.toggle() }
                    .buttonStyle(EditorialButtonStyle(kind: .inline))
            }
        }
    }

    private func headline(_ changes: ScanChanges, base: CleanupScanRecord) -> String {
        if changes.rows.isEmpty { return "Nothing grew" }
        if changes.grown == 0 { return "\(Format.bytes(changes.gone)) gone" }
        let grew = "\(Format.bytes(changes.grown)) \(base.left == nil ? "grew" : "came back")"
        return changes.gone == 0 ? grew : "\(grew), \(Format.bytes(changes.gone)) gone"
    }

    /// The folders if this scan still holds them, else the rule that finds them.
    private func open(_ row: ScanChanges.Row) {
        nav.push(.cleanup(store.items(rule: row.ruleID).isEmpty ? .ruleDetail(row.ruleID) : .ruleGroup(row.ruleID)))
    }

    /// "today at 15:27", or "the cleanup today at 15:27".
    static func name(_ record: CleanupScanRecord) -> String {
        let calendar = Calendar.current
        let date = record.cleaned ?? record.date
        let day = calendar.isDateInToday(date) ? "today"
            : calendar.isDateInYesterday(date) ? "yesterday"
            : date.formatted(.dateTime.day().month(.abbreviated))
        let time = "\(day) at \(date.formatted(date: .omitted, time: .shortened))"
        return record.left == nil ? time : "the cleanup \(time)"
    }
}

private struct ScanChangeRow: View {
    let row: ScanChanges.Row
    let share: Double
    let open: () -> Void
    @State private var hovering = false

    private var grew: Bool { row.delta > 0 }
    /// Red from a gigabyte on, blue below it, green for space that came free.
    private var tint: Color { grew ? (row.delta >= 1_000_000_000 ? Theme.danger : Theme.accent) : Theme.success }
    private var change: String { (grew ? "+" : "−") + Format.bytes(abs(row.delta)) }

    var body: some View {
        Button(action: open) {
            HStack(spacing: 12) {
                CategoryArtwork(category: row.category)
                    .fill(tint)
                    .frame(width: 24, height: 19)
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(row.title).font(Type.text(14, weight: .semibold)).foregroundStyle(Theme.ink).lineLimit(1)
                        Spacer(minLength: 8)
                        Text(row.now > 0 ? "now \(Format.bytes(row.now))" : "all gone").font(Type.number(12)).foregroundStyle(Theme.muted)
                        Text(change).font(Type.number(14, weight: .bold)).foregroundStyle(tint)
                            .frame(minWidth: 78, alignment: .trailing)
                    }
                    GeometryReader { proxy in
                        Box().fill(tint).frame(width: max(2, proxy.size.width * share))
                    }
                    .frame(height: 4)
                }
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(hovering ? Theme.ink : Theme.faint)
            }
            .padding(.vertical, 10)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(Box().fill(hovering ? Theme.hover : .clear).padding(.horizontal, -8))
        .overlay(alignment: .bottom) { Hairline() }
        .onHover { hovering = $0 }
        .accessibilityElement(children: .ignore)
        .accessibilityAddTraits(.isButton)
        .accessibilityLabel("\(row.title), \(grew ? "grew by" : "shrank by") \(Format.bytes(abs(row.delta))), now \(Format.bytes(row.now))")
        .accessibilityAction(.default, open)
    }
}
