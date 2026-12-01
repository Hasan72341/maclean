import AppKit
import Darwin
import Foundation
import MacLeanCore
import SwiftUI

// MARK: - Models

struct PhotoDuplicateGroup: Identifiable {
    struct ID: Hashable {
        let hash: String
        let keptPath: String
    }

    let group: DuplicateGroup
    let id: ID

    init?(_ group: DuplicateGroup) {
        guard group.paths.count > 1, let keptPath = group.paths.min(by: Self.pathPrecedes) else { return nil }
        self.group = group
        id = ID(hash: group.hash, keptPath: keptPath)
    }

    // Match the engine's byte ordering so the preview names the same keeper.
    static func pathPrecedes(_ lhs: String, _ rhs: String) -> Bool {
        lhs.utf8.lexicographicallyPrecedes(rhs.utf8)
    }
}

struct ProtectionProfile: Identifiable, Hashable, Sendable {
    let id: String
    let title: String
    let icon: String
    let summary: String
    let detail: String
    let needsPaths: Bool

    static let all: [ProtectionProfile] = [
        ProtectionProfile(
            id: "fast", title: "Fast", icon: "hare",
            summary: "Launch items, known malware locations and quick disk checks.",
            detail: "Launch items, login items, known malware paths and shallow disk checks. No archives. Takes seconds.",
            needsPaths: false
        ),
        ProtectionProfile(
            id: "default", title: "Default", icon: "shield",
            summary: "Adds browser extensions, cron jobs, profiles and running processes.",
            detail: "Fast, plus Safari extensions, cron jobs, configuration profiles and running processes.",
            needsPaths: false
        ),
        ProtectionProfile(
            id: "smart", title: "Smart", icon: "wand.and.stars",
            summary: "Default detectors tuned for routine checks.",
            detail: "The same checks as Default. For regular scheduled scans.",
            needsPaths: false
        ),
        ProtectionProfile(
            id: "protected", title: "Protected", icon: "shield.lefthalf.filled",
            summary: "All detectors, archives, external drives and mail attachments.",
            detail: "Every detector, plus external drives, mail attachments and Chrome extensions. Looks inside archives, DMG and PKG files.",
            needsPaths: false
        ),
        ProtectionProfile(
            id: "protected-dirs", title: "Protected · Folders", icon: "folder.badge.gearshape",
            summary: "Deep inspection of folders you choose.",
            detail: "Only the folders you add, looking inside archives, DMG and PKG files.",
            needsPaths: true
        ),
        ProtectionProfile(
            id: "paranoid", title: "Paranoid", icon: "exclamationmark.shield",
            summary: "Unlimited depth, nested archives and extended rules.",
            detail: "Protected with no depth limit, nested archives and extended rules. Slowest.",
            needsPaths: false
        ),
    ]

    static func find(_ id: String) -> ProtectionProfile? { all.first { $0.id == id } }
}

struct ProtectionHistoryEntry: Codable, Identifiable, Hashable, Sendable {
    var id = UUID()
    var date: Date
    var profile: String
    var duration: TimeInterval
    var scannedFiles: Int
    var high: Int
    var medium: Int
    var low: Int
    var info: Int
    var corpusVersion: String?
    var total: Int { high + medium + low + info }
}

struct ProtectionQuarantineEntry: Identifiable, Sendable {
    let record: QuarantineRecord
    let bytes: Int64
    let present: Bool
    let originalOccupied: Bool
    var id: String { record.id.uuidString }
}

struct ProtectionRuleFile: Identifiable, Sendable, Hashable {
    let name: String
    let path: String
    let bytes: Int64
    let modified: Date?
    let rules: [String]
    var id: String { name }
}

struct ProtectionCorpusMeta: Codable, Sendable {
    let url: String
    let etag: String?
    let lastModified: String?
    let downloadedAt: Date
    let size: Int
    let sha256: String
}

struct ProtectionCorpusStatus: Sendable {
    let source: String
    let remote: Bool
    let cachePath: String?
    let cached: Bool
    let cacheBytes: Int64
    /// How long a downloaded copy counts as fresh.
    let cacheLifetime: TimeInterval
    let meta: ProtectionCorpusMeta?
    let info: CorpusInfo?
    let infoError: String?

    var age: TimeInterval? { meta.map { Date().timeIntervalSince($0.downloadedAt) } }
    var isFresh: Bool { (age ?? .infinity) < cacheLifetime }
}

struct ProtectionAdminResult: Sendable {
    let command: String
    let status: Int32
    let stdout: String
    let stderr: String
}

extension ProtectionFinding {
    var protectionID: String { "\(severity.rawValue)|\(kind)|\(path)|\(title)" }
}

struct ProtectionFindingIndex {
    struct Entry: Identifiable, Sendable {
        let id: String
        let finding: ProtectionFinding
        let displayPath: String

