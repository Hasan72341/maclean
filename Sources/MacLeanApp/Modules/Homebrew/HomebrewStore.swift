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
    /// What the last check found, one line each; nil before the first check.
    @Published private(set) var checkFindings: [String]?
    /// The last failure of each kind of request, cleared when that request
    /// next succeeds, so a panel shows its own error and not another's.
    @Published private(set) var issues: [HomebrewOperation: HomebrewIssue] = [:]

    private var stream: FSEventStreamRef?
    private var refreshWork: DispatchWorkItem?
    private var startedWatching = false

    var packages: [BrewPackage] { formulae + casks }
    var outdated: [BrewPackage] { outdatedPackages }
    var isInstalled: Bool { !brewVersion.isEmpty }
    /// "Homebrew 6.0.9-94-g60d0bf8" read as "6.0.9".
    var shortVersion: String {
        let version = brewVersion.replacingOccurrences(of: "Homebrew ", with: "")
        return String(version.split(separator: "-").first ?? Substring(version))
    }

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
                issues[.installed] = nil
                saveCache()
                startWatchingIfNeeded()
            } catch {
                installedState = .failed(fail(.installed, error).message)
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
                issues[.services] = nil
                saveCache()
            } catch {
                servicesState = .failed(fail(.services, error).message)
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
                issues[.taps] = nil
                saveCache()
            } catch {
                tapsState = .failed(fail(.taps, error).message)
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
                issues[.outdated] = nil
                saveCache()
            } catch {
                outdatedState = .failed(fail(.outdated, error).message)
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
            issues[.search] = nil
        } catch {
            searchState = .failed(fail(.search, error).message)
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
            let action = try await RustBackend.brewDoctor()
            checkFindings = Self.findings(in: action.output)
            return action
        }
    }

    /// The headline of each problem `brew doctor` reports.
    nonisolated static func findings(in output: String) -> [String] {
        output.split(separator: "\n").compactMap { line in
            for mark in ["Warning: ", "Error: "] where line.hasPrefix(mark) { return String(line.dropFirst(mark.count)) }
            return nil
        }
    }

    private func act(_ key: String, _ work: () async throws -> BrewAction) async {
        guard !busy.contains(key) else { return }
        busy.insert(key)
        defer { busy.remove(key) }
        do {
            let action = try await work()
            issues[.action] = nil
            var summary = RemovalSummary()
            summary.removed = action.apply ? 1 : 0
            ActivityLog.shared.record("Homebrew", action.command, summary, detail: action.output)
            ToastCenter.shared.show("Homebrew: done")
        } catch {
            let issue = fail(.action, error)
            ToastCenter.shared.show("\(issue.message) — \(issue.solution)", error: true)
        }
    }

    private func fail(_ operation: HomebrewOperation, _ error: Error) -> HomebrewIssue {
        let issue = HomebrewIssue.from(error)
        issues[operation] = issue
        return issue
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

/// The kinds of Homebrew request whose failures are kept apart.
enum HomebrewOperation: Hashable {
    case installed, services, taps, outdated, search
    /// install, upgrade, services start/stop, taps, update, cleanup, doctor.
    case action
}

private struct HomebrewCache: Codable {
    static let currentVersion = 2  // 2: packages carry on-disk sizes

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
