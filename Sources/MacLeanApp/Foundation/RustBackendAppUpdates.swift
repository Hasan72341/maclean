import Foundation

struct AppUpdate: Decodable, Identifiable, Hashable, Sendable {
    let name: String
    let bundleId: String?
    let path: String
    let currentVersion: String?
    let latestVersion: String?
    let source: String
    let actionUrl: String?
    let notes: String?
    let bytes: Int64?

    var id: String { "\(source):\(bundleId ?? name)" }

    var sourceLabel: String {
        switch source {
        case "homebrew": return "HOMEBREW"
        case "appStore": return "APP STORE"
        default: return "SPARKLE"
        }
    }
}

struct AppUpdatesPayload: Decodable, Sendable {
    let updates: [AppUpdate]
}

extension RustBackend {
    static func appUpdates() async throws -> [AppUpdate] {
        try await json(AppUpdatesPayload.self, ["app-updates", "--json"], timeout: 240).updates
    }
}
