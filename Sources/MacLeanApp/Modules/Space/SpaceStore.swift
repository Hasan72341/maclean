import AppKit
import Combine
import Foundation
import MacLeanCore
import SwiftUI

@MainActor
final class SpaceStore: ObservableObject {
    static let shared = SpaceStore()

    // Live
    /// Free space and the share in use at each sample the monitor took. Live:
    /// read by the slots that draw them, and not announced, so a sample
    /// rebuilds no view.
    private(set) var freeHistory: [Double] = []
    private(set) var usedHistory: [Double] = []
    @Published var progress: [String: SpaceProgressInfo] = [:]
    private var activeJobs: [String: SpaceProgress] = [:]

    // Overview
    @Published private(set) var breakdown: [SpaceFolderUsage] = []
    @Published private(set) var breakdownState: LoadState = .idle



    // Large & old
    @Published private(set) var largeFiles: [SpaceFile] = []
    @Published private(set) var largeState: LoadState = .idle
    @Published var largeMinMB: Int = 100
    @Published var largeOlderDays: Int = 0

    // Duplicates
    @Published private(set) var duplicates: [DuplicateGroup] = []
    @Published private(set) var dupInfo: [String: SpaceFile] = [:]
    @Published private(set) var dupState: LoadState = .idle
    @Published var dupRoots: [String] = [SpacePaths.url("Downloads").path, SpacePaths.url("Documents").path]
    @Published var dupMinMB: Double = 1

    // Similar images
    @Published private(set) var similar: [SimilarImageGroup] = []
    @Published private(set) var similarInfo: [String: SpaceFile] = [:]
    @Published private(set) var similarState: LoadState = .idle
    @Published var similarRoots: [String] = [SpacePaths.url("Pictures").path, SpacePaths.url("Downloads").path, SpacePaths.url("Desktop").path]
    @Published var similarDistance: Double = 8

    // Disk images
    @Published private(set) var diskImages: [Artifact] = []
    @Published private(set) var diskImagesState: LoadState = .idle
    @Published var diskImageAgeDays: Int = 30
    @Published var diskImageMinMB: Int = 100

    // Project build files
    @Published private(set) var projectArtifacts: [Artifact] = []
    @Published private(set) var projectArtifactsState: LoadState = .idle
    /// The folders searched for build files, shared with `maclean purge`.
    @Published private(set) var purgeFolders: PurgeFolders?
    /// Those of `purgeFolders` that exist, checked once when the list is read.
    @Published private(set) var purgeFoldersPresent: [String] = []
    @Published private(set) var purgeFoldersError: String?
    @Published var projectRecentDays: Int = 7
    @Published var projectMinMB: Int = 0
    /// The purge list's picks, kept here so a rescan, which rebuilds the
    /// list, keeps what was ticked or unticked by hand.
    @Published var purgeSelection = Set<String>()
    @Published var purgeQuery = ""
    @Published var purgeKind = "All kinds"
    /// Folders already given the engine's preselection once.
    private var purgeSeeded = Set<String>()
    private var projectScanRunning = false
    private var projectRescanQueued = false

    /// True while `clean` runs, so lists can hold their actions.
    @Published private(set) var cleaning = false
    private var cleanRuns = 0

    // Downloads
    @Published private(set) var downloads: [SpaceFile] = []
    @Published private(set) var downloadsState: LoadState = .idle

    // File types
    @Published private(set) var typeReport: SpaceTypeReport?
    @Published private(set) var typeState: LoadState = .idle
    @Published var typeRoot: String = SpacePaths.home

    // Cloud
    @Published private(set) var cloud: CloudScan?
    @Published private(set) var cloudState: LoadState = .idle

    // Mail
    @Published private(set) var mail: [Artifact] = []
    @Published private(set) var mailState: LoadState = .idle

    // Empty folders / archives
    @Published private(set) var emptyFolders: [SpaceFile] = []
    @Published private(set) var emptyState: LoadState = .idle
    @Published private(set) var archives: [SpaceFile] = []
    @Published private(set) var archivesState: LoadState = .idle

