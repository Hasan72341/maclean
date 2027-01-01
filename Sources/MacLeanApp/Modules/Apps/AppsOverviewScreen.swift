import MacLeanCore
import SwiftUI

struct AppsOverviewScreen: View {
    @ObservedObject private var store = AppsStore.shared
    @ObservedObject private var protection = ProtectionStore.shared
    @ObservedObject private var updates = AppUpdatesStore.shared
    @ObservedObject private var receipts = PkgStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        ScreenScaffold("Applications", subtitle: "Installed apps, leftovers, extensions and running apps") {
            RefreshLine(state: store.appsState) {
                store.loadApps(force: true)
                store.loadOrphans(force: true)
                store.loadExtensions(force: true)
                store.loadLaunchItems(force: true)
            }
        } content: {
            let apps = store.apps
            let unused = store.unused(days: 90)
            TileGrid {
                StatTile(label: "Installed", value: store.appsState.loadedAt == nil && apps.isEmpty ? "…" : Format.count(apps.count), unit: "apps", detail: "\(Format.count(apps.filter(\.inUserFolder).count)) in ~/Applications", icon: "square.grid.2x2")
                StatTile(label: "Total size", value: Format.bytes(store.totalBytes), detail: apps.isEmpty ? nil : "avg \(Format.bytes(store.totalBytes / Int64(max(1, apps.count))))", tint: Theme.accent, icon: "internaldrive")
                StatTile(label: "Unused 90 days", value: Format.count(unused.count), unit: "apps", detail: Format.bytes(unused.reduce(0) { $0 + $1.bytes }) + " reclaimable", tint: Theme.look, icon: "calendar.badge.clock")
                StatTile(label: "Leftovers", value: store.orphansState.loadedAt == nil ? "…" : Format.bytes(store.orphanBytes), detail: "\(Format.count(store.visibleOrphans.count)) removed apps · \(Format.count(store.orphanItemCount)) items", tint: Theme.ink, icon: "folder.badge.questionmark")
                LiveStatTile(
                    label: "Running apps", icon: "play.circle", tint: Theme.info,
                    value: { _ in Format.count(AppsStore.shared.totals.regular) },
                    detail: { _ in Format.memory(AppsStore.shared.totals.memory) + " memory" },
                    history: { _ in AppsStore.shared.runningMemoryHistory }
                )
                StatTile(label: "App Store", value: Format.count(apps.filter(\.isAppStore).count), unit: "apps", detail: "\(Format.count(apps.filter { !$0.isAppStore }.count)) from other sources", tint: Theme.success, icon: "bag")
            }

            if apps.isEmpty {
                AppsStateGate(state: store.appsState, isEmpty: true, retry: { store.loadApps(force: true) }) { EmptyView() }
            } else {
                HStack(alignment: .top, spacing: 16) {
                    Card("Largest applications", trailing: "top 10 of \(apps.count)") {
                        let top = Array(apps.prefix(10))
                        let maxBytes = Double(top.first?.bytes ?? 1)
                        ForEach(top) { app in
                            BarRow(label: app.name, value: Double(app.bytes), total: maxBytes, valueText: Format.bytes(app.bytes), iconPath: app.path) {
                                nav.push(.apps(.appDetail(app.path)))
                            }
                        }
                    }
                    VStack(spacing: 16) {
                        Card("Where the space goes") {
                            let store = apps.filter(\.isAppStore).reduce(Int64(0)) { $0 + $1.bytes }
                            let user = apps.filter(\.inUserFolder).reduce(Int64(0)) { $0 + $1.bytes }
                            let other = max(0, self.store.totalBytes - store - user)
                            StackedBar(segments: [
                                .init(label: "App Store", value: Double(store), color: Theme.success, text: Format.bytes(store)),
                                .init(label: "Other in /Applications", value: Double(other), color: Theme.accent, text: Format.bytes(other)),
                                .init(label: "~/Applications", value: Double(user), color: Theme.info, text: Format.bytes(user)),
                            ])
                        }
                        Card("Running apps · memory", trailing: "live") {
                            LiveChartView(
                                spec: LiveChartSpec(
                                    series: [.init(label: "Apps memory", color: { _ in Theme.info }, values: { _ in AppsStore.shared.runningMemoryHistory })],
                                    format: { Format.memory(Int64($0)) }
                                ),
                                height: 90
                            )
                        }
                    }
                    .frame(maxWidth: 380)
                }
            }

            SectionHeader(title: "Slim & update")
            TileGrid(minWidth: 300) {
                NavRow(icon: "arrow.down.right.and.arrow.up.left", title: "Slim Apps", subtitle: "Unused code",
                       value: protection.translations == nil ? "Scan"
                           : Format.bytes(AppsSlim.candidates(protection, store)
                               .filter { $0.blocked == nil }.reduce(0) { $0 + $1.total }),
                       tint: Theme.success, route: .apps(.slimApps))
                NavRow(icon: "arrow.down.app", title: "App Updates", subtitle: "Newer versions",
                       value: updates.state.loadedAt == nil ? "Check" : Format.count(updates.updates.count), tint: Theme.success, route: .homebrew(.appUpdates))
                NavRow(icon: "character.bubble", title: "Unused Translations", subtitle: "Unread languages",
                       value: protection.translations.map { Format.bytes($0.bytes + $0.adminBytes) } ?? "Scan", tint: Theme.accent, route: .protection(.translations))
                NavRow(icon: "cpu", title: "Universal Binaries", subtitle: "Code for other chips",
                       value: protection.stores.map { Format.bytes($0.universalSavings) } ?? "Scan", route: .protection(.universalBinaries))
                NavRow(icon: "shippingbox", title: "PKG Receipts", subtitle: "Installer records",
                       value: receipts.state.loadedAt == nil ? "Scan" : Format.count(receipts.receipts.count), route: .homebrew(.pkgReceipts))
            }

            AppsUninstallWaysCard()

            SectionHeader(title: "Browse")
            TileGrid(minWidth: 300) {
                NavRow(icon: "list.bullet", title: "All Applications", subtitle: "Search and sort", value: Format.count(apps.count), route: .apps(.allApps))
                NavRow(icon: "moon.zzz", title: "Unused Apps", subtitle: "Unopened for 30+ days", value: Format.count(unused.count), tint: Theme.look, route: .apps(.unusedApps))
                NavRow(icon: "externaldrive", title: "Large Apps", subtitle: "Bundles over 500 MB", value: Format.count(apps.filter { $0.bytes > 500_000_000 }.count), route: .apps(.largeApps))
                NavRow(icon: "clock.arrow.circlepath", title: "Recently Installed", subtitle: "Newest additions first", value: Format.count(apps.filter { ($0.added ?? .distantPast) > Date().addingTimeInterval(-30 * 86_400) }.count), tint: Theme.info, route: .apps(.recentApps))
                NavRow(icon: "building.2", title: "Vendors", subtitle: "Grouped by maker", value: Format.count(Set(apps.map(\.vendor)).count), route: .apps(.vendors))
                NavRow(icon: "bag", title: "App Store Apps", subtitle: "From the App Store", value: Format.count(apps.filter(\.isAppStore).count), tint: Theme.success, route: .apps(.appStoreApps))
                NavRow(icon: "globe", title: "Other Sources", subtitle: "Outside the App Store", value: Format.count(apps.filter { !$0.isAppStore }.count), route: .apps(.otherApps))
                NavRow(icon: "cpu", title: "Architectures", subtitle: "Built for which chips", value: store.archState.loadedAt == nil ? "Scan" : Format.count(store.archMap.values.filter { AppsScan.architectureClass($0) == "Intel" }.count) + " Intel", route: .apps(.architectures))
            }

            SectionHeader(title: "Clean & manage")
            TileGrid(minWidth: 300) {
                NavRow(icon: "folder.badge.questionmark", title: "Leftovers", subtitle: "Of removed apps", value: store.orphansState.loadedAt == nil ? "Scan" : Format.bytes(store.orphanBytes), tint: Theme.ink, route: .apps(.orphans))
                NavRow(icon: "puzzlepiece.extension", title: "Extensions", subtitle: "Panes and plug-ins", value: store.extensionsState.loadedAt == nil ? "Scan" : Format.count(store.extensions.count), route: .apps(.extensions))
                NavRow(icon: "power", title: "Startup Items", subtitle: "What apps start in the background", value: store.launchState.loadedAt == nil ? "Scan" : Format.count(store.launchItems.count), tint: Theme.look, route: .apps(.loginItems))
                NavRow(
                    icon: "play.circle", title: "Running Apps", subtitle: "Memory and CPU, live",
                    liveValue: { _ in Format.count(AppsStore.shared.totals.regular) }, liveSample: "000",
                    tint: Theme.info, route: .apps(.runningApps)
                )
                NavRow(icon: "laptopcomputer.and.arrow.down", title: "System Updates", subtitle: "macOS updates", value: store.updatesState.loadedAt == nil ? "Check" : Format.count(store.updates.filter { $0.contains("—") }.count), tint: Theme.success, route: .apps(.systemUpdates))
            }


            if !unused.isEmpty {
                Card("Unused for 90+ days", trailing: Format.bytes(unused.reduce(0) { $0 + $1.bytes })) {
                    ForEach(unused.prefix(5)) { app in
                        AppsAppRow(app: app, trailing: "\(app.daysSinceUse ?? 0) days idle")
                    }
                    if unused.count > 5 {
                        Button("Show all \(unused.count)") { nav.push(.apps(.unusedApps)) }
                            .buttonStyle(EditorialButtonStyle(kind: .inline))
                    }
                }
            }
        }
        .onAppear {
            store.loadApps()
            store.loadOrphans()
            store.loadExtensions()
            store.loadLaunchItems()
            store.refreshRunning()
            // Reading translations takes a fraction of a second; the other
            // tools scan more and wait to be opened.
            if protection.translations == nil && !protection.translationsState.isLoading {
                Task { await protection.scanTranslations() }
            }
        }
    }
}

