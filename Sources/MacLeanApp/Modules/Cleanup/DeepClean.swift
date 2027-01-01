import MacLeanCore
import SwiftUI

/// The places a normal scan leaves out: each with what it holds, on the
/// Cleanup overview and on Deep Clean.
struct DeepCleanPanel: View {
    /// On the overview the panel has its own title and button.
    var titled = true
    @ObservedObject private var store = ProtectionStore.shared
    @ObservedObject private var cleanup = CleanupStore.shared

    private struct Place: Identifiable {
        let route: Route
        let title: String
        let detail: String
        let bytes: Int64?
        let state: LoadState

        var id: String { title }
        var value: String? {
            if state.isLoading { return "Scanning…" }
            if case .failed = state { return "Couldn't check" }
            return bytes.map { Format.bytes($0) }
        }
    }

    private var places: [Place] {
        let folders = store.folders
        return [
            .init(route: .protection(.mailTrash), title: "Mail Trash", detail: "Deleted messages still on disk",
                  bytes: store.mail?.totalBytes, state: store.mailState),
            .init(route: .protection(.photosDuplicates), title: "Photos Duplicates", detail: "The same photo more than once",
                  bytes: store.photos?.wastedBytes, state: store.photosState),
            .init(route: .protection(.documentVersions), title: "Document Versions", detail: "Old autosaved copies",
                  bytes: store.documents?.selectedBytes, state: store.documentsState),
            .init(route: .protection(.deletedUsers), title: "Deleted Users", detail: "Left by accounts you removed",
                  bytes: folders.map { $0.deletedUsers.reduce(0) { $0 + $1.bytes } }, state: store.foldersState),
            .init(route: .protection(.systemCaches), title: "System Caches & Logs", detail: "Needs your administrator password",
                  bytes: folders.map { $0.systemCaches.reduce(0) { $0 + $1.bytes } }, state: store.foldersState),
        ]
    }

    /// How much was found, once something is known.
    static func summary(_ store: ProtectionStore) -> String? {
        let folders = store.folders.map { ($0.deletedUsers + $0.systemCaches).reduce(0) { $0 + $1.bytes } }
        let known = [store.mail?.totalBytes, store.photos?.wastedBytes, store.documents?.selectedBytes, folders].compactMap { $0 }
        return known.isEmpty ? nil : "\(Format.bytes(known.reduce(0, +))) a normal scan leaves out"
    }

    var body: some View {
        let summary = Self.summary(store)
        Card {
            if titled {
                HStack(alignment: .center, spacing: 12) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Deep Clean").font(Type.text(16, weight: .bold)).foregroundStyle(Theme.ink).accessibilityAddTraits(.isHeader)
                        Text(summary ?? "Space a normal scan leaves out")
                            .font(Type.text(12)).foregroundStyle(Theme.muted)
                    }
                    Spacer(minLength: 8)
                    if store.deepState.isLoading {
                        ProgressView().controlSize(.small)
                    } else {
                        Button(summary == nil ? "Scan" : "Rescan") { Task { await store.runDeepScan() } }
                            .buttonStyle(EditorialButtonStyle(kind: .secondary))
                    }
                }
            }
            VStack(spacing: 8) {
                ForEach(places) { place in
                    NavRow(icon: "", title: place.title, subtitle: place.detail, value: place.value, route: place.route)
                }
                NavRow(icon: "", title: "Administrator Items", subtitle: "Cleanup places only an administrator can empty",
                       value: cleanup.rootEstimates.isEmpty ? nil : Format.bytes(cleanup.rootEstimates.filter(\.readable).reduce(0) { $0 + $1.bytes }),
                       route: .cleanup(.rootItems))
            }
        }
    }
}

struct DeepCleanScreen: View {
    @ObservedObject private var store = ProtectionStore.shared

    var body: some View {
        ScreenScaffold("Deep Clean", subtitle: DeepCleanPanel.summary(store) ?? "Space a normal scan leaves out") {
            RefreshLine(state: store.deepState) { Task { await store.runDeepScan() } }
        } content: {
            DeepCleanPanel(titled: false)
            if unread {
                Text("Some places could not be read, so there may be more than is shown.")
                    .font(Type.text(12)).foregroundStyle(Theme.muted)
            }
        }
        // Not ended when a row is opened while the rest is still being scanned.
        .onAppear { if store.deepState == .idle { Task { await store.runDeepScan() } } }
    }

    private var unread: Bool {
        store.folders?.errors.isEmpty == false || store.mail?.error != nil || store.photos?.error != nil || store.documents?.error != nil
    }
}
