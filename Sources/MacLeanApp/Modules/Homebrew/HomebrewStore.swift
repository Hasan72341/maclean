import Combine
import Foundation
import MacLeanCore

/// Homebrew's state for the app. Every action is a Rust `maclean brew …`
/// call; this store only keeps the last answer, busy keys and the lists.
@MainActor
final class HomebrewStore: ObservableObject {
    static let shared = HomebrewStore()

    @Published private(set) var formulae: [BrewPackage] = []
    @Published private(set) var casks: [BrewPackage] = []
    @Published private(set) var brewVersion = ""
    @Published private(set) var prefix = ""
    @Published private(set) var installedState: LoadState = .idle
    @Published private(set) var outdatedPackages: [BrewPackage] = []
    @Published private(set) var outdatedState: LoadState = .idle

    @Published private(set) var searchResults: [BrewPackage] = []
    @Published private(set) var searchState: LoadState = .idle

    @Published private(set) var services: [BrewService] = []
    @Published private(set) var servicesState: LoadState = .idle

    @Published private(set) var taps: [BrewTap] = []
    @Published private(set) var tapsState: LoadState = .idle

    @Published private(set) var busy: Set<String> = []
    @Published private(set) var lastOutput: String?
    @Published private(set) var lastError: String?

    var packages: [BrewPackage] { formulae + casks }
    var outdated: [BrewPackage] { outdatedPackages }
    var isInstalled: Bool { !brewVersion.isEmpty }

    // MARK: Loading

    func loadInstalledIfNeeded() {
        if installedState == .idle { loadInstalled() }
    }

    func loadInstalled(force: Bool = false) {
        if installedState.isLoading { return }
        if !force, installedState.loadedAt != nil { return }
        installedState = .loading("Reading Homebrew formulae and casks…")
        Task {
            do {
                let list = try await RustBackend.brewInstalled()
                formulae = list.formulae
                casks = list.casks
                brewVersion = list.brewVersion
                prefix = list.prefix
                installedState = .loaded(Date())
                lastError = nil
            } catch {
                installedState = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    func loadServicesIfNeeded() {
        if servicesState == .idle { loadServices() }
    }

    func loadServices(force: Bool = false) {
        if servicesState.isLoading { return }
        if !force, servicesState.loadedAt != nil { return }
        servicesState = .loading("Reading brew services…")
        Task {
            do {
                services = try await RustBackend.brewServices()
                servicesState = .loaded(Date())
                lastError = nil
            } catch {
                servicesState = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    func loadTapsIfNeeded() {
        if tapsState == .idle { loadTaps() }
    }

    func loadTaps(force: Bool = false) {
        if tapsState.isLoading { return }
        if !force, tapsState.loadedAt != nil { return }
        tapsState = .loading("Reading installed taps…")
        Task {
            do {
                taps = try await RustBackend.brewTaps()
                tapsState = .loaded(Date())
                lastError = nil
            } catch {
                tapsState = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    /// The expensive query. Only the Outdated screen calls this; the overview
    /// deliberately never does, so opening Homebrew stays responsive.
    func loadOutdatedIfNeeded() {
        if outdatedState == .idle { loadOutdated() }
    }

    func loadOutdated(force: Bool = false) {
        if outdatedState.isLoading { return }
        if !force, outdatedState.loadedAt != nil { return }
        outdatedState = .loading("Asking Homebrew for outdated packages…")
        Task {
            do {
                let list = try await RustBackend.brewOutdated()
                outdatedPackages = list.formulae + list.casks
                outdatedState = .loaded(Date())
                lastError = nil
            } catch {
                outdatedState = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    func search(_ query: String) async {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            searchResults = []
            searchState = .idle
            return
        }
        searchState = .loading("Searching Homebrew for \(trimmed)…")
        do {
            let result = try await RustBackend.brewSearch(trimmed)
            searchResults = result.formulae + result.casks
            searchState = .loaded(Date())
            lastError = nil
        } catch {
            searchState = .failed(error.localizedDescription)
            lastError = error.localizedDescription
        }
    }

    // MARK: Actions

    func install(_ package: BrewPackage) async {
        await act("install:\(package.name)") {
            try await RustBackend.brewInstall(package.name, cask: package.isCask)
        }
        loadInstalled(force: true)
        loadOutdated(force: true)
    }

    func uninstall(_ package: BrewPackage) async {
        await act("uninstall:\(package.name)") {
            try await RustBackend.brewUninstall(package.name, cask: package.isCask, zap: package.isCask)
        }
        loadInstalled(force: true)
        loadOutdated(force: true)
    }

    func upgrade(_ package: BrewPackage) async {
        await act("upgrade:\(package.name)") {
            try await RustBackend.brewUpgrade(package.name, cask: package.isCask)
        }
        loadInstalled(force: true)
        loadOutdated(force: true)
    }

    func upgradeAll() async {
        await act("upgrade-all") {
            try await RustBackend.brewUpgradeAll()
        }
        loadInstalled(force: true)
        loadOutdated(force: true)
    }

    func startService(_ service: BrewService) async {
        await act("service-start:\(service.name)") {
            try await RustBackend.brewStartService(service.name)
        }
        loadServices(force: true)
    }

    func stopService(_ service: BrewService) async {
        await act("service-stop:\(service.name)") {
            try await RustBackend.brewStopService(service.name)
        }
        loadServices(force: true)
    }

    func addTap(_ name: String) async {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        await act("tap-add:\(trimmed)") {
            try await RustBackend.brewAddTap(trimmed)
        }
        loadTaps(force: true)
    }

    func removeTap(_ tap: BrewTap) async {
        await act("tap-remove:\(tap.name)") {
            try await RustBackend.brewRemoveTap(tap.name)
        }
        loadTaps(force: true)
    }

    func updateBrew() async {
        await act("update") {
            try await RustBackend.brewUpdate()
        }
        loadInstalled(force: true)
    }

    func cleanup() async {
        await act("cleanup") {
            try await RustBackend.brewCleanup()
        }
    }

    func doctor() async {
        await act("doctor") {
            try await RustBackend.brewDoctor()
        }
    }

    private func act(_ key: String, _ work: () async throws -> BrewAction) async {
        guard !busy.contains(key) else { return }
        busy.insert(key)
        defer { busy.remove(key) }
        do {
            let action = try await work()
            lastOutput = action.output
            lastError = nil
            var summary = RemovalSummary()
            summary.removed = action.apply ? 1 : 0
            ActivityLog.shared.record("Homebrew", action.command, summary, detail: action.output)
            ToastCenter.shared.show(action.apply ? "Homebrew: \(action.command)" : action.command)
        } catch {
            lastError = error.localizedDescription
            ToastCenter.shared.show(error.localizedDescription, error: true)
        }
    }
}