/// The ways to start an uninstall without hunting for the app first.
struct AppsUninstallWaysCard: View {
    @ObservedObject private var finder = FinderExtension.shared

    var body: some View {
        Card(padding: 12) {
            HStack(spacing: 10) {
                Image(systemName: "arrow.down.app").font(.system(size: 14, weight: .medium)).foregroundStyle(Theme.accent)
                Text(finder.state == .on
                    ? "Drop an app on this window to uninstall it, or right-click it in Finder."
                    : "Drop an app on this window to uninstall it, or right-click it in Finder › Services.")
                    .font(Type.text(12)).foregroundStyle(Theme.ink).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 12)
                switch finder.state {
                case .on:
                    RiskBadge(text: "Finder menu on", tint: Theme.success)
                    Button("Turn Off") { finder.turnOff() }.buttonStyle(EditorialButtonStyle(kind: .inline))
                case .off, .missing:
                    Button(finder.working ? "Adding…" : "Add to Finder Menu") { finder.turnOn() }
                        .buttonStyle(EditorialButtonStyle(kind: .secondary))
                        .disabled(finder.working)
                    Button("Settings") { finder.openSettings() }.buttonStyle(EditorialButtonStyle(kind: .inline))
                case .unknown:
                    ProgressView().controlSize(.small)
                }
            }
        }
        .onAppear { finder.refresh() }
    }
}
