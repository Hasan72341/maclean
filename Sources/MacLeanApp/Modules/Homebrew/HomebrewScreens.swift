import SwiftUI

// MARK: - Overview

struct HomebrewOverviewScreen: View {
    @ObservedObject private var store = HomebrewStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        ScreenScaffold("Homebrew", subtitle: "Packages, services and taps") {
            RefreshLine(state: store.installedState, showsError: false) { store.loadInstalled(force: true) }
        } content: {
            TileGrid {
                StatTile(label: "Formulae", value: Format.count(store.formulae.count), icon: "shippingbox")
                StatTile(label: "Casks", value: Format.count(store.casks.count), icon: "macwindow")
                StatTile(
                    label: "Outdated",
                    value: checked(store.outdated.count, store.outdatedState),
                    tint: store.outdatedState.loadedAt == nil ? Theme.ink
                        : (store.outdated.isEmpty ? Theme.success : Theme.warning),
                    icon: "arrow.triangle.2.circlepath"
                )
                StatTile(label: "Services", value: checked(store.services.count, store.servicesState), icon: "gearshape.2")
                StatTile(label: "Taps", value: Format.count(store.taps.count), icon: "square.stack.3d.up")
                StatTile(
                    label: "Homebrew",
                    value: store.brewVersion.isEmpty ? "—" : store.shortVersion,
                    detail: store.prefix.isEmpty ? "not detected" : Format.abbreviated(store.prefix),
                    icon: "cup.and.saucer"
                )
                StatTile(
                    label: "On disk",
                    value: store.packages.contains { $0.bytes != nil }
                        ? Format.bytes(store.packages.compactMap(\.bytes).reduce(0, +))
                        : "—",
                    icon: "internaldrive"
                )
            }

            if let issue = store.issues[.installed] {
                ErrorPanel(
                    message: issue.message,
                    solution: issue.solution,
                    details: issue.details,
                    solutionTitle: HomebrewIssueActionRunner.title(issue),
                    solutionAction: { HomebrewIssueActionRunner.run(issue, store: store, nav: nav) },
                    retry: { store.loadInstalled(force: true) }
                )
            }

            SectionHeader(title: "Manage")
            VStack(spacing: 2) {
                NavRow(icon: "shippingbox", title: "Installed Packages", subtitle: "Formulae and casks", value: Format.count(store.packages.count), route: .homebrew(.installed))
                NavRow(icon: "magnifyingglass", title: "Search Packages", subtitle: "Find and install from Homebrew", route: .homebrew(.search))
                NavRow(icon: "arrow.triangle.2.circlepath", title: "Outdated Packages", subtitle: "Update what Homebrew can update", value: store.outdatedState.loadedAt == nil ? nil : Format.count(store.outdated.count), route: .homebrew(.outdated))
                NavRow(icon: "gearshape.2", title: "Services", subtitle: "Start and stop brew services", value: store.servicesState.loadedAt == nil ? nil : Format.count(store.services.count), route: .homebrew(.services))
                NavRow(icon: "square.stack.3d.up", title: "Taps", subtitle: "Add or remove package repositories", value: Format.count(store.taps.count), route: .homebrew(.taps))
                NavRow(icon: "wrench.and.screwdriver", title: "Maintenance", subtitle: "brew update, cleanup and doctor", route: .homebrew(.maintenance))
                NavRow(icon: "shippingbox", title: "PKG Receipts", subtitle: "Installer receipts registered with pkgutil", route: .homebrew(.pkgReceipts))
                NavRow(icon: "arrow.down.circle", title: "App Updates", subtitle: "Sparkle, App Store and Homebrew app updates", route: .homebrew(.appUpdates))
            }
        }
        .task {
            store.loadInstalledIfNeeded()
            store.loadTapsIfNeeded()
        }
    }

    /// A count, or a dash while it has never been checked, so "0" always means none.
    private func checked(_ count: Int, _ state: LoadState) -> String {
        state.loadedAt == nil ? "—" : Format.count(count)
    }
}

