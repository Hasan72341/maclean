import MacLeanCore
import SwiftUI

/// One app and what slimming it would save: the code for the chips this Mac
/// is not (Intel code on Apple silicon) in its universal binaries and the
/// translations for languages nobody here reads.
struct SlimCandidate: Identifiable, Hashable {
    let path: String
    let name: String
    var binaries: [UniversalBinaryItem] = []
    var translations: TranslationApp?
    /// Why the app is left alone (App Store, Apple, signed with restrictions).
    var blocked: String?
    /// Blocked only until the app list has loaded and can say where it came from.
    var checking = false

    var id: String { path }
    var intelBytes: Int64 { binaries.reduce(0) { $0 + $1.estimatedSavings } }
    var translationBytes: Int64 { translations?.canRemove == true ? translations?.bytes ?? 0 : 0 }
    var total: Int64 { intelBytes + translationBytes }

    static func == (lhs: SlimCandidate, rhs: SlimCandidate) -> Bool { lhs.path == rhs.path }
    func hash(into hasher: inout Hasher) { hasher.combine(path) }
}

enum AppsSlim {
    /// The .app bundle a binary belongs to.
    static func bundle(of path: String) -> String? {
        guard let range = path.range(of: ".app/") else { return path.hasSuffix(".app") ? path : nil }
        return String(path[..<range.lowerBound]) + ".app"
    }

    /// Apps with something to slim, biggest saving first. Thinning re-signs an
    /// app, so App Store and Apple apps are listed but left alone. Until the
    /// app list (`appsLoaded`) can say which those are, every app waits, and
    /// an app the list doesn't hold stays alone. `only` (a resolved .app path)
    /// builds just that app's entry.
    @MainActor
    static func candidates(stores: ProtectedStoreReport?, translations: TranslationReport?, apps: [AppsApp],
                           appsLoaded: Bool, only: String? = nil) -> [SlimCandidate] {
        let arch = ProtectionUI.nativeArch
        // Resolving a path reads the disk: with `only`, skip what can't be it.
        let onlyName = only.map { ($0 as NSString).lastPathComponent }
        func mayBe(_ path: String?) -> Bool {
            guard let onlyName else { return true }
            return path.map { ($0 as NSString).lastPathComponent == onlyName } ?? false
        }
        var byApp: [String: SlimCandidate] = [:]
        let known = Dictionary(apps.filter { mayBe($0.path) }.map { (PathCanon.resolve($0.path), $0) }, uniquingKeysWith: { first, _ in first })
        func entry(_ path: String, _ name: String) -> SlimCandidate {
            byApp[path] ?? SlimCandidate(path: path, name: known[path]?.name ?? name)
        }
        for item in stores?.universalBinaries ?? [] where item.archs.count > 1 && item.archs.contains(arch) {
            let raw = bundle(of: item.path)
            guard mayBe(raw), let app = raw.map(PathCanon.resolve), !app.hasPrefix("/System/"), only == nil || app == only else { continue }
            var candidate = entry(app, item.name)
            candidate.binaries.append(item)
            byApp[app] = candidate
        }
        for app in translations?.apps ?? [] where mayBe(app.path) {
            let path = PathCanon.resolve(app.path)
            guard only == nil || path == only else { continue }
            var candidate = entry(path, app.name)
            candidate.translations = app
            byApp[path] = candidate
        }
        for (path, var candidate) in byApp {
            let info = known[path]
            if info?.isAppStore == true || candidate.translations?.status == "appStore" {
                candidate.blocked = "App Store app: slimming would break its updates."
            } else if info?.bundleID?.hasPrefix("com.apple.") == true || candidate.translations?.status == "apple" {
                candidate.blocked = "Apple app: left as shipped."
            } else if candidate.translations?.status == "restricted" {
                candidate.blocked = candidate.translations?.reason ?? "Its signature carries entitlements a re-sign would drop."
            } else if !appsLoaded {
                candidate.blocked = "Checking this app…"
                candidate.checking = true
            } else if info == nil && candidate.translations == nil {
                // Neither the app list nor the engine's translations scan
                // (which reads the receipt and signature) knows this app.
                // An app either one has classified is fine: the engine also
                // refuses to thin App Store, Apple and restricted apps.
                candidate.blocked = "Not in your Applications folders, so where it came from can't be checked."
            }
            byApp[path] = candidate
        }
        return byApp.values.filter { $0.total > 0 || $0.blocked != nil && ($0.intelBytes > 0 || ($0.translations?.bytes ?? 0) > 0) }
            .sorted { ($0.blocked == nil ? 1 : 0, $0.total) > ($1.blocked == nil ? 1 : 0, $1.total) }
    }

