import AppKit
import MacLeanCore
import SwiftUI

/// Running-browser guard and clean options shown above every artifact action.
struct PrivacyCleanOptions: View {
    @ObservedObject private var store = PrivacyStore.shared
    var browsers: [String]? = nil

    var body: some View {
        let relevant = browsers.map { Set($0) } ?? Set(store.browserNames)
        let running = store.running.intersection(relevant).sorted()
        VStack(alignment: .leading, spacing: 10) {
            if let message = store.blockedMessage {
                ErrorPanel(message: message) { store.blockedMessage = nil }
            }
            if !running.isEmpty {
                Card("Browsers running", trailing: "\(running.count)") {
                    ForEach(running, id: \.self) { name in
                        HStack(spacing: 10) {
                            Circle().fill(Theme.success).frame(width: 7, height: 7)
                            Text(name).font(Type.text(12, weight: .medium)).foregroundStyle(Theme.ink)
                            Text("is open — its files are locked and rewritten while running").font(Type.text(11)).foregroundStyle(Theme.muted)
                            Spacer()
                            Button("Quit \(name)") { store.quit(browser: name) }
                                .buttonStyle(EditorialButtonStyle(kind: .secondary))
                        }
                    }
                }
            }
            Toggle("Clean while browsers are running", isOn: $store.forceWhileRunning)
                .toggleStyle(.checkbox)
                .font(Type.text(11))
                .foregroundStyle(Theme.muted)
            RemovalModeNote()
        }
    }
}

/// Says so when an action failed. What the system printed stays out of sight.
struct PrivacyCommandCard: View {
    let output: PrivacyCommandOutput

    var body: some View {
        if output.status != 0 { ErrorPanel(message: "\(output.title) didn't work. Please try again.") }
    }
}

enum PrivacySort: String, CaseIterable, Identifiable {
    case size = "Size"
    case name = "Name"
    case date = "Modified"
    var id: String { rawValue }
}

struct PrivacySortPicker: View {
    @Binding var sort: PrivacySort

    var body: some View {
        EditorialSegmented(
            options: PrivacySort.allCases,
            title: { $0.rawValue },
            selection: $sort
        )
        .flexibleWidth(220)
    }
}

/// Selection binding for an artifact path backed by the shared store.
@MainActor
func privacySelection(_ path: String) -> Binding<Bool> {
    Binding(
        get: { PrivacyStore.shared.selected.contains(path) },
        set: { on in
            if on { PrivacyStore.shared.selected.insert(path) } else { PrivacyStore.shared.selected.remove(path) }
        }
    )
}