        init(id: String, finding: ProtectionFinding) {
            self.id = id
            self.finding = finding
            displayPath = Format.abbreviated(finding.path)
        }
    }

    let all: [Entry]
    let byID: [String: ProtectionFinding]
    private(set) var open: [Entry] = []
    private(set) var bySeverity: [Severity: [Entry]] = [:]
    private(set) var byKind: [String: [Entry]] = [:]

    init(_ findings: [ProtectionFinding], excluding handled: Set<String> = []) {
        var unique: [String: ProtectionFinding] = [:]
        var entries: [Entry] = []
        for finding in findings {
            let id = finding.protectionID
            guard unique[id] == nil else { continue }
            unique[id] = finding
            entries.append(Entry(id: id, finding: finding))
        }
        byID = unique
        all = entries.sorted {
            if $0.finding.severity != $1.finding.severity { return $0.finding.severity > $1.finding.severity }
            return $0.finding.path < $1.finding.path
        }
        updateOpen(excluding: handled)
    }

    mutating func updateOpen(excluding handled: Set<String>) {
        open = handled.isEmpty ? all : all.filter { !handled.contains($0.id) }
        bySeverity = Dictionary(grouping: open, by: { $0.finding.severity })
        byKind = Dictionary(grouping: open, by: { $0.finding.kind })
    }
}

struct ProtectionFindingFile: Sendable {
    /// Directories are probed for existence only. Their contents are measured on the detail page.
    let bytes: Int64?
    let label: String

    static func read(_ findings: [ProtectionFindingIndex.Entry]) async -> [String: Self] {
        let task = Task.detached(priority: .utility) {
            var files: [String: Self] = [:]
            for path in Set(findings.map { $0.finding.path }) {
                guard !Task.isCancelled else { break }
                var info = stat()
                guard lstat(path, &info) == 0 else { continue }
                let kind = info.st_mode & S_IFMT
                let bytes: Int64? = kind == S_IFDIR ? nil : (kind == S_IFREG ? max(0, info.st_size) : 0)
                files[path] = Self(bytes: bytes, label: bytes.map { Format.bytes($0) } ?? "Folder")
            }
            return files
        }
        return await withTaskCancellationHandler {
            await task.value
        } onCancel: {
            task.cancel()
        }
    }
}

enum ProtectionUI {
    static func tint(_ severity: Severity) -> Color {
        switch severity {
        case .high: return Theme.danger
        case .medium: return Theme.warning
        case .low: return Theme.info
        case .info: return Theme.muted
        }
    }

    static let severities: [Severity] = [.high, .medium, .low, .info]

    static var nativeArch: String {
        #if arch(arm64)
        return "arm64"
        #else
        return "x86_64"
        #endif
    }

    /// The code slimming removes: the chips this Mac is not, named for people.
    static var foreignCode: String { nativeArch == "arm64" ? "Intel code" : "Apple silicon code" }
    static var foreignMacs: String { nativeArch == "arm64" ? "Intel Macs" : "Apple silicon Macs" }

    static func isRunning(_ bundleID: String) -> Bool {
        NSWorkspace.shared.runningApplications.contains { $0.bundleIdentifier == bundleID }
    }

    @MainActor static func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
        ToastCenter.shared.show("Copied to clipboard")
    }

    static func shellQuote(_ text: String) -> String {
        "'" + text.replacingOccurrences(of: "'", with: "'\\''") + "'"
    }

    static var cliPath: String { CLI.locate()?.path ?? "maclean" }

    static func summary(_ result: DeepCleanResult, bytes: Int64) -> RemovalSummary {
        var summary = RemovalSummary()
        summary.removed = result.removedCount
        summary.bytes = bytes
        summary.failures = result.failed.map { ($0.path, $0.reason) }
        return summary
    }

    /// Runs a shell command through the shared administrator grant.
    static func runAdmin(_ command: String) async -> ProtectionAdminResult {
        let result = await engine { AdminRunner.run(command, timeout: 1800) }
        return ProtectionAdminResult(command: command, status: result.status, stdout: result.stdout, stderr: result.stderr)
    }
}

// MARK: - Store

@MainActor
final class ProtectionStore: ObservableObject {
    static let shared = ProtectionStore()

    // Scan options
    @Published var selectedProfile = "smart"
    @Published var useCorpus = true
    @Published var corpusSource = MonitorDefaults.corpusURL
    @Published var corpusYara = true
    @Published var bundledRules = true
    @Published var folderPaths: [String] = []