    // Trash / volumes
    @Published private(set) var trash: [SpaceFile] = []
    @Published private(set) var trashState: LoadState = .idle
    @Published private(set) var volumes: [SpaceVolume] = []
    @Published private(set) var volumesState: LoadState = .idle

    private var sampler: AnyCancellable?

    init() {
        // The monitor's own samples, which stop when nobody is looking: a
        // timer here used to run for as long as the app did.
        sampler = SystemMonitor.shared.snapshotUpdates.sink { [weak self] snapshot in
            MainActor.assumeIsolated {
                guard let self, snapshot.disk.total > 0 else { return }
                Self.push(&self.freeHistory, Double(snapshot.disk.available))
                Self.push(&self.usedHistory, snapshot.disk.usedFraction * 100)
            }
        }
    }

    private static func push(_ array: inout [Double], _ value: Double) {
        array.append(value)
        if array.count > SystemMonitor.historyLength { array.removeFirst(array.count - SystemMonitor.historyLength) }
    }

    // MARK: - Job progress

    private func begin(_ key: String) -> (SpaceProgress, Task<Void, Never>) {
        activeJobs[key]?.cancel()
        let p = SpaceProgress()
        activeJobs[key] = p
        progress[key] = SpaceProgressInfo()
        let poll = Task { @MainActor [weak self] in
            while !Task.isCancelled {
                self?.progress[key] = p.snapshot
                try? await Task.sleep(nanoseconds: 200_000_000)
            }
        }
        return (p, poll)
    }

    private func end(_ key: String, _ p: SpaceProgress, _ poll: Task<Void, Never>) {
        poll.cancel()
        progress[key] = p.snapshot
        if activeJobs[key] === p { activeJobs[key] = nil }
    }

    func cancel(_ key: String) { activeJobs[key]?.cancel() }

    /// Runs a search in the engine. The scan's progress follows it, and
    /// stopping the scan ends it with what it had found.
    private func find(
        _ mode: RustBackend.FindMode,
        roots: [String] = [],
        progress p: SpaceProgress
    ) async -> Result<RustBackend.FindOutcome, Error> {
        let task = Task {
            try await RustBackend.find(roots: roots, mode: mode) {
                p.set(scanned: $0.scanned, matched: $0.matched, current: $0.current)
            }
        }
        p.whenCancelled { task.cancel() }
        do {
            let outcome = try await task.value
            p.set(scanned: outcome.progress.scanned, matched: outcome.progress.matched, current: outcome.progress.current)
            return .success(outcome)
        } catch {
            return .failure(error)
        }
    }

    func isCancelled(_ key: String) -> Bool { activeJobs[key]?.isCancelled ?? false }

    // MARK: - Overview breakdown

    static let homeFolders: [(String, String)] = [
        ("Desktop", "menubar.dock.rectangle"), ("Documents", "doc.on.doc"), ("Downloads", "arrow.down.circle"),
        ("Library", "building.columns"), ("Movies", "film"), ("Music", "music.note"), ("Pictures", "photo.on.rectangle"),
        ("Developer", "hammer"), ("Applications", "square.grid.2x2"), (".Trash", "trash"),
    ]