// MARK: - Installed

enum HomebrewFilter: String, CaseIterable, Identifiable {
    case all = "All"
    case formulae = "Formulae"
    case casks = "Casks"
    case outdated = "Outdated"

    var id: String { rawValue }

    func includes(_ package: BrewPackage) -> Bool {
        switch self {
        case .all: return true
        case .formulae: return package.kind == "formula"
        case .casks: return package.isCask
        case .outdated: return package.outdated
        }
    }
}

enum HomebrewSort: String, CaseIterable, Identifiable {
    case name = "Name"
    case size = "Size"

    var id: String { rawValue }
}

private enum HomebrewPending {
    case update(BrewPackage)
    case uninstall(BrewPackage)

    var title: String {
        switch self {
        case .update(let package): return "Update \(package.name)?"
        case .uninstall(let package): return "Uninstall \(package.name)?"
        }
    }

    var message: String {
        switch self {
        case .update(let package):
            return "Homebrew will upgrade \(package.name) to \(package.latestVersion ?? "the latest version")."
        case .uninstall(let package):
            let zap = package.isCask ? " and its zap files" : ""
            return "Homebrew will uninstall \(package.name)\(zap). Unrelated documents are not touched."
        }
    }

    var updatePackage: BrewPackage? {
        if case .update(let package) = self { return package }
        return nil
    }

    var uninstallPackage: BrewPackage? {
        if case .uninstall(let package) = self { return package }
        return nil
    }
}

struct HomebrewInstalledScreen: View {
    @ObservedObject private var store = HomebrewStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var query = ""
    @State private var filter: HomebrewFilter = .all
    @State private var sort: HomebrewSort = .name
    @State private var filtered: [BrewPackage] = []
    @State private var pending: HomebrewPending?

    var body: some View {
        ScreenScaffold("Installed Packages", subtitle: "Formulae and casks managed by Homebrew") {
            RefreshLine(state: store.installedState, showsError: false) { store.loadInstalled(force: true) }
        } content: {
            HStack(spacing: 12) {
                SearchField(text: $query, prompt: "Filter installed packages")
                Picker("Show", selection: $filter) {
                    ForEach(HomebrewFilter.allCases) { option in
                        Text(option.rawValue).tag(option)
                    }
                }
                .pickerStyle(.segmented)
                .flexibleWidth(300)

                Picker("Sort", selection: $sort) {
                    ForEach(HomebrewSort.allCases) { option in
                        Text(option.rawValue).tag(option)
                    }
                }
                .pickerStyle(.segmented)
                .flexibleWidth(180)
            }
            AppsStateGate(
                state: store.installedState,
                isEmpty: filtered.isEmpty,
                emptyIcon: "shippingbox",
                emptyTitle: "No Homebrew packages",
                emptyMessage: "Use Search Packages to install a formula or cask.",
                errorDetails: store.issues[.installed]?.details,
                errorSolution: store.issues[.installed]?.solution,
                errorSolutionTitle: HomebrewIssueActionRunner.title(store.issues[.installed]),
                errorSolutionAction: { HomebrewIssueActionRunner.run(store.issues[.installed], store: store, nav: nav) },
                retry: { store.loadInstalled(force: true) }
            ) {
                LazyVStack(spacing: 2) {
                    ForEach(filtered) { package in
                        HomebrewPackageRow(
                            package: package,
                            isBusy: isBusy(package),
                            onOpen: { nav.push(.homebrew(.packageDetail(package.name))) },
                            onUpdate: { pending = .update(package) },
                            onUninstall: { pending = .uninstall(package) }
                        )
                    }
                }
            }
        }
        .task {
            store.loadInstalledIfNeeded()
            recompute()
        }
        .onChange(of: store.packages) { _ in recompute() }
        .onChange(of: query) { _ in recompute() }
        .onChange(of: filter) { _ in recompute() }
        .onChange(of: sort) { _ in recompute() }
        .confirmationDialog(
            pending?.title ?? "",
            isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
            presenting: pending
        ) { action in
            if let package = action.updatePackage {
                Button("Update") { Task { await store.upgrade(package) } }
            }
            if let package = action.uninstallPackage {
                Button("Uninstall", role: .destructive) { Task { await store.uninstall(package) } }
            }
        } message: { action in
            Text(action.message)
        }
    }