    // Scan results
    @Published private(set) var report: ProtectionReport? {
        didSet {
            findingIndex = ProtectionFindingIndex(report?.findings ?? [], excluding: handledFindings)
            findingReportRevision &+= 1
            findingRevision &+= 1
            findingFiles = nil
            findingFilesLoadedAt = nil
        }
    }
    private(set) var findingIndex = ProtectionFindingIndex([])
    private(set) var findingReportRevision = 0
    private(set) var findingRevision = 0
    @Published private(set) var findingFiles: [String: ProtectionFindingFile]?
    private var findingFilesLoadedAt: Date?
    @Published private(set) var reportDate: Date?
    @Published private(set) var reportProfile: String?
    @Published private(set) var scanState: LoadState = .idle
    @Published private(set) var scanStarted: Date?
    @Published private(set) var scanProfile: String?
    @Published private(set) var lastDuration: TimeInterval?
    @Published private(set) var history: [ProtectionHistoryEntry] = []
    @Published private(set) var handledFindings: Set<String> = [] {
        didSet {
            guard handledFindings != oldValue else { return }
            findingIndex.updateOpen(excluding: handledFindings)
            findingRevision &+= 1
        }
    }

    @Published private var profileResponse: (paths: [String], result: Result<EngineProtection.Profiles, Error>)?

    var profileDetails: EngineProtection.Profiles? {
        guard profileResponse?.paths == folderPaths, case .success(let profiles)? = profileResponse?.result else { return nil }
        return profiles
    }

    var profileError: String? {
        guard profileResponse?.paths == folderPaths, case .failure(let error)? = profileResponse?.result else { return nil }
        return error.localizedDescription
    }

    func loadProfiles() async {
        guard profileDetails == nil else { return }
        let paths = folderPaths
        do {
            let result = try await EngineProtection.profiles(paths: paths)
            guard !Task.isCancelled, folderPaths == paths else { return }
            profileResponse = (paths, .success(result))
        } catch {
            guard !Task.isCancelled, folderPaths == paths else { return }
            profileResponse = (paths, .failure(error))
        }
    }

    // Quarantine
    @Published private(set) var quarantine: [ProtectionQuarantineEntry] = []
    @Published private(set) var quarantineState: LoadState = .idle
    /// Where the engine keeps quarantined items, once it has been asked.
    @Published private(set) var quarantineRoot: String?

    // Rules + corpus
    @Published private(set) var ruleFiles: [ProtectionRuleFile] = []
    @Published private(set) var rulesDirectory: String?
    @Published private(set) var rulesState: LoadState = .idle
    @Published private(set) var corpus: ProtectionCorpusStatus?
    @Published private(set) var corpusState: LoadState = .idle

    // Realtime
    let monitor = MonitorClient()
    @Published private(set) var fileAlerts: [MonitorAlert] = []

    // Deep scan stores
    @Published private(set) var deepState: LoadState = .idle
    @Published private(set) var deepDuration: TimeInterval?
    @Published private(set) var mail: MailTrashReport?
    @Published private(set) var mailState: LoadState = .idle
    @Published private(set) var photos: PhotosDuplicateReport? {
        didSet {
            photoGroups = photos?.exactGroups.compactMap(PhotoDuplicateGroup.init) ?? []
            if !photoSelection.isEmpty { photoSelection = [] }
        }
    }
    private(set) var photoGroups: [PhotoDuplicateGroup] = []
    @Published var photoSelection: Set<PhotoDuplicateGroup.ID> = []
    @Published private(set) var photosState: LoadState = .idle
    @Published var photosSimilar = false
    @Published private(set) var documents: DocumentVersionsReport?
    @Published private(set) var documentsState: LoadState = .idle
    @Published private(set) var stores: ProtectedStoreReport?
    @Published private(set) var storesState: LoadState = .idle
    @Published private(set) var translations: TranslationReport?
    @Published private(set) var translationsState: LoadState = .idle
    /// Every removal this session not yet put back, merged, so Undo restores
    /// all of them from the Trash and not only the latest.
    @Published private(set) var lastTranslationRemoval: TranslationResult?
    @Published var busy = false

    private var supportDir: URL { MonitorDefaults.supportDirectory }
    private var historyURL: URL { supportDir.appendingPathComponent("protection-history.json") }
    private var reportURL: URL { supportDir.appendingPathComponent("protection-last-report.json") }

    init() {
        loadPersisted()
    }

    // MARK: Derived

    var openFindings: [ProtectionFindingIndex.Entry] { findingIndex.open }

    func finding(_ id: String) -> ProtectionFinding? { findingIndex.byID[id] }

    func count(_ severity: Severity) -> Int { findingIndex.bySeverity[severity]?.count ?? 0 }

    var threatCount: Int { count(.medium) + count(.high) }