    func loadBreakdown(force: Bool = false) async {
        if breakdownState.isLoading || (!force && breakdownState.loadedAt != nil) { return }
        breakdownState = .loading("Measuring home folders…")
        let folders = Self.homeFolders.map { (name: $0.0, icon: $0.1, url: SpacePaths.url($0.0)) }
        let paths = folders.map { $0.url.path }
        do {
            let input = try JSONEncoder().encode(paths)
            let measured = try await RustBackend.json(
                [EngineFiles.Entry].self, ["measure"], stdin: input, timeout: RustBackend.scanTimeout
            )
            try Task.checkCancellation()
            breakdown = zip(folders, measured).compactMap { folder, entry in
                guard entry.exists else { return nil }
                return SpaceFolderUsage(name: folder.name == ".Trash" ? "Trash" : folder.name, path: entry.path,
                                        bytes: entry.bytes, files: entry.files, icon: folder.icon)
            }.sorted { $0.bytes > $1.bytes }
            breakdownState = .loaded(Date())
        } catch {
            breakdownState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    // MARK: - Large & old files

    func scanLarge() async {
        let key = "large"
        largeState = .loading("Searching your home folder for large files…")
        let (p, poll) = begin(key)
        let outcome = await find(.large(minBytes: 50 * 1_048_576), progress: p)
        end(key, p, poll)
        switch outcome {
        case .success(let found):
            largeFiles = found.files.map(SpaceFile.init(found:)).sorted { $0.bytes > $1.bytes }
            largeState = found.cancelled ? .failed("Scan stopped — showing \(largeFiles.count) results found so far") : .loaded(Date())
        case .failure(let error):
            largeState = .failed(error.localizedDescription)
        }
    }

    var filteredLarge: [SpaceFile] {
        let min = Int64(largeMinMB) * 1_048_576
        let cutoff = largeOlderDays > 0 ? Date().addingTimeInterval(-Double(largeOlderDays) * 86_400) : nil
        return largeFiles.filter { f in
            guard f.bytes >= min else { return false }
            if let cutoff { return (f.modified ?? .distantPast) < cutoff }
            return true
        }
    }

    // MARK: - Duplicates

    func scanDuplicates() async {
        dupState = .loading("Hashing files with matching sizes…")
        let roots = dupRoots
        let minBytes = Int64(dupMinMB * 1_048_576)
        do {
            let groups = try await RustBackend.duplicates(paths: roots, minBytes: max(1, minBytes))
            let paths = groups.flatMap(\.paths)
            let info = await engine { () -> [String: SpaceFile] in
                var map: [String: SpaceFile] = [:]
                for path in paths { if let f = SpaceFile.load(path, measure: false) { map[path] = f } }
                return map
            }
            duplicates = groups
            dupInfo = info
            dupState = .loaded(Date())
        } catch {
            dupState = .failed(error.localizedDescription)
        }
    }

    func duplicateGroup(_ hash: String) -> DuplicateGroup? { duplicates.first { $0.hash == hash } }

    /// Paths to remove so that only the newest (or oldest) copy of each group remains.
    func duplicateCopies(keepNewest: Bool, in groups: [DuplicateGroup]? = nil) -> Set<String> {
        var out = Set<String>()
        for group in groups ?? duplicates {
            let sorted = group.paths.sorted {
                let a = dupInfo[$0]?.modified ?? .distantPast, b = dupInfo[$1]?.modified ?? .distantPast
                return keepNewest ? a > b : a < b
            }
            for path in sorted.dropFirst() where SpaceSafety.canRemove(path) { out.insert(path) }
        }
        return out
    }

    // MARK: - Similar images

    func scanSimilar() async {
        similarState = .loading("Fingerprinting images…")
        let roots = similarRoots
        let distance = Int(similarDistance)
        do {
            let groups = try await RustBackend.similarImages(paths: roots, maxDistance: distance)
            let paths = groups.flatMap(\.paths)
            let info = await engine { () -> [String: SpaceFile] in
                var map: [String: SpaceFile] = [:]
                for path in paths { if let f = SpaceFile.load(path, measure: false) { map[path] = f } }
                return map
            }
            similar = groups
            similarInfo = info
            similarState = .loaded(Date())
        } catch {
            similarState = .failed(error.localizedDescription)
        }
    }

    func similarGroup(_ key: String) -> SimilarImageGroup? { similar.first { $0.paths.first == key } }

    // MARK: - Disk images

    func scanDiskImages() async {
        guard !diskImagesState.isLoading else { return }
        diskImagesState = .loading("Looking for disk images…")
        do {
            diskImages = try await RustBackend.diskImages(olderThanDays: diskImageAgeDays, minBytes: Int64(diskImageMinMB) * 1_048_576)
            diskImagesState = .loaded(Date())
        } catch {
            diskImagesState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    // MARK: - Project build files

    /// Reads, or adds to, removes from or resets, the folders searched.
    func editPurgeFolders(add: [String] = [], remove: [String] = [], reset: Bool = false) async {
        do {
            let folders = try await RustBackend.purgeFolders(add: add, remove: remove, reset: reset)
            let paths = folders.paths
            purgeFoldersPresent = await Task.detached { paths.filter { FileManager.default.fileExists(atPath: $0) } }.value
            purgeFolders = folders
            purgeFoldersError = nil
            // Results from the old folders would mislead: look again, after
            // the scan that is running if there is one.
            let changed = !add.isEmpty || !remove.isEmpty || reset
            if changed && projectScanRunning {
                projectRescanQueued = true
            } else if changed && projectArtifactsState != .idle {
                Task { await scanProjectArtifacts() }
            }
        } catch {
            purgeFoldersError = error.localizedDescription
        }
    }

    /// One scan at a time: a second request while one runs is dropped, and a
    /// change of folders queues one more scan after it.
    func scanProjectArtifacts() async {
        guard !projectScanRunning else { return }
        projectScanRunning = true
        defer { projectScanRunning = false }
        repeat {
            projectRescanQueued = false
            if await runProjectScan() == false { projectRescanQueued = false }
        } while projectRescanQueued
    }

    /// False when the scan was stopped.
    private func runProjectScan() async -> Bool {
        let key = "projects"
        projectArtifactsState = .loading("Looking for project build folders…")
        let (p, poll) = begin(key)
        let recent = projectRecentDays
        let minBytes = Int64(projectMinMB) * 1_048_576
        let task = Task { try await RustBackend.projectArtifacts(recentDays: recent, minBytes: minBytes) }
        p.whenCancelled { task.cancel() }
        do {
            let found = try await task.value
            p.set(scanned: found.count, matched: found.count, current: "")
            end(key, p, poll)
            // A job something else replaced reports nothing.
            guard !p.isCancelled else {
                projectArtifactsState = .failed("Scan stopped")
                return false
            }
            projectArtifacts = found
            seedPurgeSelection()
            projectArtifactsState = .loaded(Date())
            return true
        } catch {
            end(key, p, poll)
            projectArtifactsState = p.isCancelled ? .failed("Scan stopped") : .failed(error.localizedDescription)
            return !p.isCancelled
        }
    }

    /// Picks what the engine preselects, once per folder, so later scans
    /// don't undo what was unticked by hand.
    private func seedPurgeSelection() {
        let fresh = projectArtifacts.filter { !purgeSeeded.contains($0.path) }
        purgeSelection.formUnion(fresh.filter(\.autoselect).map(\.path))
        purgeSeeded.formUnion(fresh.map(\.path))
        purgeSelection.formIntersection(projectArtifacts.map(\.path))
    }

    // MARK: - Downloads

    func scanDownloads() async {
        downloadsState = .loading("Analysing Downloads…")
        let root = SpacePaths.url("Downloads")
        let result: Result<[SpaceFile], SpaceError> = await engine {
            let fm = FileManager.default
            guard let entries = try? fm.contentsOfDirectory(at: root, includingPropertiesForKeys: Array(SpaceFile.keys), options: [.skipsHiddenFiles]) else {
                return .failure(SpaceError(message: "Cannot read ~/Downloads. Grant Full Disk Access or Files & Folders permission."))
            }
            var out: [SpaceFile] = []
            for url in entries {
                guard let values = try? url.resourceValues(forKeys: SpaceFile.keys), values.isSymbolicLink != true else { continue }
                out.append(SpaceFile.make(url, values))
            }
            return .success(SpaceFile.measuringFolders(out).sorted { $0.bytes > $1.bytes })
        }
        switch result {
        case .success(let files):
            downloads = files
            downloadsState = .loaded(Date())
        case .failure(let error):
            downloadsState = .failed(error.message)
        }
    }

    nonisolated static func isStaleInstaller(_ f: SpaceFile) -> Bool {
        guard SpaceKind.installerExtensions.contains(f.ext) else { return false }
        guard let date = f.ageReference else { return false }
        return Date().timeIntervalSince(date) > 30 * 86_400
    }

    // MARK: - File types

    func scanTypes() async {
        let key = "types"
        typeState = .loading("Classifying files…")
        let (p, poll) = begin(key)
        let root = typeRoot
        let outcome = await find(
            .kinds(SpaceKind.extensionsByKind, other: SpaceKind.other.rawValue, keepBytes: 256 * 1024, keep: 3_000),
            roots: [root],
            progress: p
        )
        end(key, p, poll)
        switch outcome {
        case .success(let found):
            guard let kinds = found.kinds, !found.cancelled else {
                typeState = .failed("Scan stopped")
                return
            }
            var report = SpaceTypeReport(root: root)
            report.stats = kinds.stats.mapValues { SpaceKindStat(bytes: $0.bytes, count: $0.count) }
            report.extensions = kinds.extensions.mapValues { SpaceKindStat(bytes: $0.bytes, count: $0.count) }
            report.files = kinds.files.mapValues { $0.map(SpaceFile.init(found:)) }
            typeReport = report
            typeState = .loaded(Date())
        case .failure(let error):
            typeState = .failed(error.localizedDescription)
        }
    }

    // MARK: - Cloud

    func scanCloud() async {
        guard !cloudState.isLoading else { return }
        cloudState = .loading("Measuring cloud storage folders…")
        do {
            cloud = try await RustBackend.cloud()
            cloudState = .loaded(Date())
        } catch {
            cloudState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    func cloudLocation(_ path: String) -> CloudLocation? { cloud?.locations.first { $0.path == path } }

    func cloudFiles(under path: String?) -> [SpaceFile] {
        (cloud?.largeFiles ?? [])
            .filter { path == nil || $0.path.hasPrefix(path! + "/") }
            .map { SpaceFile(path: $0.path, bytes: $0.bytes, modified: $0.modified) }
    }

    /// Removes local copies of iCloud Drive files while keeping them in iCloud.
    func evict(_ files: [SpaceFile]) async -> RemovalSummary {
        let paths = files.map(\.path)
        let sizes = Dictionary(files.map { ($0.path, $0.bytes) }, uniquingKeysWith: { a, _ in a })
        let summary: RemovalSummary = await engine {
            var s = RemovalSummary()
            for path in paths {
                do {
                    try FileManager.default.evictUbiquitousItem(at: URL(fileURLWithPath: path))
                    s.removed += 1
                    s.bytes += sizes[path] ?? 0
                } catch {
                    s.failures.append((path, error.localizedDescription))
                }
            }
            return s
        }
        ActivityLog.shared.record("Space", "Removed local iCloud copies", summary)
        await scanCloud()
        return summary
    }

    // MARK: - Mail

    func scanMail() async {
        guard !mailState.isLoading else { return }
        mailState = .loading("Reading Mail attachment folders…")
        do {
            mail = try await RustBackend.mailAttachments()
            let mailDir = SpacePaths.url("Library/Mail").path
            if mail.isEmpty, FileManager.default.fileExists(atPath: mailDir), !FileManager.default.isReadableFile(atPath: mailDir) {
                mailState = .failed("Mail data is protected. Grant Full Disk Access to MacLean to scan attachments.")
                return
            }
            mailState = .loaded(Date())
        } catch {
            mailState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    // MARK: - Empty folders

    func scanEmptyFolders() async {
        let key = "empty"
        emptyState = .loading("Looking for empty folders…")
        let (p, poll) = begin(key)
        let outcome = await find(.empty, progress: p)
        end(key, p, poll)
        switch outcome {
        case .success(let found):
            emptyFolders = found.files.map(SpaceFile.init(found:)).sorted { $0.path < $1.path }
            emptyState = found.cancelled ? .failed("Scan stopped — showing \(emptyFolders.count) folders found so far") : .loaded(Date())
        case .failure(let error):
            emptyState = .failed(error.localizedDescription)
        }
    }

    // MARK: - Archives

    func scanArchives() async {
        let key = "archives"
        archivesState = .loading("Looking for archives and installers…")
        let (p, poll) = begin(key)
        let outcome = await find(.extensions(SpaceKind.archiveExtensions), progress: p)
        end(key, p, poll)
        switch outcome {
        case .success(let found):
            archives = found.files.map(SpaceFile.init(found:)).sorted { $0.bytes > $1.bytes }
            archivesState = found.cancelled ? .failed("Scan stopped — showing \(archives.count) results found so far") : .loaded(Date())
        case .failure(let error):
            archivesState = .failed(error.localizedDescription)
        }
    }

    // MARK: - Trash & volumes

    func scanTrash() async {
        trashState = .loading("Measuring Trash…")
        let trashURL = SpacePaths.url(".Trash")
        let result: Result<[SpaceFile], SpaceError> = await engine {
            guard let entries = try? FileManager.default.contentsOfDirectory(at: trashURL, includingPropertiesForKeys: Array(SpaceFile.keys), options: []) else {
                return .failure(SpaceError(message: "Cannot read the Trash. Grant Full Disk Access to MacLean."))
            }
            var out: [SpaceFile] = []
            for url in entries where url.lastPathComponent != ".DS_Store" {
                guard let values = try? url.resourceValues(forKeys: SpaceFile.keys) else { continue }
                out.append(SpaceFile.make(url, values))
            }
            return .success(SpaceFile.measuringFolders(out).sorted { $0.bytes > $1.bytes })
        }
        switch result {
        case .success(let files): trash = files; trashState = .loaded(Date())
        case .failure(let e): trashState = .failed(e.message)
        }
    }

    func emptyTrash() async -> RemovalSummary {
        let summary = await EngineActions.emptyTrash()
        ActivityLog.shared.record("Space", "Emptied Trash", summary)
        await scanTrash()
        if let index = breakdown.firstIndex(where: { $0.name == "Trash" }) {
            breakdown[index].bytes = trash.reduce(0) { $0 + $1.bytes }
            breakdown[index].files = trash.reduce(0) { $0 + $1.files }
        }
        return summary
    }

    func loadVolumes() async {
        volumesState = .loading("Reading mounted volumes…")
        volumes = await engine { SpaceVolume.list() }
        volumesState = .loaded(Date())
    }

    func eject(_ volume: SpaceVolume) async -> String? {
        let url = URL(fileURLWithPath: volume.path)
        do {
            try NSWorkspace.shared.unmountAndEjectDevice(at: url)
            await loadVolumes()
            return nil
        } catch {
            return error.localizedDescription
        }
    }

    // MARK: - Removal

    /// Removes files through the engine, deleted or moved to the Trash as
    /// Settings → General says, then patches every cache.
    func trash(_ files: [SpaceFile], title: String, duplicateGroups: [DuplicateGroup]? = nil) async -> RemovalSummary {
        var refused: [(path: String, reason: String)] = []
        var allowed: [SpaceFile] = []
        for f in files {
            if let reason = SpaceSafety.refusal(f.path) { refused.append((f.path, "refused: \(reason)")) } else { allowed.append(f) }
        }
        let sizes = Dictionary(allowed.map { ($0.path, $0.bytes) }, uniquingKeysWith: { a, _ in a })
        var summary: RemovalSummary
        if let duplicateGroups {
            do {
                let selected = Set(allowed.map(\.path))
                let groups = duplicateGroups.filter { group in group.paths.contains { selected.contains($0) } }
                summary = try await RustBackend.removeDuplicates(Array(selected), groups: groups)
            } catch {
                summary = RemovalSummary()
                summary.failures = allowed.map { ($0.path, error.localizedDescription) }
            }
        } else {
            summary = await EngineActions.trashFiles(allowed.map(\.path), bytes: sizes)
        }
        summary.failures.append(contentsOf: refused)
        let failed = Set(summary.failures.map(\.path))
        didRemove(allowed.filter { !failed.contains($0.path) })
        ActivityLog.shared.record("Space", title, summary)
        return summary
    }

    /// Cleans engine artifacts (mail attachments, disk images) via ArtifactCleaner.
    func clean(_ artifacts: [Artifact], title: String, permanent: Bool = RemovalPreference.permanent) async -> RemovalSummary {
        cleanRuns += 1
        cleaning = true
        defer {
            cleanRuns -= 1
            cleaning = cleanRuns > 0
        }
        let summary = await EngineActions.cleanArtifacts(artifacts, permanent: permanent)
        let failed = Set(summary.failures.map(\.path))
        let removed = artifacts.filter { !failed.contains($0.path) }
        // A build folder that comes back later is new, and gets the engine's pick again.
        purgeSeeded.subtract(removed.map(\.path))
        purgeSelection.subtract(removed.map(\.path))
        didRemove(removed.map(SpaceFile.from))
        ActivityLog.shared.record("Space", title, summary)
        return summary
    }

    private func didRemove(_ removed: [SpaceFile]) {
        guard !removed.isEmpty else { return }
        LensStore.shared.didRemove(removed)
        let set = Set(removed.map(\.path))
        func gone(_ p: String) -> Bool {
            if set.contains(p) { return true }
            return removed.contains { p.hasPrefix($0.path + "/") }
        }
        largeFiles.removeAll { gone($0.path) }
        downloads.removeAll { gone($0.path) }
        emptyFolders.removeAll { gone($0.path) }
        archives.removeAll { gone($0.path) }
        trash.removeAll { gone($0.path) }
        diskImages.removeAll { gone($0.path) }
        projectArtifacts.removeAll { gone($0.path) }
        mail.removeAll { gone($0.path) }

        duplicates = duplicates.compactMap { g in
            let left = g.paths.filter { !gone($0) }
            return left.count > 1 ? DuplicateGroup(size: g.size, hash: g.hash, paths: left) : nil
        }
        similar = similar.compactMap { g in
            let left = g.paths.filter { !gone($0) }
            guard left.count > 1 else { return nil }
            let bytes = left.reduce(Int64(0)) { $0 + (similarInfo[$1]?.bytes ?? 0) }
            return SimilarImageGroup(paths: left, bytes: bytes)
        }
        if var report = typeReport {
            for f in removed where !f.isDirectory {
                let k = f.kind.rawValue
                report.stats[k]?.bytes -= f.bytes
                report.stats[k]?.count -= 1
                report.files[k]?.removeAll { $0.path == f.path }
            }
            typeReport = report
        }
        if let scan = cloud {
            let locations = scan.locations.map { loc -> CloudLocation in
                let freed = removed.filter { $0.path.hasPrefix(loc.path + "/") }
                let bytes = freed.reduce(Int64(0)) { $0 + $1.bytes }
                let count = freed.reduce(0) { $0 + $1.files }
                return CloudLocation(name: loc.name, path: loc.path, bytes: max(0, loc.bytes - bytes), files: max(0, loc.files - count))
            }
            cloud = CloudScan(locations: locations, largeFiles: scan.largeFiles.filter { !gone($0.path) })
        }
        for f in removed {
            for index in breakdown.indices where f.path.hasPrefix(breakdown[index].path + "/") {
                breakdown[index].bytes = max(0, breakdown[index].bytes - f.bytes)
                breakdown[index].files = max(0, breakdown[index].files - f.files)
            }
        }
    }

    // MARK: - Folder picking

    func chooseFolders(multiple: Bool = true) -> [String] {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = multiple
        panel.directoryURL = FileManager.default.homeDirectoryForCurrentUser
        panel.prompt = "Choose"
        guard panel.runModal() == .OK else { return [] }
        return panel.urls.map(\.path)
    }
}

struct SpaceError: Error, Sendable {
    var message: String
}