    private func isBusy(_ package: BrewPackage) -> Bool {
        store.busy.contains("upgrade:\(package.name)") || store.busy.contains("uninstall:\(package.name)")
    }

    private func recompute() {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let base = store.packages
            .filter { filter.includes($0) }
            .filter { package in
                guard !needle.isEmpty else { return true }
                return package.name.lowercased().contains(needle)
                    || (package.displayName?.lowercased().contains(needle) ?? false)
                    || (package.description?.lowercased().contains(needle) ?? false)
            }
        switch sort {
        case .name:
            filtered = base.sorted { $0.title.localizedCaseInsensitiveCompare($1.title) == .orderedAscending }
        case .size:
            filtered = base.sorted { ($0.bytes ?? 0) > ($1.bytes ?? 0) }
        }
    }
}

struct HomebrewPackageRow: View {
    let package: BrewPackage
    let isBusy: Bool
    let onOpen: () -> Void
    let onUpdate: () -> Void
    let onUninstall: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: package.isCask ? "macwindow" : "shippingbox")
                .frame(width: 20)
                .foregroundStyle(Theme.accent)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Button(action: onOpen) {
                        Text(package.title)
                            .font(Type.text(13, weight: .medium))
                            .foregroundStyle(Theme.ink)
                            .lineLimit(1)
                    }
                    .buttonStyle(.plain)
                    Text(package.kind.uppercased())
                        .font(Type.mono(9))
                        .foregroundStyle(Theme.faint)
                    if package.pinned {
                        Text("PINNED")
                            .font(Type.mono(9))
                            .foregroundStyle(Theme.faint)
                    }
                }
                HStack(spacing: 8) {
                    if let version = package.version {
                        Text(version).font(Type.mono(10)).foregroundStyle(Theme.muted)
                    }
                    if package.outdated {
                        Text("→ \(package.latestVersion ?? "newer")")
                            .font(Type.mono(10))
                            .foregroundStyle(Theme.warning)
                    }
                    if let bytes = package.bytes {
                        Text(Format.bytes(bytes)).font(Type.mono(10)).foregroundStyle(Theme.muted)
                    }
                    if let tap = package.tap {
                        Text(tap).font(Type.mono(9)).foregroundStyle(Theme.faint)
                    }
                }
            }
            Spacer()
            if isBusy {
                ProgressView().controlSize(.small)
            }
            if package.outdated {
                Button("Update", action: onUpdate)
                    .buttonStyle(EditorialButtonStyle(kind: .secondary))
                    .disabled(isBusy)
            }
            Button("Uninstall", action: onUninstall)
                .buttonStyle(EditorialButtonStyle(kind: .destructive))
                .disabled(isBusy)
        }
        .padding(.vertical, 5)
    }
}

// MARK: - Search

struct HomebrewSearchScreen: View {
    @ObservedObject private var store = HomebrewStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var query = ""
    @State private var pendingInstall: BrewPackage?