    func loadFindingFiles() async {
        guard !findingIndex.open.isEmpty else { return }
        if let loaded = findingFilesLoadedAt, Date().timeIntervalSince(loaded) < 10 { return }
        let revision = findingReportRevision
        let files = await ProtectionFindingFile.read(findingIndex.all)
        guard !Task.isCancelled, revision == findingReportRevision else { return }
        findingFiles = files
        findingFilesLoadedAt = Date()
    }

    var alerts: [MonitorAlert] {
        let live = monitor.alerts
        return (live.isEmpty ? fileAlerts : live).sorted { $0.date > $1.date }
    }

    var quarantineBytes: Int64 { quarantine.reduce(0) { $0 + $1.bytes } }

    var totalRuleCount: Int { ruleFiles.reduce(0) { $0 + $1.rules.count } }

    // MARK: Persistence

    private func loadPersisted() {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        if let data = try? Data(contentsOf: historyURL),
           let decoded = try? decoder.decode([ProtectionHistoryEntry].self, from: data) {
            history = decoded
        }
        if let data = try? Data(contentsOf: reportURL),
           let decoded = try? decoder.decode(ProtectionPersistedReport.self, from: data) {
            report = decoded.report
            reportDate = decoded.date
            reportProfile = decoded.profile
            handledFindings = Set(decoded.handled)
            scanState = .loaded(decoded.date)
        }
    }

    private func persist() {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        try? FileManager.default.createDirectory(at: supportDir, withIntermediateDirectories: true)
        if let data = try? encoder.encode(history) { try? data.write(to: historyURL, options: .atomic) }
        if let report, let date = reportDate {
            let payload = ProtectionPersistedReport(date: date, profile: reportProfile ?? "", report: report, handled: Array(handledFindings))
            if let data = try? encoder.encode(payload) { try? data.write(to: reportURL, options: .atomic) }
        }
    }

    func clearHistory() {
        history = []
        persist()
    }

    // MARK: Protection scan

    func runScan(profileID: String) {
        guard !scanState.isLoading, let profile = ProtectionProfile.find(profileID) else { return }
        if profile.needsPaths && folderPaths.isEmpty {
            scanState = .failed("Add at least one folder for the \(profile.title) profile.")
            return
        }
        let paths = folderPaths.map { ($0 as NSString).expandingTildeInPath }
        let source: String? = useCorpus && !corpusSource.trimmingCharacters(in: .whitespaces).isEmpty
            ? corpusSource.trimmingCharacters(in: .whitespaces) : nil
        let yara: Bool? = source == nil ? nil : corpusYara
        let bundled = bundledRules
        let started = Date()
        scanStarted = started
        scanProfile = profile.id
        scanState = .loading("Running \(profile.title) scan…")

        Task {
            do {
                let result = try await EngineProtection.scan(
                    profile: profile.id,
                    paths: paths,
                    corpus: source,
                    corpusYara: yara,
                    bundledRules: bundled
                )
                let finished = Date()
                report = result
                reportDate = finished
                reportProfile = profile.id
                handledFindings = []
                lastDuration = finished.timeIntervalSince(started)
                let grouped = Dictionary(grouping: result.findings, by: \.severity)
                history.insert(ProtectionHistoryEntry(
                    date: finished,
                    profile: profile.id,
                    duration: finished.timeIntervalSince(started),
                    scannedFiles: result.scannedFiles,
                    high: grouped[.high]?.count ?? 0,
                    medium: grouped[.medium]?.count ?? 0,
                    low: grouped[.low]?.count ?? 0,
                    info: grouped[.info]?.count ?? 0,
                    corpusVersion: result.corpus?.version
                ), at: 0)
                if history.count > 200 { history.removeLast(history.count - 200) }
                scanState = .loaded(finished)
                persist()
                ToastCenter.shared.show("\(profile.title) scan: \(result.findings.count) findings in \(Format.count(result.scannedFiles)) files")
            } catch {
                scanState = .failed(error.localizedDescription)
            }
            scanStarted = nil
        }
    }

    func markHandled(_ id: String) {
        handledFindings.insert(id)
        persist()
    }

    // MARK: Quarantine