    /// The list for the stores' current answers, built again only when one of
    /// them changes, not on every render.
    @MainActor
    static func candidates(_ protection: ProtectionStore, _ apps: AppsStore) -> [SlimCandidate] {
        let key = MemoKey(stores: protection.storesState, translations: protection.translationsState, apps: apps.appsState,
                          hasStores: protection.stores != nil, hasTranslations: protection.translations != nil, appCount: apps.apps.count)
        if let memo, memo.key == key { return memo.list }
        let list = candidates(stores: protection.stores, translations: protection.translations, apps: apps.apps,
                              appsLoaded: apps.appsState.loadedAt != nil)
        memo = (key, list)
        return list
    }

    /// One app's entry, for its detail page.
    @MainActor
    static func candidate(for path: String, _ protection: ProtectionStore, _ apps: AppsStore) -> SlimCandidate? {
        candidates(stores: protection.stores, translations: protection.translations, apps: apps.apps,
                   appsLoaded: apps.appsState.loadedAt != nil, only: path).first
    }

    /// The resolved paths of the running apps, worked out again only when
    /// the list of them changes.
    @MainActor
    static func runningPaths(_ running: [AppsRunning]) -> Set<String> {
        let raw = running.compactMap(\.path)
        if let runningMemo, runningMemo.raw == raw { return runningMemo.resolved }
        let resolved = Set(raw.map(PathCanon.resolve))
        runningMemo = (raw, resolved)
        return resolved
    }

    private struct MemoKey: Equatable {
        let stores: LoadState
        let translations: LoadState
        let apps: LoadState
        let hasStores: Bool
        let hasTranslations: Bool
        let appCount: Int
    }

    @MainActor private static var memo: (key: MemoKey, list: [SlimCandidate])?
    @MainActor private static var runningMemo: (raw: [String], resolved: Set<String>)?
}

/// Applications › Slim Apps: remove code for the other chip and unused
/// translations from third-party apps in one go — what `maclean slim` and
/// `maclean system --translations` do, side by side.
struct AppsSlimScreen: View {
    @ObservedObject private var protection = ProtectionStore.shared
    @ObservedObject private var apps = AppsStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var selection = Set<String>()
    @State private var removeIntel = true
    @State private var removeTranslations = true
    @State private var failures: [(path: String, reason: String)] = []
    @State private var running = false