    var body: some View {
        ScreenScaffold("Search Packages", subtitle: "Find formulae and casks in Homebrew") {
            EmptyView()
        } content: {
            HStack(spacing: 10) {
                SearchField(text: $query, prompt: "wget, firefox, …")
                Button("Search") {
                    Task { await store.search(query) }
                }
                .buttonStyle(EditorialButtonStyle(kind: .primary))
                .disabled(query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || store.searchState.isLoading)
            }

            if case .loading = store.searchState {
                LoadingPanel(text: "Searching Homebrew…")
            }
            if case .failed(let message) = store.searchState {
                ErrorPanel(
                    message: message,
                    solution: store.issues[.search]?.solution,
                    details: store.issues[.search]?.details,
                    solutionTitle: HomebrewIssueActionRunner.title(store.issues[.search]),
                    solutionAction: { HomebrewIssueActionRunner.run(store.issues[.search], store: store, nav: nav) },
                    retry: { Task { await store.search(query) } }
                )
            }
            if store.searchState.loadedAt != nil {
                if store.searchResults.isEmpty {
                    EmptyPanel(icon: "magnifyingglass", title: "No packages found", message: "Try a shorter name.")
                } else {
                    LazyVStack(spacing: 2) {
                        ForEach(store.searchResults) { package in
                            HomebrewSearchRow(
                                package: package,
                                isBusy: store.busy.contains("install:\(package.name)"),
                                onOpen: { nav.push(.homebrew(.packageDetail(package.name))) },
                                onInstall: { pendingInstall = package }
                            )
                        }
                    }
                }
            }
        }
        .confirmationDialog(
            pendingInstall.map { "Install \($0.name)?" } ?? "",
            isPresented: Binding(get: { pendingInstall != nil }, set: { if !$0 { pendingInstall = nil } }),
            presenting: pendingInstall
        ) { package in
            Button("Install") {
                Task { await store.install(package) }
            }
        } message: { package in
            Text("Homebrew will install \(package.name)\(package.isCask ? " as a cask" : " as a formula").")
        }
    }
}

struct HomebrewSearchRow: View {
    let package: BrewPackage
    let isBusy: Bool
    let onOpen: () -> Void
    let onInstall: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: package.isCask ? "macwindow" : "shippingbox")
                .frame(width: 20)
                .foregroundStyle(Theme.accent)
            VStack(alignment: .leading, spacing: 2) {
                Button(action: onOpen) {
                    Text(package.name).font(Type.text(13, weight: .medium)).foregroundStyle(Theme.ink)
                }
                .buttonStyle(.plain)
                Text(package.kind.uppercased()).font(Type.mono(9)).foregroundStyle(Theme.faint)
            }
            Spacer()
            if isBusy {
                ProgressView().controlSize(.small)
            }
            Button("Install", action: onInstall)
                .buttonStyle(EditorialButtonStyle(kind: .primary))
                .disabled(isBusy)
        }
        .padding(.vertical, 5)
    }
}

// MARK: - Outdated

struct HomebrewOutdatedScreen: View {
    @ObservedObject private var store = HomebrewStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var pending: HomebrewPending?

    var body: some View {
        let outdated = store.outdated
        ScreenScaffold("Outdated Packages", subtitle: "Homebrew knows a newer version for these") {
            RefreshLine(state: store.outdatedState, showsError: false) { store.loadOutdated(force: true) }
            if !outdated.isEmpty {
                ConfirmButton(
                    title: "Upgrade All",
                    message: "Run `brew upgrade` for every outdated package?",
                    kind: .primary,
                    disabled: store.busy.contains("upgrade-all")
                ) {
                    Task { await store.upgradeAll() }
                }
            }
        } content: {
            AppsStateGate(
                state: store.outdatedState,
                isEmpty: outdated.isEmpty,
                emptyIcon: "checkmark.seal",
                emptyTitle: "Everything is up to date",
                emptyMessage: "Homebrew has no newer versions for the installed packages.",
                errorDetails: store.issues[.outdated]?.details,
                errorSolution: store.issues[.outdated]?.solution,
                errorSolutionTitle: HomebrewIssueActionRunner.title(store.issues[.outdated]),
                errorSolutionAction: { HomebrewIssueActionRunner.run(store.issues[.outdated], store: store, nav: nav) },
                retry: { store.loadOutdated(force: true) }
            ) {
                LazyVStack(spacing: 2) {
                    ForEach(outdated) { package in
                        HomebrewPackageRow(
                            package: package,
                            isBusy: isBusy(package),
                            onOpen: { nav.push(.homebrew(.packageDetail(package.name))) },
                            onUpdate: { pending = .update(package) },
                            onUninstall: { pending = .uninstall(package) }
                        )
                    }
                }
            }
        }
        .task { store.loadOutdatedIfNeeded() }
        .confirmationDialog(
            pending?.title ?? "",
            isPresented: Binding(get: { pending != nil }, set: { if !$0 { pending = nil } }),
            presenting: pending
        ) { action in
            if let package = action.updatePackage {
                Button("Update") { Task { await store.upgrade(package) } }
            }
            if let package = action.uninstallPackage {
                Button("Uninstall", role: .destructive) { Task { await store.uninstall(package) } }
            }
        } message: { action in
            Text(action.message)
        }
    }

