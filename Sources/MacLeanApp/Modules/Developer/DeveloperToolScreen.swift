import MacLeanCore
import SwiftUI

/// One toolchain — Xcode, Android Studio, package caches, editors, Docker —
/// with everything it keeps on disk, grouped the way the tool thinks of it.
struct DeveloperToolScreen: View {
    @ObservedObject private var settings = SettingsStore.shared
    let toolID: String
    @ObservedObject private var store = DeveloperStore.shared
    @State private var failures: [(path: String, reason: String)] = []
    @State private var collapsed = Set<String>()

    var body: some View {
        let info = DeveloperModule.info(toolID)
        let tool = store.tool(toolID)
        ScreenScaffold(info?.name ?? toolID, subtitle: subtitle(tool)) {
            RefreshLine(state: store.state, disabled: store.busy) { Task { await store.load() } }
        } content: {
            if let tool {
                content(tool)
            } else if store.state.isLoading || store.state == .idle {
                LoadingPanel(text: "Measuring \(info?.name ?? toolID)…", detail: "Sizes every cache, build folder and device image")
            } else if case .failed(let message) = store.state {
                ErrorPanel(message: message) { Task { await store.load() } }
            } else {
                EmptyPanel(icon: info?.icon ?? "hammer", title: "Nothing from \(info?.name ?? toolID) on this Mac",
                           message: "Nothing it leaves behind was found in the usual places.")
            }
        }
        .onAppear { store.loadIfNeeded() }
    }

    private func subtitle(_ tool: DevTool?) -> String {
        let summary = DeveloperModule.summary(toolID)
        guard let tool, let version = tool.version else { return summary }
        return "\(summary) · version \(version)"
    }

    @ViewBuilder
    private func content(_ tool: DevTool) -> some View {
        let removable = store.items(in: tool)
        let chosen = removable.filter { store.selection.contains($0.item.key) }
        TileGrid {
            StatTile(label: "On disk", value: Format.bytes(tool.bytes), detail: "\(Format.count(tool.groups.reduce(0) { $0 + $1.items.count })) items", icon: "internaldrive")
            StatTile(label: "Safe to remove", value: Format.bytes(tool.reclaimable), detail: "comes back when needed", tint: Theme.success, icon: "checkmark.seal")
            StatTile(label: "Selected", value: Format.bytes(chosen.reduce(0) { $0 + $1.item.bytes }), detail: "\(chosen.count) of \(removable.count)", tint: Theme.accent, icon: "checklist")
            if tool.running {
                StatTile(label: "Status", value: "Running", detail: "items in use are left alone", tint: Theme.warning, icon: "bolt.horizontal")
            }
        }
        if tool.running {
            Card {
                Label("\(tool.name) is running: quit it first to free the most space.", systemImage: "exclamationmark.triangle")
                    .font(Type.text(12)).foregroundStyle(Theme.warning).fixedSize(horizontal: false, vertical: true)
            }
        }
        ForEach(tool.groups) { group in
            groupCard(group)
        }
        FailureList(failures: failures)
        if !removable.isEmpty {
            SelectionBar(
                selectedCount: chosen.count, totalCount: removable.count,
                selectedBytes: chosen.reduce(0) { $0 + $1.item.bytes },
                actionTitle: chosen.contains { $0.group.action == "simulator" } ? "Remove Selected" : settings.removal.actionTitle,
                confirmMessage: confirmMessage(chosen.map(\.group)),
                busy: store.busy,
                onSelectAll: { store.selection.formUnion(removable.map(\.item.key)) },
                onSelectNone: { store.selection.subtract(removable.map(\.item.key)) }
            ) {
                Task { failures = await store.clean(tool).failed.map { ($0.path, $0.reason) } }
            }
        }
    }

    private func confirmMessage(_ groups: [DevGroup]) -> String {
        var parts = ["The selected items \(settings.removal.verbPlural). Tools recreate caches and build folders."]
        if groups.contains(where: { $0.action == "simulator" }) {
            parts.append("Selected simulators are deleted with simctl, along with their apps and data.")
        }
        if groups.contains(where: { $0.id == "emulators" }) {
            parts.append("Selected emulators lose their apps and data.")
        }
        return parts.joined(separator: " ")
    }

    @ViewBuilder
    private func groupCard(_ group: DevGroup) -> some View {
        let keys = group.items.map(\.key)
        let picked = keys.filter { store.selection.contains($0) }.count
        let open = !collapsed.contains(group.id)
        Card(group.title, trailing: Format.bytes(group.bytes)) {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 14) {
                    Text(group.detail).font(Type.text(12)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                    Spacer()
                    if group.removable && group.items.count > 1 {
                        Button(picked == keys.count ? "Select none" : "Select all") {
                            if picked == keys.count { store.selection.subtract(keys) } else { store.selection.formUnion(keys) }
                        }
                        .buttonStyle(EditorialButtonStyle(kind: .inline))
                    }
                    if group.items.count > 8 {
                        Button(open ? "Hide" : "Show \(group.items.count)") {
                            if open { collapsed.insert(group.id) } else { collapsed.remove(group.id) }
                        }
                        .buttonStyle(EditorialButtonStyle(kind: .inline))
                    }
                }
                if open {
                    ForEach(group.items, id: \.key) { item in
                        CheckRow(
                            isOn: Binding(
                                get: { store.selection.contains(item.key) },
                                set: { on in if on { store.selection.insert(item.key) } else { store.selection.remove(item.key) } }
                            ),
                            title: item.name,
                            subtitle: itemSubtitle(item),
                            value: Format.bytes(item.bytes),
                            badge: badge(item),
                            badgeTint: item.note?.localizedCaseInsensitiveContains("running") == true ? Theme.warning : Theme.muted,
                            selectable: group.removable,
                            onReveal: store.existing.contains(item.path) ? { EngineActions.reveal(item.path) } : nil
                        )
                    }
                }
            }
        }
    }

    private func itemSubtitle(_ item: DevItem) -> String {
        [item.note, item.modified.map { "modified \(Format.relative($0))" }, Format.abbreviated(item.path)]
            .compactMap { $0 }.joined(separator: " · ")
    }

    private func badge(_ item: DevItem) -> String? {
        if item.note?.localizedCaseInsensitiveContains("running") == true || item.note?.localizedCaseInsensitiveContains("is open") == true {
            return "IN USE"
        }
        return item.isSafe ? nil : "REVIEW"
    }
}

private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
