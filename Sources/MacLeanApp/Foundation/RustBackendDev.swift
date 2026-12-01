import Foundation
import MacLeanCore

/// One thing a developer tool keeps on disk: a DerivedData folder, a
/// simulator, an emulator, a package cache.
struct DevItem: Codable, Hashable, Sendable {
    let path: String
    let name: String
    let bytes: Int64
    let modified: Date?
    let risk: String
    let autoselect: Bool
    let note: String?
    /// A simulator's UDID.
    let id: String?

    /// Simulators are removed by UDID, everything else by path.
    var key: String { id ?? path }
    var isSafe: Bool { risk == "safe" }

    enum CodingKeys: String, CodingKey {
        case path, name, bytes, modified, risk, autoselect, note, id
    }
}

struct DevGroup: Codable, Hashable, Sendable, Identifiable {
    let id: String
    let title: String
    let detail: String
    /// `trash`, `simulator` (removed with simctl) or `none` (report only).
    let action: String
    let bytes: Int64
    let items: [DevItem]

    var removable: Bool { action != "none" }
}

struct DevTool: Codable, Hashable, Sendable, Identifiable {
    let id: String
    let name: String
    let installed: Bool
    let version: String?
    let app: String?
    let running: Bool
    let bytes: Int64
    let groups: [DevGroup]

    var reclaimable: Int64 {
        groups.filter(\.removable).flatMap(\.items).filter(\.autoselect).reduce(0) { $0 + $1.bytes }
    }
}

struct DevReport: Codable, Sendable {
    let tools: [DevTool]
    let bytes: Int64
    let reclaimable: Int64
}

struct DevCleanResult: Codable, Sendable {
    var planned: [String] = []
    var removed: [String] = []
    var bytes: Int64 = 0
    var failed: [DeepCleanFailure] = []
    var moves: [TranslationMove] = []
}

extension RustBackend {
    static func devReport(tool: String? = nil) async throws -> DevReport {
        try await json(DevReport.self, ["dev"] + (tool.map { ["--tool", $0] } ?? []) + ["--json"], timeout: 300)
    }

    /// Exit status 1 means some items failed; the JSON says which.
    static func devClean(paths: [String], simulators: [String]) async throws -> DevCleanResult {
        struct Request: Encodable { let paths: [String]; let simulators: [String]; let permanent: Bool }
        return try await json(
            DevCleanResult.self,
            ["dev", "--clean", "--apply", "--yes", "--json"],
            stdin: try JSONEncoder().encode(Request(paths: paths, simulators: simulators, permanent: RemovalPreference.permanent)),
            timeout: 1_800,
            acceptedStatuses: [0, 1]
        )
    }
}