    private func isBusy(_ package: BrewPackage) -> Bool {
        store.busy.contains("upgrade:\(package.name)") || store.busy.contains("uninstall:\(package.name)")
    }
}

// MARK: - Services

struct HomebrewServicesScreen: View {
    @ObservedObject private var store = HomebrewStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        ScreenScaffold("Services", subtitle: "Which are running") {
            RefreshLine(state: store.servicesState, showsError: false) { store.loadServices(force: true) }
        } content: {
            AppsStateGate(
                state: store.servicesState,
                isEmpty: store.services.isEmpty,
                emptyIcon: "gearshape.2",
                emptyTitle: "No Homebrew services",
                emptyMessage: "Formulae with a service appear here.",
                errorDetails: store.issues[.services]?.details,
                errorSolution: store.issues[.services]?.solution,
                errorSolutionTitle: HomebrewIssueActionRunner.title(store.issues[.services]),
                errorSolutionAction: { HomebrewIssueActionRunner.run(store.issues[.services], store: store, nav: nav) },
                retry: { store.loadServices(force: true) }
            ) {
                LazyVStack(spacing: 2) {
                    ForEach(store.services) { service in
                        HomebrewServiceRow(service: service, store: store)
                    }
                }
            }
        }
        .task { store.loadServicesIfNeeded() }
    }
}

struct HomebrewServiceRow: View {
    let service: BrewService
    @ObservedObject var store: HomebrewStore

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: service.isRunning ? "play.circle.fill" : "stop.circle")
                .frame(width: 20)
                .foregroundStyle(service.isRunning ? Theme.success : Theme.faint)
            VStack(alignment: .leading, spacing: 2) {
                Text(service.name).font(Type.text(13, weight: .medium)).foregroundStyle(Theme.ink)
                Text("\(service.status)\(service.user.map { " · \($0)" } ?? "")")
                    .font(Type.mono(10))
                    .foregroundStyle(Theme.muted)
            }
            Spacer()
            if store.busy.contains("service-start:\(service.name)") || store.busy.contains("service-stop:\(service.name)") {
                ProgressView().controlSize(.small)
            }
            if service.isRunning {
                ConfirmButton(
                    title: "Stop",
                    message: "Stop the \(service.name) Homebrew service?",
                    kind: .secondary,
                    disabled: store.busy.contains("service-stop:\(service.name)")
                ) {
                    Task { await store.stopService(service) }
                }
            } else {
                ConfirmButton(
                    title: "Start",
                    message: "Start the \(service.name) Homebrew service?",
                    kind: .primary,
                    disabled: store.busy.contains("service-start:\(service.name)")
                ) {
                    Task { await store.startService(service) }
                }
            }
        }
        .padding(.vertical, 5)
    }
}

// MARK: - Taps

struct HomebrewTapsScreen: View {
    @ObservedObject private var store = HomebrewStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var newTap = ""

