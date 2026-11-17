import Foundation
import MacLeanCore

/// Protection as the app reaches it: the scan, the bundled rules, the malware
/// corpus, the quarantine and the deep cleaners all run in the engine binary.
enum EngineProtection {
    // MARK: Profiles

    /// What each scan profile runs with, and every detector the engine has.
    struct Profiles: Decodable, Sendable {
        var detectors: [String] = []
        var profiles: [String: ScanConfiguration] = [:]
    }

    /// The last answer, kept while the extra folders stay the same: screens
    /// read it while they draw.
    private final class ProfileCache: @unchecked Sendable {
        private let lock = NSLock()
        private var paths: [String]?
        private var value = Profiles()

        func profiles(for paths: [String]) -> Profiles {
            lock.lock()
            defer { lock.unlock() }
            if self.paths == paths { return value }
            let arguments = ["protection", "--configurations"] + paths.flatMap { ["--path", $0] }
            guard let data = try? RustBackend.blocking(arguments),
                  let loaded = try? RustBackend.makeDecoder().decode(Profiles.self, from: data) else {
                // Not kept: the next read asks again.
                return Profiles()
            }
            self.paths = paths
            value = loaded
            return loaded
        }
    }

    private static let cache = ProfileCache()

    static func profiles(paths: [String]) -> Profiles { cache.profiles(for: paths) }

    /// What a scan with this profile and these extra folders runs with.
    /// Empty when the engine could not be asked.
    static func configuration(profile: String, paths: [String]) -> ScanConfiguration {
        profiles(paths: paths).profiles[profile] ?? ScanConfiguration()
    }

    static func detectors(paths: [String] = []) -> [String] { profiles(paths: paths).detectors }

    // MARK: Scan

    static func scanArguments(
        profile: String,
        paths: [String],
        corpus: String?,
        corpusYara: Bool?,
        bundledRules: Bool
    ) -> [String] {
        var arguments = ["protection", "--profile", profile, "--json"]
        arguments += paths.flatMap { ["--path", $0] }
        if !bundledRules { arguments.append("--no-bundled-rules") }
        if let corpus {
            arguments += ["--corpus", corpus]
            if let corpusYara { arguments.append(corpusYara ? "--corpus-yara" : "--no-corpus-yara") }
        }
        return arguments
    }

    static func scan(
        profile: String,
        paths: [String],
        corpus: String?,
        corpusYara: Bool?,
        bundledRules: Bool,
        binary: URL? = nil
    ) async throws -> ProtectionReport {
        try await RustBackend.json(
            ProtectionReport.self,
            scanArguments(profile: profile, paths: paths, corpus: corpus, corpusYara: corpusYara, bundledRules: bundledRules),
            timeout: 4 * 3_600,
            binary: binary
        )
    }

    // MARK: Bundled rules

    struct RuleFile: Decodable, Sendable {
        let name: String
        let path: String
        let bytes: Int64
        let allocated: Int64
        let modified: Date?
        let rules: [String]
    }

    struct Binary: Decodable, Sendable {
        let name: String
        let bytes: Int64
    }

    struct RuleFiles: Decodable, Sendable {
        let directory: String?
        /// The folder the rules, tools and licences are bundled in.
        let resources: String?
        let files: [RuleFile]
        let binaries: [Binary]
    }

    static func ruleFiles(binary: URL? = nil) async throws -> RuleFiles {
        try await RustBackend.json(RuleFiles.self, ["protection", "--rule-files"], binary: binary)
    }

    // MARK: Corpus

    struct CorpusStatus: Decodable, Sendable {
        let source: String
        let remote: Bool
        let cachePath: String?
        let cached: Bool
        let cacheBytes: Int64
        let cacheLifetime: TimeInterval
        let meta: ProtectionCorpusMeta?
        let info: CorpusInfo?
        let infoError: String?
        let fetchError: String?
    }

    static func corpusStatus(source: String, refresh: Bool, binary: URL? = nil) async throws -> CorpusStatus {
        try await RustBackend.json(
            CorpusStatus.self,
            ["protection", "--corpus-status", source] + (refresh ? ["--corpus-refresh"] : []),
            binary: binary
        )
    }

    // MARK: Quarantine

    struct QuarantineEntry: Decodable, Sendable {
        let record: QuarantineRecord
        let bytes: Int64
        let present: Bool
        let originalOccupied: Bool
    }

    struct Quarantine: Decodable, Sendable {
        let root: String
        let entries: [QuarantineEntry]
    }

    static func quarantine(binary: URL? = nil) async throws -> Quarantine {
        try await RustBackend.json(Quarantine.self, ["quarantine", "--list"], binary: binary)
    }

    static func quarantine(path: String, reason: String, binary: URL? = nil) async throws -> QuarantineRecord {
        try await RustBackend.json(QuarantineRecord.self, ["quarantine", path, "--reason", reason, "--json"], binary: binary)
    }

    @discardableResult
    static func restore(id: String, binary: URL? = nil) async throws -> QuarantineRecord {
        try await RustBackend.json(QuarantineRecord.self, ["quarantine", "--restore-id", id], binary: binary)
    }

    static func deleteQuarantined(ids: [String], binary: URL? = nil) async throws -> RemovalSummary {
        guard !ids.isEmpty else { return RemovalSummary() }
        let payload = try await RustBackend.json(
            RustRemovePayload.self,
            ["quarantine", "--delete-ids", ids.joined(separator: ",")],
            binary: binary
        )
        return RemovalSummary(removed: payload.removed, bytes: payload.bytes, failures: payload.failures.map { ($0.path, $0.reason) })
    }

    // MARK: Deep cleaning

    private struct CleanRequest<Report: Encodable & Sendable>: Encodable, Sendable {
        let kind: String
        let report: Report
        var permanent = false
    }

    private static func clean<Report: Encodable & Sendable>(_ kind: String, _ report: Report, binary: URL?) async throws -> DeepCleanResult {
        try await RustBackend.json(
            DeepCleanResult.self,
            ["deep-clean", "--apply", "--yes"],
            stdin: try RustBackend.makeEncoder().encode(CleanRequest(kind: kind, report: report)),
            timeout: RustBackend.scanTimeout,
            binary: binary
        )
    }

    /// Moves the messages in the picked Mail Trash mailboxes to the Trash.
    static func cleanMailTrash(_ report: MailTrashReport, binary: URL? = nil) async throws -> DeepCleanResult {
        try await clean("mailTrash", report, binary: binary)
    }

    /// Moves every copy but one of each picked group to the Trash.
    static func cleanPhotoDuplicates(_ report: PhotosDuplicateReport, binary: URL? = nil) async throws -> DeepCleanResult {
        try await clean("photos", report, binary: binary)
    }

    /// Removes the picked old versions of documents.
    static func cleanDocumentVersions(_ report: DocumentVersionsReport, binary: URL? = nil) async throws -> DeepCleanResult {
        try await clean("documentVersions", report, binary: binary)
    }
}
