import Foundation
import MacLeanCore

/// One `.lproj` folder an app could do without.
struct TranslationFolder: Codable, Hashable, Sendable {
    let path: String
    let language: String
    let bytes: Int64
}

/// An app with translations for languages this Mac's user does not use.
struct TranslationApp: Codable, Identifiable, Hashable, Sendable {
    let path: String
    let name: String
    let bundleId: String?
    let kept: [String]
    let removable: [TranslationFolder]
    let bytes: Int64
    /// `ready`, `needsAdmin`, or why it is left alone: `apple`, `appStore`, `restricted`.
    let status: String
    let reason: String?

    var id: String { path }
    var isReady: Bool { status == "ready" }
    var needsAdmin: Bool { status == "needsAdmin" }
    var canRemove: Bool { isReady || needsAdmin }
}

struct TranslationReport: Codable, Sendable {
    let languages: [String]
    let apps: [TranslationApp]
    let bytes: Int64
    let adminBytes: Int64
}

struct TranslationMove: Codable, Hashable, Sendable {
    let from: String
    let to: String
}

struct TranslationResult: Codable, Sendable {
    var planned: [String] = []
    var removed: [String] = []
    var resigned: [String] = []
    var moves: [TranslationMove] = []
    var bytes: Int64 = 0
    var failed: [DeepCleanFailure] = []
}

extension RustBackend {
    static func translations() async throws -> TranslationReport {
        try await json(TranslationReport.self, ["system", "--translations", "--json"], timeout: 120)
    }

    /// Exit status 1 means some apps failed; the JSON still says which and
    /// holds the moves of the ones that worked.
    static func removeTranslations(apps: [String]) async throws -> TranslationResult {
        try await json(
            TranslationResult.self,
            translationArguments(apps: apps),
            timeout: 900,
            acceptedStatuses: [0, 1]
        )
    }

    static func restoreTranslations(movesFile: URL) async throws -> TranslationResult {
        try await json(
            TranslationResult.self,
            restoreArguments(movesFile: movesFile),
            timeout: 900,
            acceptedStatuses: [0, 1]
        )
    }

    static func translationArguments(apps: [String]) -> [String] {
        ["system", "--translations"] + apps.flatMap { ["--app", $0] } + ["--apply", "--yes", "--json"]
    }

    static func restoreArguments(movesFile: URL) -> [String] {
        ["system", "--translations", "--restore", "--moves-file", movesFile.path, "--apply", "--yes", "--json"]
    }
}