    func loadQuarantine() async {
        guard !quarantineState.isLoading else { return }
        quarantineState = .loading("Reading quarantine…")
        do {
            let listed = try await EngineProtection.quarantine()
            quarantineRoot = listed.root
            quarantine = listed.entries.map {
                ProtectionQuarantineEntry(record: $0.record, bytes: $0.bytes, present: $0.present, originalOccupied: $0.originalOccupied)
            }
            quarantineState = .loaded(Date())
        } catch {
            quarantineState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    func quarantineEntry(_ id: String) -> ProtectionQuarantineEntry? { quarantine.first { $0.id == id } }

    /// Quarantines a path; the engine takes only what is in home or /Applications.
    func quarantinePath(_ path: String, reason: String, findingID: String? = nil) async -> String? {
        do {
            try await moveToQuarantine(path, reason: reason)
            if let findingID { markHandled(findingID) }
            findingFiles?.removeValue(forKey: path)
            await loadQuarantine()
            return nil
        } catch {
            ToastCenter.shared.show("Quarantine failed: \(error.localizedDescription)", error: true)
            return error.localizedDescription
        }
    }

    func quarantineFindings(_ entries: [ProtectionFindingIndex.Entry]) async -> [(path: String, reason: String)] {
        let revision = findingReportRevision
        var handled: Set<String> = []
        var moved: Set<String> = []
        var failures: [(path: String, reason: String)] = []
        var attempted: Set<String> = []
        for entry in entries {
            let finding = entry.finding
            guard !finding.requiresRoot else { continue }
            if attempted.insert(finding.path).inserted {
                do {
                    try await moveToQuarantine(finding.path, reason: "\(finding.severity.label): \(finding.title)")
                    moved.insert(finding.path)
                } catch {
                    failures.append((finding.path, error.localizedDescription))
                }
            }
            if moved.contains(finding.path) { handled.insert(entry.id) }
        }
        if !moved.isEmpty {
            if let files = findingFiles { findingFiles = files.filter { !moved.contains($0.key) } }
            if revision == findingReportRevision {
                handledFindings.formUnion(handled)
                persist()
            }
            await loadQuarantine()
        }
        return failures
    }

    private func moveToQuarantine(_ path: String, reason: String) async throws {
        let record = try await EngineProtection.quarantine(path: path, reason: reason)
        var summary = RemovalSummary()
        summary.removed = 1
        ActivityLog.shared.record("Protection", "Quarantined \(URL(fileURLWithPath: path).lastPathComponent)", summary, detail: record.quarantinedPath)
    }

    func restore(_ entry: ProtectionQuarantineEntry) async -> String? {
        let record = entry.record
        var result: String?
        do {
            try await EngineProtection.restore(id: record.id.uuidString)
        } catch {
            result = error.localizedDescription
        }
        var summary = RemovalSummary()
        if let result {
            summary.failures = [(record.originalPath, result)]
        } else {
            summary.removed = 1
        }
        ActivityLog.shared.record("Protection", "Restored from quarantine", summary, detail: record.originalPath)
        await loadQuarantine()
        return result
    }

    func deleteQuarantined(_ entries: [ProtectionQuarantineEntry]) async -> RemovalSummary {
        var summary: RemovalSummary
        do {
            summary = try await EngineProtection.deleteQuarantined(ids: entries.map(\.id))
            // The engine names what it could not delete by its record.
            let paths = Dictionary(entries.map { ($0.id.lowercased(), $0.record.quarantinedPath) }, uniquingKeysWith: { a, _ in a })
            summary.failures = summary.failures.map { (paths[$0.0.lowercased()] ?? $0.0, $0.1) }
        } catch {
            summary = RemovalSummary()
            summary.failures = entries.map { ($0.record.quarantinedPath, error.localizedDescription) }
        }
        ActivityLog.shared.record("Protection", "Deleted quarantined items", summary)
        await loadQuarantine()
        return summary
    }

    // MARK: Rules

    func loadRules() async {
        guard !rulesState.isLoading else { return }
        rulesState = .loading("Reading bundled YARA rules…")
        do {
            let listed = try await EngineProtection.ruleFiles()
            rulesDirectory = listed.directory
            ruleFiles = listed.files.map {
                ProtectionRuleFile(name: $0.name, path: $0.path, bytes: $0.bytes, modified: $0.modified, rules: $0.rules)
            }
            rulesState = listed.directory == nil ? .failed("Bundled rules were not found in the app bundle.") : .loaded(Date())
        } catch {
            rulesDirectory = nil
            ruleFiles = []
            rulesState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    // MARK: Corpus

    func loadCorpus(refresh: Bool = false) async {
        let source = corpusSource.trimmingCharacters(in: .whitespaces)
        guard !corpusState.isLoading else { return }
        corpusState = .loading(refresh ? "Downloading corpus…" : "Reading corpus cache…")
        do {
            let status = try await EngineProtection.corpusStatus(source: source, refresh: refresh)
            corpus = ProtectionCorpusStatus(
                source: status.source, remote: status.remote, cachePath: status.cachePath, cached: status.cached,
                cacheBytes: status.cacheBytes, cacheLifetime: status.cacheLifetime,
                meta: status.meta, info: status.info, infoError: status.infoError
            )
            if let error = status.fetchError {
                corpusState = .failed(error)
            } else {
                corpusState = .loaded(Date())
                if refresh { ToastCenter.shared.show("Corpus refreshed") }
            }
        } catch {
            corpusState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    // MARK: Realtime

    func refreshRealtime() async {
        monitor.refresh()
        let url = MonitorDefaults.alertsURL
        fileAlerts = await engine { () -> [MonitorAlert] in
            guard let data = try? Data(contentsOf: url) else { return [] }
            return (try? JSONDecoder().decode([MonitorAlert].self, from: data)) ?? []
        }
    }

    func alert(_ id: String) -> MonitorAlert? { alerts.first { $0.id.uuidString == id } }

    // MARK: Deep scan

    func runDeepScan() async {
        guard ![deepState, mailState, photosState, documentsState, storesState].contains(where: \.isLoading) else { return }
        let started = Date()
        deepState = .loading("Scanning Mail, Photos, document versions and protected stores…")
        mailState = .loading("Scanning…"); photosState = .loading("Scanning…")
        documentsState = .loading("Scanning…"); storesState = .loading("Scanning…")
        let similar = photosSimilar
        do {
            let report = try await RustBackend.deep(includeSimilar: similar)
            let now = Date()
            mail = report.mailTrash; mailState = .loaded(now)
            photos = report.photos; photosState = .loaded(now)
            documents = report.documentVersions; documentsState = .loaded(now)
            stores = report.protectedStores; storesState = .loaded(now)
            deepDuration = now.timeIntervalSince(started)
            deepState = .loaded(now)
        } catch {
            let now = Date()
            let state: LoadState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
            mailState = state
            photosState = state
            documentsState = state
            storesState = state
            deepDuration = now.timeIntervalSince(started)
            deepState = state
        }
    }

    func scanMail() async {
        guard !mailState.isLoading else { return }
        mailState = .loading("Scanning Mail trash…")
        do {
            mail = try await RustBackend.mailTrash(includeJunk: false)
            mailState = .loaded(Date())
        } catch {
            mailState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    func scanPhotos() async {
        guard !photosState.isLoading else { return }
        photosState = .loading("Hashing Photos originals…")
        do {
            photos = try await RustBackend.photos(includeSimilar: photosSimilar)
            photosState = .loaded(Date())
        } catch {
            photosState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    var selectedPhotoGroups: [PhotoDuplicateGroup] {
        photoGroups.filter { photoSelection.contains($0.id) }
    }

    func selectAllPhotoGroups() {
        photoSelection = Set(photoGroups.map(\.id))
    }

    func scanDocuments() async {
        guard !documentsState.isLoading else { return }
        documentsState = .loading("Reading document versions…")
        do {
            documents = try await RustBackend.documentVersions()
            documentsState = .loaded(Date())
        } catch {
            documentsState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    func scanStores() async {
        guard !storesState.isLoading else { return }
        storesState = .loading("Checking apps and protected stores… (a minute or two)")
        do {
            stores = try await RustBackend.protectedStores()
            storesState = .loaded(Date())
        } catch {
            storesState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    // MARK: Deep cleaning

    /// What a deep cleaner did, or why it could not run at all.
    private static func cleaned(_ what: String, _ work: () async throws -> DeepCleanResult) async -> DeepCleanResult {
        do {
            return try await work()
        } catch {
            var result = DeepCleanResult()
            result.failed = [DeepCleanFailure(path: what, reason: error.localizedDescription)]
            return result
        }
    }

    func cleanMail(_ selected: [MailTrashMailbox]) async -> RemovalSummary {
        if ProtectionUI.isRunning("com.apple.mail") {
            var summary = RemovalSummary()
            summary.failures = [("Mail", "Quit Mail before cleaning Mail Trash.")]
            ToastCenter.shared.show("Quit Mail before cleaning Mail Trash", error: true)
            return summary
        }
        busy = true
        defer { busy = false }
        let before = selected.reduce(Int64(0)) { $0 + $1.bytes }
        let report = MailTrashReport(mailboxes: selected, totalBytes: before, error: nil)
        let result = await Self.cleaned("Mail") { try await EngineProtection.cleanMailTrash(report) }
        await scanMail()
        let paths = Set(selected.map(\.path))
        let after = (mail?.mailboxes ?? []).filter { paths.contains($0.path) }.reduce(Int64(0)) { $0 + $1.bytes }
        let summary = ProtectionUI.summary(result, bytes: max(0, before - after))
        ActivityLog.shared.record("Protection", "Mail Trash", summary, detail: "\(selected.count) mailboxes")
        return summary
    }

    func cleanPhotos(_ groups: [DuplicateGroup]) async -> RemovalSummary {
        if ProtectionUI.isRunning("com.apple.Photos") {
            var summary = RemovalSummary()
            summary.failures = [("Photos", "Quit Photos before removing duplicate originals.")]
            ToastCenter.shared.show("Quit Photos before removing duplicates", error: true)
            return summary
        }
        busy = true
        defer { busy = false }
        let report = PhotosDuplicateReport(
            libraries: photos?.libraries ?? [],
            exactGroups: groups,
            similarGroups: [],
            wastedBytes: 0,
            similarBytes: 0,
            error: nil
        )
        let sizes = Dictionary(groups.flatMap { g in g.paths.map { (PathCanon.resolve($0), g.size) } }, uniquingKeysWith: { a, _ in a })
        let result = await Self.cleaned("Photos") { try await EngineProtection.cleanPhotoDuplicates(report) }
        let bytes = (result.movedToTrash + result.deleted).reduce(Int64(0)) { $0 + (sizes[$1] ?? 0) }
        let summary = ProtectionUI.summary(result, bytes: bytes)
        ActivityLog.shared.record("Protection", "Photos duplicates", summary, detail: "\(groups.count) groups")
        await scanPhotos()
        return summary
    }

    func cleanDocuments(_ files: [DocumentVersionFile]) async -> RemovalSummary {
        busy = true
        defer { busy = false }
        let report = DocumentVersionsReport(
            files: files,
            totalBytes: files.reduce(0) { $0 + $1.bytes },
            selectedBytes: 0,
            error: nil
        )
        let sizes = Dictionary(files.flatMap { $0.versions.map { ($0.versionPath, $0.bytes) } }, uniquingKeysWith: { a, _ in a })
        let result = await Self.cleaned("Document versions") { try await EngineProtection.cleanDocumentVersions(report) }
        let bytes = result.deleted.reduce(Int64(0)) { $0 + (sizes[$1] ?? 0) }
        let summary = ProtectionUI.summary(result, bytes: bytes)
        ActivityLog.shared.record("Protection", "Document versions", summary, detail: "\(files.count) documents")
        await scanDocuments()
        return summary
    }

    func adminCommand(kind: String) -> String {
        "\(ProtectionUI.shellQuote(ProtectionUI.cliPath)) system --apply --yes --permanent --include \(kind) --json"
    }

    /// Runs the CLI as root through the administrator prompt.
    func cleanProtectedStore(kind: String, items: [ProtectedStoreItem]) async -> (RemovalSummary, ProtectionAdminResult) {
        busy = true
        defer { busy = false }
        let before = items.reduce(Int64(0)) { $0 + $1.bytes }
        let output = await ProtectionUI.runAdmin(adminCommand(kind: kind))
        var summary = RemovalSummary()
        if output.status == 0 || !output.stdout.isEmpty,
           let data = output.stdout.data(using: .utf8),
           let result = try? JSONDecoder().decode(DeepCleanResult.self, from: data) {
            await scanStores()
            let remaining = Set((kind == "deleted-user" ? stores?.deletedUsers : stores?.systemCaches)?.map(\.path) ?? [])
            let after = items.filter { remaining.contains($0.path) }.reduce(Int64(0)) { $0 + $1.bytes }
            summary = ProtectionUI.summary(result, bytes: max(0, before - after))
        } else {
            let reason = output.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
            summary.failures = [("system", reason.isEmpty ? "exit status \(output.status)" : reason)]
        }
        ActivityLog.shared.record("Protection", kind == "deleted-user" ? "Deleted user installers" : "System caches & logs", summary)
        return (summary, output)
    }

    func thin(_ items: [UniversalBinaryItem]) async -> (RemovalSummary, UniversalThinResult) {
        busy = true
        defer { busy = false }
        let arch = ProtectionUI.nativeArch
        var result: UniversalThinResult
        do {
            result = try await RustBackend.thin(items, architecture: arch)
        } catch {
            result = UniversalThinResult()
            result.failed = items.map { DeepCleanFailure(path: $0.path, reason: error.localizedDescription) }
        }
        let thinned = Set(result.thinned)
        let bytes = items.filter { thinned.contains(PathCanon.resolve($0.path)) }.reduce(Int64(0)) { $0 + $1.estimatedSavings }
        var summary = RemovalSummary()
        summary.removed = result.thinned.count
        summary.bytes = bytes
        summary.failures = result.failed.map { ($0.path, $0.reason) }
            + result.skipped.map { ($0.path, "left alone: \($0.reason)") }
        ActivityLog.shared.record("Protection", "Universal binaries thinned to \(arch)", summary, detail: result.backups.joined(separator: "\n"))
        await scanStores()
        return (summary, result)
    }
}

// MARK: - Unused translations

extension ProtectionStore {
    func scanTranslations() async {
        guard !translationsState.isLoading else { return }
        translationsState = .loading("Reading app translations…")
        do {
            translations = try await RustBackend.translations()
            translationsState = .loaded(Date())
        } catch {
            translationsState = Task.isCancelled ? .idle : .failed(error.localizedDescription)
        }
    }

    /// Moves the unused translations of `apps` to the Trash and re-signs each
    /// app. Apps owned by another user go through the administrator prompt
    /// (Touch ID) in one run; the rest run as this user.
    func removeTranslations(_ apps: [TranslationApp]) async -> RemovalSummary {
        busy = true
        defer { busy = false }
        var combined = TranslationResult()
        let plain = apps.filter(\.isReady).map(\.path)
        let admin = apps.filter(\.needsAdmin).map(\.path)
        if !plain.isEmpty {
            do {
                combined.merge(try await RustBackend.removeTranslations(apps: plain))
            } catch {
                let issue = HomebrewIssue.from(error, brew: false)
                combined.failed += plain.map { DeepCleanFailure(path: $0, reason: "\(issue.message) \(issue.solution)") }
            }
        }
        if !admin.isEmpty {
            combined.merge(await Self.adminTranslations(RustBackend.translationArguments(apps: admin), paths: admin))
        }
        var summary = RemovalSummary()
        summary.removed = combined.resigned.count
        summary.bytes = combined.bytes
        summary.failures = combined.failed.map { ($0.path, $0.reason) }
        ActivityLog.shared.record("Protection", "Unused translations", summary, detail: combined.resigned.joined(separator: "\n"))
        if !combined.moves.isEmpty {
            var pending = lastTranslationRemoval ?? TranslationResult()
            pending.merge(combined)
            var seen = Set<String>()
            pending.resigned = pending.resigned.filter { seen.insert($0).inserted }
            lastTranslationRemoval = pending
        }
        await scanTranslations()
        return summary
    }

    /// Puts every pending removal's folders back and re-signs those apps.
    func undoTranslations() async -> RemovalSummary {
        guard let last = lastTranslationRemoval else { return RemovalSummary() }
        busy = true
        defer { busy = false }
        var summary = RemovalSummary()
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("maclean-translation-moves-\(UUID().uuidString).json")
        defer { try? FileManager.default.removeItem(at: file) }
        do {
            try JSONEncoder().encode(["moves": last.moves]).write(to: file, options: .atomic)
        } catch {
            summary.failures = [("translations", error.localizedDescription)]
            return summary
        }
        // Folders going back into an app this user cannot write need admin rights.
        let needsAdmin = last.moves.contains { !FileManager.default.isWritableFile(atPath: URL(fileURLWithPath: $0.from).deletingLastPathComponent().path) }
        var result: TranslationResult
        if needsAdmin {
            result = await Self.adminTranslations(RustBackend.restoreArguments(movesFile: file), paths: last.resigned)
        } else {
            do {
                result = try await RustBackend.restoreTranslations(movesFile: file)
            } catch {
                result = TranslationResult()
                result.failed = [DeepCleanFailure(path: "translations", reason: error.localizedDescription)]
            }
        }
        summary.removed = result.removed.count
        summary.failures = result.failed.map { ($0.path, $0.reason) }
        ActivityLog.shared.record("Protection", "Restored translations", summary, detail: result.resigned.joined(separator: "\n"))
        // Keep what did not go back, so Undo can be tried again for it.
        let restored = Set(result.removed)
        let left = last.moves.filter { !restored.contains($0.from) }
        if left.isEmpty {
            lastTranslationRemoval = nil
        } else {
            var pending = last
            pending.moves = left
            pending.removed = left.map(\.from)
            pending.resigned = last.resigned.filter { app in left.contains { $0.from.hasPrefix(app + "/") } }
            pending.bytes = 0  // sizes are not kept per folder
            pending.failed = []
            lastTranslationRemoval = pending
        }
        await scanTranslations()
        return summary
    }

    private static func adminTranslations(_ arguments: [String], paths: [String]) async -> TranslationResult {
        let command = ([ProtectionUI.cliPath] + arguments).map(ProtectionUI.shellQuote).joined(separator: " ")
        let output = await ProtectionUI.runAdmin(command)
        if let data = output.stdout.data(using: .utf8),
           let result = try? JSONDecoder().decode(TranslationResult.self, from: data) {
            return result
        }
        let reason = output.stderr.trimmingCharacters(in: .whitespacesAndNewlines)
        var result = TranslationResult()
        result.failed = paths.map {
            DeepCleanFailure(path: $0, reason: reason.isEmpty ? "Administrator authorization did not complete (exit \(output.status))." : HomebrewIssue.from(reason, brew: false).message)
        }
        return result
    }
}

extension TranslationResult {
    mutating func merge(_ other: TranslationResult) {
        planned += other.planned
        removed += other.removed
        resigned += other.resigned
        moves += other.moves
        bytes += other.bytes
        failed += other.failed
    }
}

private struct ProtectionPersistedReport: Codable {
    let date: Date
    let profile: String
    let report: ProtectionReport
    let handled: [String]
}
