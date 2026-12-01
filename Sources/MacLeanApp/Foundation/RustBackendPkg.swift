import Foundation

struct PkgReceipt: Decodable, Identifiable, Hashable, Sendable {
    let id: String
    let version: String?
    let volume: String?
    let location: String?
    let installTime: String?

    var installedDate: Date? {
        installTime.flatMap(Double.init).map(Date.init(timeIntervalSince1970:))
    }
}

struct PkgListPayload: Decodable, Sendable {
    let receipts: [PkgReceipt]
}

struct PkgFilesPayload: Decodable, Sendable {
    let id: String
    let files: [String]
    let bytes: Int64?
}

struct PkgAction: Decodable, Sendable {
    let apply: Bool
    let command: String
    let ok: Bool
    let output: String
}

extension RustBackend {
    static func pkgReceipts() async throws -> [PkgReceipt] {
        try await json(PkgListPayload.self, ["pkg", "--list", "--json"], timeout: 240).receipts
    }

    static func pkgFiles(_ id: String) async throws -> PkgFilesPayload {
        try await json(PkgFilesPayload.self, ["pkg", "--files", id, "--json"], timeout: 120)
    }

    static func pkgForget(_ id: String) async throws -> PkgAction {
        try await json(PkgAction.self, ["pkg", "--forget", id, "--apply", "--yes", "--json"], timeout: 120)
    }
}
