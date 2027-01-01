import AppKit
import MacLeanCore
import SwiftUI

// MARK: - Snapshots

struct PerformanceSnapshotsScreen: View {
    @ObservedObject private var store = PerformanceStore.shared
    @State private var selected: Set<String> = []

    private static func purgeable(_ source: LiveSource) -> Int64 {
        max(0, source.s.disk.availableImportant - source.s.disk.available)
    }

    var body: some View {
        ScreenScaffold("Local Snapshots", subtitle: "Hourly Time Machine copies kept on this Mac") {
            RefreshLine(state: store.snapshotState) { Task { await store.loadSnapshots() } }
        } content: {
            TileGrid {
                StatTile(label: "Snapshots", value: Format.count(store.snapshots.count), icon: "clock.arrow.circlepath")
                StatTile(label: "Oldest", value: store.snapshots.last?.date.map { Format.relative($0) } ?? "—",
                         detail: Format.date(store.snapshots.last?.date), icon: "calendar")
                StatTile(label: "Newest", value: store.snapshots.first?.date.map { Format.relative($0) } ?? "—",
                         detail: Format.date(store.snapshots.first?.date), icon: "calendar.badge.clock")
                LiveStatTile(
                    label: "Free space", icon: "internaldrive",
                    liveTint: Levels.disk, value: { Format.bytes($0.s.disk.available) }, detail: { "\(Format.bytes($0.s.disk.total)) total" }
                )
                LiveStatTile(
                    label: "Purgeable", icon: "arrow.3.trianglepath",
                    liveTint: { Self.purgeable($0) > 0 ? Theme.accent : Theme.ink },
                    value: { Format.bytes(Self.purgeable($0)) }, detail: { _ in "incl. snapshots & caches" }
                )
            }

            Card {
                HStack(spacing: 10) {
                    Image(systemName: "info.circle").foregroundStyle(Theme.info)
                    Text("Deleting needs your administrator password. Backups on external disks are untouched.")
                        .font(Type.text(11)).foregroundStyle(Theme.muted)
                    Spacer()
                    NavRow(icon: "scissors", title: "Thin snapshots", subtitle: "reclaim up to 10 GB", route: .performance(.thinSnapshots))
                        .flexibleWidth(260)
                }
            }

            FailureList(failures: store.lastFailures)

            switch store.snapshotState {
            case .idle, .loading:
                LoadingPanel(text: "Reading snapshots…")
            case .failed(let message):
                ErrorPanel(message: message) { Task { await store.loadSnapshots() } }
            case .loaded:
                if store.snapshots.isEmpty {
                    EmptyPanel(icon: "checkmark.seal", title: "No local snapshots", message: "The startup disk has no Time Machine local snapshots.")
                } else {
                    Card("Snapshots", trailing: "newest first") {
                        VStack(spacing: 0) {
                            ForEach(store.snapshots) { snap in
                                CheckRow(isOn: Binding(get: { selected.contains(snap.id) }, set: { on in
                                    if on { selected.insert(snap.id) } else { selected.remove(snap.id) }
                                }), title: Format.date(snap.date), subtitle: snap.name,
                                         value: snap.date.map { Format.relative($0) },
                                         badge: PerformanceShell.isSafeToken(snap.dateToken) ? nil : "unparsed")
                            }
                        }
                    }
                    let chosen = store.snapshots.filter { selected.contains($0.id) }
                    SelectionBar(selectedCount: chosen.count, totalCount: store.snapshots.count, selectedBytes: 0,
                                 actionTitle: "Delete Snapshots",
                                 confirmMessage: "Deleted snapshots cannot be restored.",
                                 busy: store.busy,
                                 onSelectAll: { selected = Set(store.snapshots.map(\.id)) },
                                 onSelectNone: { selected = [] }) {
                        Task {
                            _ = await store.deleteSnapshots(chosen)
                            selected = []
                        }
                    }
                }
            }
        }
        .onAppear { store.loadSnapshotsIfNeeded() }
    }
}