    var body: some View {
        let list = AppsSlim.candidates(protection, apps)
        let open = list.filter { $0.blocked == nil }
        let checking = list.filter(\.checking).count
        let chosen = open.filter { selection.contains($0.path) }
        let saving = chosen.reduce(Int64(0)) { $0 + (removeIntel ? $1.intelBytes : 0) + (removeTranslations ? $1.translationBytes : 0) }
        let runningPaths = AppsSlim.runningPaths(apps.running)
        let foreign = ProtectionUI.foreignCode
        let translationsFailed: Bool = { if case .failed = protection.translationsState { return true } else { return false } }()
        ScreenScaffold("Slim Apps", subtitle: "Remove code for chips this Mac never runs and languages you never read") {
            RefreshLine(state: scanState) {
                Task { await protection.scanStores() }
                Task { await protection.scanTranslations() }
            }
        } content: {
            TileGrid {
                StatTile(label: "Can save", value: Format.bytes(open.reduce(0) { $0 + $1.total }), detail: "\(open.count) apps", tint: Theme.success, icon: "arrow.down.right.and.arrow.up.left")
                StatTile(label: foreign, value: protection.stores == nil ? (protection.storesState.isLoading ? "…" : "—") : Format.bytes(open.reduce(0) { $0 + $1.intelBytes }),
                         detail: "this Mac runs \(ProtectionUI.nativeArch)", icon: "cpu")
                StatTile(label: "Translations", value: protection.translations == nil ? (translationsFailed ? "—" : "…") : Format.bytes(open.reduce(0) { $0 + $1.translationBytes }),
                         detail: protection.translations.map { "keeping \($0.languages.joined(separator: ", "))" } ?? (translationsFailed ? "could not be read" : nil), icon: "character.bubble")
                StatTile(label: "Left alone", value: Format.count(list.count - open.count - checking),
                         detail: checking > 0 ? "\(checking) still being checked" : "App Store, Apple, restricted", icon: "lock")
            }

            Card {
                DangerNote(text: "Slimming replaces the developer's signature",
                           detail: "Updates, iCloud and keychain can stop working until the app is reinstalled.")
                HStack(spacing: 18) {
                    Toggle("Remove \(foreign)", isOn: $removeIntel).toggleStyle(.checkbox)
                    Toggle("Remove unused translations", isOn: $removeTranslations).toggleStyle(.checkbox)
                    Spacer()
                    Button("\(foreign) by binary") { nav.push(.protection(.universalBinaries)) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                    Button("Translations by app") { nav.push(.protection(.translations)) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                }
                .font(Type.text(12))
            }

            if case .failed(let message) = apps.appsState {
                ErrorPanel(message: "Your applications could not be read: \(message)",
                           solution: "No app can be selected until the list loads.") {
                    apps.loadApps(force: true)
                }
            }
            if case .failed(let message) = protection.translationsState, protection.translations == nil {
                let issue = HomebrewIssue.from(message, brew: false)
                ErrorPanel(message: "Unused translations could not be read: \(issue.message)", solution: issue.solution, details: issue.details) {
                    Task { await protection.scanTranslations() }
                }
            }
            if list.isEmpty && protection.stores != nil && (protection.translations != nil || translationsFailed) {
                EmptyPanel(icon: "checkmark.circle", title: "Nothing to slim",
                           message: translationsFailed ? "No third-party app carries \(foreign). Translations could not be checked."
                               : "No third-party app carries \(foreign) or unused translations.")
            }
            if !list.isEmpty {
                Card("Apps", trailing: "\(list.count)") {
                    ForEach(list) { app in
                        let isRunning = runningPaths.contains(app.path)
                        CheckRow(
                            isOn: Binding(get: { selection.contains(app.path) },
                                          set: { on in if on { selection.insert(app.path) } else { selection.remove(app.path) } }),
                            title: app.name,
                            subtitle: app.blocked ?? detail(app),
                            value: Format.bytes(app.blocked == nil ? app.total : app.intelBytes + (app.translations?.bytes ?? 0)),
                            badge: app.checking ? "CHECKING" : (app.blocked == nil ? (isRunning ? "RUNNING" : nil) : "LEFT ALONE"),
                            badgeTint: app.blocked == nil ? Theme.warning : Theme.muted,
                            selectable: app.blocked == nil,
                            onOpen: { nav.push(.apps(.appDetail(app.path))) },
                            onReveal: { EngineActions.reveal(app.path) }
                        )
                    }
                }
            }
            // Outside the list: what the engine refused (App Store, Apple or
            // restricted apps among them) shows even when nothing is left.
            FailureList(failures: failures)
            if !list.isEmpty {
                SelectionBar(
                    selectedCount: chosen.count, totalCount: open.count,
                    selectedBytes: saving,
                    actionTitle: running ? "Slimming…" : "Slim \(chosen.count) App\(chosen.count == 1 ? "" : "s")",
                    confirmMessage: "Slims \(chosen.map(\.name).prefix(4).joined(separator: ", "))\(chosen.count > 4 ? " and \(chosen.count - 4) more" : "") and re-signs them on this Mac. Apps that are open are skipped.",
                    busy: running || protection.busy,
                    onSelectAll: { selection = Set(open.map(\.path)) },
                    onSelectNone: { selection = [] }
                ) {
                    Task { await slim(chosen) }
                }
            }
        }
        .onAppear {
            apps.loadApps()
            if protection.translations == nil && !protection.translationsState.isLoading { Task { await protection.scanTranslations() } }
            if protection.stores == nil && !protection.storesState.isLoading { Task { await protection.scanStores() } }
        }
    }

    /// Both scans as one line: loading while either runs, failed if either failed.
    private var scanState: LoadState {
        let states = [protection.storesState, protection.translationsState]
        if let loading = states.first(where: \.isLoading) { return loading }
        let failed = states.compactMap { state -> String? in
            if case .failed(let message) = state { return message }
            return nil
        }
        if !failed.isEmpty { return .failed(failed.joined(separator: " · ")) }
        return states.compactMap(\.loadedAt).min().map { .loaded($0) } ?? .idle
    }

    private func detail(_ app: SlimCandidate) -> String {
        var parts: [String] = []
        if app.intelBytes > 0 { parts.append("\(ProtectionUI.foreignCode) \(Format.bytes(app.intelBytes)) in \(app.binaries.count) binar\(app.binaries.count == 1 ? "y" : "ies")") }
        if app.translationBytes > 0, let t = app.translations {
            parts.append("\(t.removable.count) languages \(Format.bytes(t.bytes))\(t.needsAdmin ? " (Touch ID)" : "")")
        }
        return parts.joined(separator: " · ")
    }

    private func slim(_ chosen: [SlimCandidate]) async {
        running = true
        defer { running = false }
        let runningPaths = AppsSlim.runningPaths(apps.running)
        var problems: [(path: String, reason: String)] = []
        let open = chosen.filter { !runningPaths.contains($0.path) }
        for app in chosen where runningPaths.contains(app.path) {
            problems.append((app.path, "Quit \(app.name) first."))
        }
        if removeTranslations {
            let targets = open.compactMap(\.translations).filter(\.canRemove)
            if !targets.isEmpty {
                problems += await protection.removeTranslations(targets).failures
            }
        }
        if removeIntel {
            let binaries = open.flatMap(\.binaries)
            if !binaries.isEmpty {
                problems += await protection.thin(binaries).0.failures
            }
        }
        failures = problems
        selection.subtract(open.map(\.path))
    }
}
