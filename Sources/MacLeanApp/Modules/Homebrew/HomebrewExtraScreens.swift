import SwiftUI
import MacLeanCore

struct HomebrewAppUpdatesScreen: View {
    @ObservedObject private var store = AppUpdatesStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        ScreenScaffold("App Updates", subtitle: "From Sparkle, the App Store or Homebrew") {
            RefreshLine(state: store.state, showsError: false) { store.load(force: true) }
        } content: {
            AppsStateGate(
                state: store.state,
                isEmpty: store.updates.isEmpty,
                emptyIcon: "arrow.down.circle",
                emptyTitle: "No third-party updates",
                emptyMessage: "Checked Sparkle feeds, App Store lookups and Homebrew casks.",
                errorDetails: store.lastErrorDetails,
                errorSolution: store.lastIssue?.solution,
                errorSolutionTitle: HomebrewIssueActionRunner.title(store.lastIssue),
                errorSolutionAction: { HomebrewIssueActionRunner.run(store.lastIssue, store: HomebrewStore.shared, nav: nav) },
                retry: { store.load(force: true) }
            ) {
                LazyVStack(spacing: 2) {
                    ForEach(store.updates) { update in
                        HomebrewAppUpdateRow(update: update) {
                            if update.source == "homebrew" {
                                nav.push(.homebrew(.outdated))
                            } else if let action = update.actionUrl, let url = URL(string: action) {
                                NSWorkspace.shared.open(url)
                            }
                        }
                    }
                }
            }
        }
        .task { store.loadIfNeeded() }
    }
}

private struct HomebrewAppUpdateRow: View {
    let update: AppUpdate
    let onAction: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: update.source == "homebrew" ? "shippingbox" : "app.badge")
                .frame(width: 20)
                .foregroundStyle(Theme.accent)
            VStack(alignment: .leading, spacing: 2) {
                Text(update.name)
                    .font(Type.text(13, weight: .medium))
                    .foregroundStyle(Theme.ink)
                HStack(spacing: 8) {
                    Text(update.sourceLabel)
                        .font(Type.mono(9))
                        .foregroundStyle(Theme.faint)
                    Text("\(update.currentVersion ?? "—") → \(update.latestVersion ?? "newer")")
                        .font(Type.mono(10))
                        .foregroundStyle(Theme.warning)
                    if let bytes = update.bytes {
                        Text(Format.bytes(bytes)).font(Type.mono(9)).foregroundStyle(Theme.muted)
                    }
                }
            }
            Spacer()
            Button(update.source == "homebrew" ? "Manage" : "Open", action: onAction)
                .buttonStyle(EditorialButtonStyle(kind: .secondary))
        }
        .padding(.vertical, 5)
    }
}