    var body: some View {
        ScreenScaffold("Taps", subtitle: "Extra Homebrew repositories") {
            RefreshLine(state: store.tapsState, showsError: false) { store.loadTaps(force: true) }
        } content: {
            HStack(spacing: 10) {
                TextField("user/repo", text: $newTap)
                    .textFieldStyle(EditorialTextFieldStyle())
                Button("Add Tap") {
                    Task {
                        await store.addTap(newTap)
                        newTap = ""
                    }
                }
                .buttonStyle(EditorialButtonStyle(kind: .primary))
                .disabled(newTap.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || store.busy.contains("tap-add:\(newTap)"))
            }
            AppsStateGate(
                state: store.tapsState,
                isEmpty: store.taps.isEmpty,
                emptyIcon: "square.stack.3d.up",
                emptyTitle: "No taps",
                emptyMessage: "Add a repository with user/repo.",
                errorDetails: store.issues[.taps]?.details,
                errorSolution: store.issues[.taps]?.solution,
                errorSolutionTitle: HomebrewIssueActionRunner.title(store.issues[.taps]),
                errorSolutionAction: { HomebrewIssueActionRunner.run(store.issues[.taps], store: store, nav: nav) },
                retry: { store.loadTaps(force: true) }
            ) {
                LazyVStack(spacing: 2) {
                    ForEach(store.taps) { tap in
                        HomebrewTapRow(tap: tap, store: store)
                    }
                }
            }
        }
        .task { store.loadTapsIfNeeded() }
    }
}

struct HomebrewTapRow: View {
    let tap: BrewTap
    @ObservedObject var store: HomebrewStore

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "square.stack.3d.up")
                .frame(width: 20)
                .foregroundStyle(Theme.accent)
            VStack(alignment: .leading, spacing: 2) {
                Text(tap.name).font(Type.text(13, weight: .medium)).foregroundStyle(Theme.ink)
                if let path = tap.path {
                    Text(Format.abbreviated(path)).font(Type.mono(10)).foregroundStyle(Theme.muted).lineLimit(1).truncationMode(.middle)
                }
            }
            Spacer()
            if store.busy.contains("tap-remove:\(tap.name)") {
                ProgressView().controlSize(.small)
            }
            ConfirmButton(
                title: "Remove",
                message: "Remove the \(tap.name) tap? Packages installed from it stay installed.",
                kind: .destructive,
                disabled: store.busy.contains("tap-remove:\(tap.name)")
            ) {
                Task { await store.removeTap(tap) }
            }
        }
        .padding(.vertical, 5)
    }
}

// MARK: - Package detail

struct HomebrewPackageDetailScreen: View {
    let name: String
    @State private var info: BrewInfo?
    @State private var state: LoadState = .idle

    var body: some View {
        ScreenScaffold(info?.package.title ?? name, subtitle: "Homebrew package details") {
            RefreshLine(state: state, showsError: false) { load(force: true) }
        } content: {
            if case .loading = state, info == nil {
                LoadingPanel(text: "Reading \(name)…")
            }
            if case .failed(let message) = state, info == nil {
                ErrorPanel(message: message) { load(force: true) }
            }
            if let info {
                detail(info)
            }
        }
        .task { load() }
    }

    private func load(force: Bool = false) {
        if state.isLoading { return }
        if !force, state.loadedAt != nil { return }
        state = .loading("Reading \(name)…")
        Task {
            do {
                info = try await RustBackend.brewInfo(name)
                state = .loaded(Date())
            } catch {
                state = .failed(error.localizedDescription)
            }
        }
    }

