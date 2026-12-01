import Foundation

// MARK: - Models

struct BrewPackage: Codable, Identifiable, Hashable, Sendable {
    let name: String
    let displayName: String?
    let description: String?
    let version: String?
    let installedVersions: [String]
    let kind: String
    let tap: String?
    let pinned: Bool
    let outdated: Bool
    let latestVersion: String?
    let bytes: Int64?

    var id: String { "\(kind):\(name)" }
    var isCask: Bool { kind == "cask" }
    var title: String { displayName ?? name }
}

struct BrewTap: Codable, Identifiable, Hashable, Sendable {
    let name: String
    let path: String?
    let formulaCount: Int?
    let caskCount: Int?
    var id: String { name }
}

struct BrewService: Codable, Identifiable, Hashable, Sendable {
    let name: String
    let status: String
    let user: String?
    let file: String?
    var id: String { name }
    var isRunning: Bool { status.lowercased() == "started" || status.lowercased() == "running" }
}

struct BrewList: Codable, Sendable {
    let brewVersion: String
    let prefix: String
    let formulae: [BrewPackage]
    let casks: [BrewPackage]
}

struct BrewSearchPayload: Decodable, Sendable {
    let query: String
    let formulae: [BrewPackage]
    let casks: [BrewPackage]
}

struct BrewServicesPayload: Decodable, Sendable {
    let services: [BrewService]
}

struct BrewTapsPayload: Decodable, Sendable {
    let taps: [BrewTap]
}

struct BrewAction: Decodable, Sendable {
    let apply: Bool
    let command: String
    let ok: Bool
    let output: String
}

struct BrewInfo: Decodable, Sendable {
    let package: BrewPackage
    let homepage: String?
    let license: String?
    let caveats: String?
    let dependencies: [String]
    let requiredBy: [String]
    let artifacts: [String]
    let installedOnRequest: Bool
}

// MARK: - Calls

extension RustBackend {
    static func brewInstalled() async throws -> BrewList {
        try await json(BrewList.self, ["brew", "--installed", "--json"], timeout: 120)
    }

    static func brewOutdated() async throws -> BrewList {
        try await json(BrewList.self, ["brew", "--outdated", "--json"], timeout: 120)
    }

    static func brewSearch(_ query: String) async throws -> BrewSearchPayload {
        try await json(BrewSearchPayload.self, ["brew", "--search", query, "--json"], timeout: 120)
    }

    static func brewServices() async throws -> [BrewService] {
        try await json(BrewServicesPayload.self, ["brew", "--services", "--json"], timeout: 120).services
    }

    static func brewTaps() async throws -> [BrewTap] {
        try await json(BrewTapsPayload.self, ["brew", "--taps", "--json"], timeout: 120).taps
    }

    static func brewInfo(_ name: String) async throws -> BrewInfo {
        try await json(BrewInfo.self, ["brew", "--info", name, "--json"], timeout: 120)
    }

    static func brewInstall(_ name: String, cask: Bool) async throws -> BrewAction {
        var arguments = ["brew", "--install", name, "--apply", "--yes", "--json"]
        if cask { arguments.append("--cask") }
        return try await json(BrewAction.self, arguments, timeout: 1_800)
    }

    static func brewUninstall(_ name: String, cask: Bool, zap: Bool) async throws -> BrewAction {
        var arguments = ["brew", "--uninstall", name, "--apply", "--yes", "--json"]
        if cask { arguments.append("--cask") }
        if zap { arguments.append("--zap") }
        return try await json(BrewAction.self, arguments, timeout: 1_800)
    }

    static func brewUpgrade(_ name: String, cask: Bool) async throws -> BrewAction {
        var arguments = ["brew", "--upgrade", name, "--apply", "--yes", "--json"]
        if cask { arguments.append("--cask") }
        return try await json(BrewAction.self, arguments, timeout: 1_800)
    }

    static func brewUpgradeAll() async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--upgrade-all", "--apply", "--yes", "--json"], timeout: 1_800)
    }

    static func brewStartService(_ name: String) async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--service-start", name, "--apply", "--yes", "--json"], timeout: 300)
    }

    static func brewStopService(_ name: String) async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--service-stop", name, "--apply", "--yes", "--json"], timeout: 300)
    }

    static func brewAddTap(_ name: String) async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--tap-add", name, "--apply", "--yes", "--json"], timeout: 300)
    }

    static func brewRemoveTap(_ name: String) async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--tap-remove", name, "--apply", "--yes", "--json"], timeout: 300)
    }

    static func brewUpdate() async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--update", "--apply", "--yes", "--json"], timeout: 300)
    }

    static func brewCleanup() async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--cleanup", "--apply", "--yes", "--json"], timeout: 300)
    }

    static func brewDoctor() async throws -> BrewAction {
        try await json(BrewAction.self, ["brew", "--doctor", "--json"], timeout: 300)
    }
}
