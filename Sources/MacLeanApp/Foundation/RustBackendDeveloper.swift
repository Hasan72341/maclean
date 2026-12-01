import Foundation

/// A `maclean` link found in one of the usual bin folders.
struct ShellLink: Codable, Hashable, Sendable {
    let path: String
    let target: String
    /// Points into MacLean, so MacLean may replace or remove it.
    let ours: Bool
    /// Points at this app's copy.
    let current: Bool
}

/// `maclean shell --json`: can a new Terminal window run maclean, and is
/// completion on.
struct ShellStatus: Codable, Sendable {
    let binary: String
    let shell: String
    let links: [ShellLink]
    let onPath: String?
    let onPathIsCurrent: Bool
    let recommendedDir: String
    let recommendedNeedsAdmin: Bool
    let completionFile: String
    let completionInstalled: Bool
}

struct ShellChange: Codable, Sendable {
    let action: String
    let path: String
    let changed: Bool
    let message: String
}

/// `maclean purge --paths --json`: the folders searched for project build files.
struct PurgeFolders: Codable, Sendable {
    let config: String
    /// The folders come from the config file rather than the defaults.
    let custom: Bool
    let paths: [String]
    let defaults: [String]
}

/// One run of the command-line tool, from `maclean history --json`.
struct CLISession: Codable, Hashable, Sendable, Identifiable {
    struct Actions: Codable, Hashable, Sendable {
        var trashed: Int = 0
        var removed: Int = 0
        var rebuilt: Int = 0
        var skipped: Int = 0
        var failed: Int = 0
    }

    let runId: String
    let command: String
    let startedAt: String?
    let endedAt: String?
    let items: Int?
    let size: String?
    let failedTasks: Int?
    let actions: Actions?

    var id: String { runId }

    enum CodingKeys: String, CodingKey {
        case runId = "run_id", command, startedAt = "started_at", endedAt = "ended_at"
        case items, size, failedTasks = "failed_tasks", actions
    }
}

struct CLIHistory: Codable, Sendable {
    struct Logs: Codable, Sendable {
        let operations: String?
        let deletions: String?
    }

    let sessions: [CLISession]
    let logs: Logs?
}

extension RustBackend {
    static func shellStatus() async throws -> ShellStatus {
        try await json(ShellStatus.self, ["shell", "--json"], timeout: 20)
    }

    static func completion(on: Bool, shell: String) async throws -> ShellChange {
        try await json(ShellChange.self, completionArguments(on: on, shell: shell), timeout: 20)
    }

    static func completionArguments(on: Bool, shell: String) -> [String] {
        ["shell", on ? "--completion" : "--remove-completion", shell, "--apply", "--yes", "--json"]
    }

    static func linkArguments(dir: String) -> [String] {
        ["shell", "--link", "--dir", dir, "--apply", "--yes", "--json"]
    }

    static let unlinkArguments = ["shell", "--unlink", "--apply", "--yes", "--json"]

    static func purgeFolders(add: [String] = [], remove: [String] = [], reset: Bool = false) async throws -> PurgeFolders {
        try await json(PurgeFolders.self, purgeFolderArguments(add: add, remove: remove, reset: reset), timeout: 20)
    }

    static func purgeFolderArguments(add: [String], remove: [String], reset: Bool) -> [String] {
        ["purge", "--paths"]
            + (reset ? ["--reset-paths"] : [])
            + add.flatMap { ["--add-path", $0] }
            + remove.flatMap { ["--remove-path", $0] }
            + ["--json"]
    }

    static func cliHistory(limit: Int = 40) async throws -> CLIHistory {
        try await json(CLIHistory.self, ["history", "--json", "--limit", String(min(200, max(1, limit)))], timeout: 20)
    }
}
