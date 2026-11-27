import Foundation
import MacLeanCore

/// Apps, memory, permissions, thinning and the administrator retry, as the
/// app asks the engine for them.
extension RustBackend {
    // MARK: Apps

    /// The installed apps with when each was last opened.
    static func installedAppsWithLastUsed(binary: URL? = nil) async throws -> [InstalledApp] {
        try await json(RustAppsPayload.self, ["apps", "--json", "--last-used"], binary: binary).apps
    }

    /// One app, measured, with when it was last opened; nil when there is no
    /// app at the path. Waits for the engine: for use off the main thread.
    static func installedApp(path: String, binary: URL? = nil) throws -> InstalledApp? {
        let raw = try blocking(["apps", "--app", path], timeout: defaultTimeout, binary: binary)
        return try makeDecoder().decode(RustAppsPayload.self, from: raw).apps.first
    }

    // MARK: Performance

    private struct MemoryPayload: Decodable { let memory: MemoryStats? }
    private struct OutputPayload: Decodable { let output: String }

    /// How memory is used now.
    static func memory(binary: URL? = nil) async throws -> MemoryStats? {
        try await json(MemoryPayload.self, ["performance", "--memory"], binary: binary).memory
    }

    /// Flushes the DNS cache; what the tools said.
    static func flushDNS(binary: URL? = nil) async throws -> String {
        try await json(OutputPayload.self, ["performance", "--flush-dns", "--yes", "--json"], binary: binary).output
    }

    /// Moves launch agents the user picked to the Trash. Each is removed
    /// only from the folder it sits in.
    static func removeStartupItems(_ paths: [String], binary: URL? = nil) async throws -> RemovalSummary {
        let payload = try await json(
            RustRemovePayload.self,
            ["remove-items", "--apply", "--yes", "--json"],
            stdin: try makeEncoder().encode(RustRemoveStartupRequest(paths: paths)),
            binary: binary
        )
        return RemovalSummary(removed: payload.removed, bytes: payload.bytes, failures: payload.failures.map { ($0.path, $0.reason) })
    }

    // MARK: Thinning

    private struct ThinRequest: Encodable {
        let kind = "thin"
        let items: [UniversalBinaryItem]
        let architecture: String
        let resign: Bool
    }

    /// Cuts universal apps down to one architecture, keeping a backup.
    static func thin(_ items: [UniversalBinaryItem], architecture: String, resign: Bool = true, binary: URL? = nil) async throws -> UniversalThinResult {
        try await json(
            UniversalThinResult.self,
            ["deep-clean", "--apply", "--yes"],
            stdin: try makeEncoder().encode(ThinRequest(items: items, architecture: architecture, resign: resign)),
            timeout: scanTimeout,
            binary: binary
        )
    }

    // MARK: Permissions

    /// What resetting a permission ran and said. Without `apply`, only the
    /// command it would run.
    struct PermissionReset: Decodable, Sendable {
        let apply: Bool
        let command: String
        let status: Int32?
        let stdout: String?
        let stderr: String?

        var output: String { ((stdout ?? "") + (stderr ?? "")).trimmingCharacters(in: .whitespacesAndNewlines) }
        var failure: String {
            let text = (stderr ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            return text.isEmpty ? "tccutil exited \(status ?? -1)" : text
        }
    }

    static func resetPermission(service: String, client: String, apply: Bool = true, binary: URL? = nil) async throws -> PermissionReset {
        try await json(
            PermissionReset.self,
            ["permissions", "--reset", service, "--bundle", client, "--json"] + (apply ? ["--apply", "--yes"] : []),
            binary: binary
        )
    }

    // MARK: What a removal left behind

    /// Something a removal could not remove, and what can be done about it.
    struct RescueItem: Decodable, Sendable, Equatable {
        let path: String
        let reason: String
        /// `elevate`, `refused`, `gone` or `notAPath`.
        let verdict: String
        let why: String?
        let hint: String?
        /// What to type in Terminal to remove it by hand.
        let command: String
    }

    struct RescueResult: Decodable, Sendable, Equatable {
        let path: String
        let ok: Bool
        let message: String
        let hint: String?
    }

    struct RescueOutcome: Decodable, Sendable {
        let results: [RescueResult]
        let cancelled: Bool
        let error: String?

        var removed: [String] { results.filter(\.ok).map(\.path) }
    }

    private struct RescueFailure: Encodable {
        let path: String
        let reason: String
    }

    /// For each failure of a removal: whether a retry as administrator is
    /// worth offering, and why not when it is not.
    static func rescueAssess(_ failures: [(path: String, reason: String)], binary: URL? = nil) async throws -> [RescueItem] {
        try await json(
            [RescueItem].self,
            ["rescue", "--assess"],
            stdin: try makeEncoder().encode(failures.map { RescueFailure(path: $0.path, reason: $0.reason) }),
            binary: binary
        )
    }

    /// Retries the removal of `paths` with administrator rights. When `prompt`
    /// is true the engine runs as root through the app's shared administrator
    /// grant, so it reuses the password already given and starts no prompt of
    /// its own. The engine takes only the paths it would itself offer.
    static func rescueRun(_ paths: [String], prompt: Bool, binary: URL? = nil) async throws -> RescueOutcome {
        let input = try makeEncoder().encode(paths)
        if prompt {
            let binaryURL: URL
            if let binary {
                binaryURL = binary
            } else {
                binaryURL = try binaryPath()
            }
            let home = FileManager.default.homeDirectoryForCurrentUser.path
            let owner = "\(getuid()):\(getgid())"
            let result = AdminRunner.run(
                binary: binaryURL.path,
                arguments: [
                    "rescue", "--run", "--no-prompt",
                    "--home=\(home)", "--owner=\(owner)",
                ],
                stdin: input,
                timeout: 900
            )
            if result.status == AdminRunner.cancelledStatus {
                return RescueOutcome(results: [], cancelled: true, error: nil)
            }
            if result.status != 0, result.stdout.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                throw RustBackendError.failed(code: result.status, message: result.stderr)
            }
            do {
                return try makeDecoder().decode(RescueOutcome.self, from: Data(result.stdout.utf8))
            } catch {
                let preview = String(result.stdout.prefix(400))
                throw RustBackendError.decode("\(error.localizedDescription) — \(preview)")
            }
        }
        return try await json(
            RescueOutcome.self,
            ["rescue", "--run", "--no-prompt"],
            stdin: input,
            timeout: 900,
            binary: binary
        )
    }
}