    @ViewBuilder
    private func detail(_ info: BrewInfo) -> some View {
        let package = info.package
        TileGrid {
            StatTile(label: "Kind", value: package.kind.capitalized, icon: package.isCask ? "macwindow" : "shippingbox")
            StatTile(label: "Installed", value: package.version ?? "—", icon: "number")
            if let latest = package.latestVersion {
                StatTile(label: "Latest", value: latest, tint: Theme.warning, icon: "arrow.up.circle")
            }
            StatTile(label: "Size", value: package.bytes.map(Format.bytes) ?? "—", icon: "internaldrive")
            if let tap = package.tap {
                StatTile(label: "Tap", value: tap, icon: "square.stack.3d.up")
            }
        }
        Card("About") {
            VStack(alignment: .leading, spacing: 8) {
                if let description = package.description {
                    Text(description)
                        .font(Type.text(13))
                        .foregroundStyle(Theme.ink)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let homepage = info.homepage, let url = URL(string: homepage) {
                    Link(homepage, destination: url).font(Type.text(12))
                }
                detailRow("License", info.license)
                detailRow("Installed on request", info.installedOnRequest ? "Yes" : nil)
                if let latest = package.latestVersion, package.outdated {
                    detailRow("Available", latest)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        if let caveats = info.caveats, !caveats.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            Card("Caveats") {
                Text(caveats)
                    .font(Type.mono(11))
                    .foregroundStyle(Theme.ink)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        if !info.dependencies.isEmpty {
            Card("Dependencies") {
                Text(info.dependencies.joined(separator: ", "))
                    .font(Type.mono(11))
                    .foregroundStyle(Theme.muted)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        if !info.requiredBy.isEmpty {
            Card("Required by") {
                Text(info.requiredBy.joined(separator: ", "))
                    .font(Type.mono(11))
                    .foregroundStyle(Theme.muted)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        if !info.artifacts.isEmpty {
            Card("Artifacts") {
                Text(info.artifacts.joined(separator: "\n"))
                    .font(Type.mono(11))
                    .foregroundStyle(Theme.muted)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

    @ViewBuilder
    private func detailRow(_ label: String, _ value: String?) -> some View {
        if let value {
            HStack {
                Text(label).font(Type.text(12)).foregroundStyle(Theme.muted)
                Spacer()
                Text(value).font(Type.mono(11)).foregroundStyle(Theme.ink)
            }
        }
    }
}

// MARK: - PKG receipts

struct HomebrewPkgScreen: View {
    @ObservedObject private var store = PkgStore.shared
    @EnvironmentObject private var nav: Navigator
    @State private var query = ""
    @State private var pendingForget: PkgReceipt?

    private var visible: [PkgReceipt] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !needle.isEmpty else { return store.receipts }
        return store.receipts.filter { $0.id.lowercased().contains(needle) }
    }

    var body: some View {
        ScreenScaffold("PKG Receipts", subtitle: "Installer receipts registered with pkgutil") {
            RefreshLine(state: store.state, showsError: false) { store.load(force: true) }
        } content: {
            HStack(spacing: 12) {
                SearchField(text: $query, prompt: "Filter package receipts")
                Text(Format.count(store.receipts.count))
                    .font(Type.mono(11))
                    .foregroundStyle(Theme.muted)
            }
            AppsStateGate(
                state: store.state,
                isEmpty: visible.isEmpty,
                emptyIcon: "shippingbox",
                emptyTitle: "No package receipts",
                emptyMessage: "Installed .pkg receipts appear here. Forgetting one leaves installed files in place.",
                errorDetails: store.lastErrorDetails,
                errorSolution: store.lastIssue?.solution,
                errorSolutionTitle: HomebrewIssueActionRunner.title(store.lastIssue),
                errorSolutionAction: { HomebrewIssueActionRunner.run(store.lastIssue, store: HomebrewStore.shared, nav: nav) },
                retry: { store.load(force: true) }
            ) {
                LazyVStack(spacing: 2) {
                    ForEach(visible) { receipt in
                        HStack(spacing: 10) {
                            Image(systemName: "shippingbox")
                                .frame(width: 20)
                                .foregroundStyle(Theme.accent)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(receipt.id)
                                    .font(Type.text(13, weight: .medium))
                                    .foregroundStyle(Theme.ink)
                                    .lineLimit(1)
                                HStack(spacing: 8) {
                                    if let version = receipt.version {
                                        Text(version).font(Type.mono(10)).foregroundStyle(Theme.muted)
                                    }
                                    if let date = receipt.installedDate {
                                        Text(Format.relative(date)).font(Type.mono(10)).foregroundStyle(Theme.faint)
                                    }
                                    if let volume = receipt.volume {
                                        Text(volume).font(Type.mono(9)).foregroundStyle(Theme.faint)
                                    }
                                }
                            }
                            Spacer()
                            if store.busy.contains("forget:\(receipt.id)") {
                                ProgressView().controlSize(.small)
                            }
                            Button("Files") {
                                store.loadFiles(receipt.id)
                            }
                            .buttonStyle(EditorialButtonStyle(kind: .secondary))
                            Button("Forget") {
                                pendingForget = receipt
                            }
                            .buttonStyle(EditorialButtonStyle(kind: .destructive))
                            .disabled(store.busy.contains("forget:\(receipt.id)"))
                        }
                        .padding(.vertical, 5)
                    }
                }
            }
            if let id = store.selectedID {
                Card("Files · \(id) · \(Format.bytes(store.filesBytes))") {
                    switch store.filesState {
                    case .loading(let text):
                        LoadingPanel(text: text)
                    case .failed(let message):
                        ErrorPanel(message: message) { store.loadFiles(id) }
                    default:
                        if store.files.isEmpty {
                            Text("pkgutil reports no files for this receipt.")
                                .font(Type.text(12))
                                .foregroundStyle(Theme.muted)
                        } else {
                            Text(store.files.prefix(400).joined(separator: "\n"))
                                .font(Type.mono(10))
                                .foregroundStyle(Theme.ink)
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
            }
        }
        .task { store.loadIfNeeded() }
        .confirmationDialog(
            pendingForget.map { "Forget \($0.id)?" } ?? "",
            isPresented: Binding(get: { pendingForget != nil }, set: { if !$0 { pendingForget = nil } }),
            presenting: pendingForget
        ) { receipt in
            Button("Forget Receipt", role: .destructive) {
                Task { await store.forget(receipt) }
            }
        } message: { receipt in
            Text("Removes only the receipt for \(receipt.id). Installed files stay.")
        }
    }
}

// MARK: - Maintenance

struct HomebrewMaintenanceScreen: View {
    @ObservedObject private var store = HomebrewStore.shared

    var body: some View {
        ScreenScaffold("Maintenance", subtitle: "Update Homebrew itself, run doctor and clean old downloads") {
            RefreshLine(state: store.installedState, showsError: false) { store.loadInstalled(force: true) }
        } content: {
            TileGrid {
                StatTile(label: "Homebrew", value: store.brewVersion.isEmpty ? "—" : store.shortVersion, icon: "cup.and.saucer")
                StatTile(label: "Prefix", value: store.prefix.isEmpty ? "—" : Format.abbreviated(store.prefix), icon: "folder")
                StatTile(label: "Formulae", value: Format.count(store.formulae.count), icon: "shippingbox")
                StatTile(label: "Casks", value: Format.count(store.casks.count), icon: "macwindow")
            }
            Card("Homebrew") {
                HStack(spacing: 10) {
                    ConfirmButton(
                        title: "Update Homebrew",
                        message: "Run `brew update`?",
                        kind: .secondary,
                        disabled: store.busy.contains("update")
                    ) {
                        Task { await store.updateBrew() }
                    }
                    ConfirmButton(
                        title: "Run Doctor",
                        message: "Run `brew doctor`? It only reports problems.",
                        kind: .secondary,
                        disabled: store.busy.contains("doctor")
                    ) {
                        Task { await store.doctor() }
                    }
                    ConfirmButton(
                        title: "Cleanup",
                        message: "Run `brew cleanup --prune=all`? It deletes old downloads and versions.",
                        kind: .destructive,
                        disabled: store.busy.contains("cleanup")
                    ) {
                        Task { await store.cleanup() }
                    }
                }
                if let issue = store.issues[.action] {
                    ErrorPanel(
                        message: issue.message,
                        solution: issue.solution,
                        details: issue.details,
                        solutionTitle: HomebrewIssueActionRunner.title(issue),
                        solutionAction: { HomebrewIssueActionRunner.run(issue, store: store, nav: nil) }
                    )
                }
            }
            if let output = store.lastOutput, !output.isEmpty {
                Card("Last output") {
                    ScrollView {
                        Text(output)
                            .font(Type.mono(10))
                            .foregroundStyle(Theme.ink)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 260)
                }
            }
        }
        .task { store.loadInstalledIfNeeded() }
    }
}
