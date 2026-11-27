import Combine
import CoreServices
import Foundation
import MacLeanCore

/// Homebrew's state for the app. Every action is a Rust `maclean brew …`
/// call; this store only keeps the last answer, busy keys and the lists.
@MainActor
final class HomebrewStore: ObservableObject {
    static let shared = HomebrewStore()

    private static let cacheURL: URL = {
        let directory = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
        return directory
            .appendingPathComponent("xyz.nyora.maclean", isDirectory: true)
            .appendingPathComponent("homebrew-cache.json")
    }()
    private static let installedTTL: TimeInterval = 15 * 60
    private static let outdatedTTL: TimeInterval = 15 * 60
    private static let servicesTTL: TimeInterval = 5 * 60
    private static let tapsTTL: TimeInterval = 60 * 60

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

    private var stream: FSEventStreamRef?
    private var refreshWork: DispatchWorkItem?
    private var startedWatching = false

    var packages: [BrewPackage] { formulae + casks }
    var outdated: [BrewPackage] { outdatedPackages }
    var isInstalled: Bool { !brewVersion.isEmpty }

    private init() {
        restoreCache()
    }

    // MARK: Loading

    func loadInstalledIfNeeded() {
        if installedState == .idle {
            loadInstalled()
            return
        }
        if let loadedAt = installedState.loadedAt, Date().timeIntervalSince(loadedAt) > Self.installedTTL {
            loadInstalled(force: true)
        }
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
                saveCache()
                startWatchingIfNeeded()
            } catch {
                installedState = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    func loadServicesIfNeeded() {
        if servicesState == .idle {
            loadServices()
            return
        }
        if let loadedAt = servicesState.loadedAt, Date().timeIntervalSince(loadedAt) > Self.servicesTTL {
            loadServices(force: true)
        }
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
                saveCache()
            } catch {
                servicesState = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    func loadTapsIfNeeded() {
        if tapsState == .idle {
            loadTaps()
            return
        }
        if let loadedAt = tapsState.loadedAt, Date().timeIntervalSince(loadedAt) > Self.tapsTTL {
            loadTaps(force: true)
        }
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
                saveCache()
            } catch {
                tapsState = .failed(error.localizedDescription)
                lastError = error.localizedDescription
            }
        }
    }

    /// The expensive query. Only the Outdated screen calls this; the overview
    /// deliberately never does, so opening Homebrew stays responsive.
    func loadOutdatedIfNeeded() {
        if outdatedState == .idle {
            loadOutdated()
            return
        }
        if let loadedAt = outdatedState.loadedAt, Date().timeIntervalSince(loadedAt) > Self.outdatedTTL {
            loadOutdated(force: true)
        }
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
                saveCache()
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

    // MARK: - Disk cache

    private func restoreCache() {
        guard let data = try? Data(contentsOf: Self.cacheURL),
              let cache = try? JSONDecoder().decode(HomebrewCache.self, from: data),
              cache.version == HomebrewCache.currentVersion else { return }
        if let list = cache.installed, let date = cache.installedAt {
            formulae = list.formulae
            casks = list.casks
            brewVersion = list.brewVersion
            prefix = list.prefix
            installedState = .loaded(date)
        }
        if let list = cache.outdated, let date = cache.outdatedAt {
            outdatedPackages = list.formulae + list.casks
            outdatedState = .loaded(date)
        }
        if let services = cache.services, let date = cache.servicesAt {
            self.services = services
            servicesState = .loaded(date)
        }
        if let taps = cache.taps, let date = cache.tapsAt {
            self.taps = taps
            tapsState = .loaded(date)
        }
    }

    private func saveCache() {
        var cache = HomebrewCache(version: HomebrewCache.currentVersion)
        if case .loaded(let date) = installedState {
            cache.installed = BrewList(
                brewVersion: brewVersion,
                prefix: prefix,
                formulae: formulae,
                casks: casks
            )
            cache.installedAt = date
        }
        if case .loaded(let date) = outdatedState {
            cache.outdated = BrewList(
                brewVersion: brewVersion,
                prefix: prefix,
                formulae: outdatedPackages.filter { $0.kind == "formula" },
                casks: outdatedPackages.filter { $0.kind == "cask" }
            )
            cache.outdatedAt = date
        }
        if case .loaded(let date) = servicesState {
            cache.services = services
            cache.servicesAt = date
        }
        if case .loaded(let date) = tapsState {
            cache.taps = taps
            cache.tapsAt = date
        }
        let directory = Self.cacheURL.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        if let data = try? JSONEncoder().encode(cache) {
            try? data.write(to: Self.cacheURL, options: .atomic)
        }
    }

    // MARK: - Homebrew directory watcher

    /// `brew` writes into the prefix without telling the app. Watch the
    /// Cellar/Caskroom/Taps directories so an install, uninstall or upgrade
    /// refreshes the cache a moment later instead of waiting for the TTL.
    private func startWatchingIfNeeded() {
        guard !startedWatching, !prefix.isEmpty else { return }
        startedWatching = true
        var context = FSEventStreamContext(
            version: 0,
            info: Unmanaged.passUnretained(self).toOpaque(),
            retain: nil,
            release: nil,
            copyDescription: nil
        )
        let callback: FSEventStreamCallback = { _, info, _, _, _, _ in
            guard let info else { return }
            let store = Unmanaged<HomebrewStore>.fromOpaque(info).takeUnretainedValue()
            DispatchQueue.main.async {
                MainActor.assumeIsolated {
                    store.scheduleRefresh()
                }
            }
        }
        let paths = [prefix] as CFArray
        stream = FSEventStreamCreate(
            kCFAllocatorDefault,
            callback,
            &context,
            paths,
            FSEventStreamEventId(kFSEventStreamEventIdSinceNow),
            1.0,
            UInt32(kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer | kFSEventStreamCreateFlagWatchRoot)
        )
        if let stream {
            FSEventStreamSetDispatchQueue(stream, DispatchQueue.main)
            FSEventStreamStart(stream)
        }
    }

    private func scheduleRefresh() {
        refreshWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.loadInstalled(force: true)
                self.loadTaps(force: true)
                if self.outdatedState.loadedAt != nil { self.loadOutdated(force: true) }
                if self.servicesState.loadedAt != nil { self.loadServices(force: true) }
            }
        }
        refreshWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.5, execute: work)
    }
}

private struct HomebrewCache: Codable {
    static let currentVersion = 1

    var version = HomebrewCache.currentVersion
    var installed: BrewList? = nil
    var installedAt: Date? = nil
    var outdated: BrewList? = nil
    var outdatedAt: Date? = nil
    var services: [BrewService]? = nil
    var servicesAt: Date? = nil
    var taps: [BrewTap]? = nil
    var tapsAt: Date? = nil
}
