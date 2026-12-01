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

    private struct StatusPayload: Decodable { let readings: HardwareReadings }

    /// Temperatures, fans, power, GPUs, Bluetooth and the proxy, from the
    /// engine's `status`. Read when a screen that shows them opens.
    static func hardwareReadings(binary: URL? = nil) async throws -> HardwareReadings {
        try await json(StatusPayload.self, ["status", "--json"], binary: binary).readings
    }

    /// Swap in use and the apps holding memory out of RAM (`maclean swap`).
    static func swapReport(binary: URL? = nil) async throws -> SwapReport {
        try await json(SwapReport.self, ["swap", "--json", "--limit", "25"], binary: binary)
    }

    /// Quits what holds memory out of RAM, then reads the swap again. The
    /// engine refuses MacLean itself and macOS; exit 1 means it did not quit.
    static func quitSwapHolder(pid: Int32, force: Bool, binary: URL? = nil) async throws -> SwapReport {
        try await json(SwapReport.self, ["swap", "--quit", String(pid), "--yes", "--json"] + (force ? ["--force"] : []),
                       timeout: 60, binary: binary, acceptedStatuses: [0, 1])
    }

    private struct MemoryPayload: Decodable { let memory: MemoryStats? }

    /// How memory is used now.
    static func memory(binary: URL? = nil) async throws -> MemoryStats? {
        try await json(MemoryPayload.self, ["performance", "--memory"], binary: binary).memory
    }

    /// Removes the launch agents the user picked, deleted or moved to the
    /// Trash as Settings → General says. Each is removed only from the folder
    /// it sits in.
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
            // The mode decides what is offered: root deletes nothing below a
            // folder the person can change, but may move it to the Trash.
            ["rescue", "--assess", RemovalPreference.flag],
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
                    // Run as root, the environment does not carry the mode.
                    RemovalPreference.flag,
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
            ["rescue", "--run", "--no-prompt", RemovalPreference.flag],
            stdin: input,
            timeout: 900,
            binary: binary
        )
    }
}

/// The readings `maclean status --json` takes beyond CPU, memory and disk
/// space. A temperature, fan or wattage the Mac does not report is 0.
struct HardwareReadings: Decodable, Sendable, Equatable {
    struct GPU: Decodable, Sendable, Equatable {
        let name: String
        let usagePercent: Double
        let memoryUsedBytes: Int64
        /// Set aside by the GPU, used or not.
        let memoryAllocatedBytes: Int64
        /// The pool it draws from: the RAM when integrated, else its VRAM.
        let memoryTotalBytes: Int64
        let cores: Int
        let integrated: Bool
        /// "unified" (Apple silicon), "shared" (Intel graphics), "dedicated" or "unknown".
        let memory: String
    }

    struct Thermal: Decodable, Sendable, Equatable {
        let cpuCelsius: Double
        let gpuCelsius: Double
        let batteryCelsius: Double
        let fanRpm: [Double]
        let systemWatts: Double
        let adapterWatts: Double
        /// Positive while the battery discharges.
        let batteryWatts: Double
    }

    struct Sensor: Decodable, Sendable, Equatable {
        let name: String
        let celsius: Double
    }

    struct Proxy: Decodable, Sendable, Equatable {
        let enabled: Bool
        let kind: String
        let host: String
    }

    struct BluetoothDevice: Decodable, Sendable, Equatable {
        let name: String
        let connected: Bool
        /// "80%", or "L 70% R 80% Case 50%"; empty when unknown.
        let battery: String
        let kind: String
    }

    let gpus: [GPU]
    let thermal: Thermal
    let sensors: [Sensor]
    let proxy: Proxy
    let bluetooth: [BluetoothDevice]
}

/// `maclean swap --json`.
struct SwapReport: Decodable, Sendable, Equatable {
    struct Usage: Decodable, Sendable, Equatable {
        struct File: Decodable, Sendable, Equatable {
            let path: String
            let bytes: Int64
        }
        let totalBytes: Int64
        let usedBytes: Int64
        let files: [File]
        let filesBytes: Int64
    }

    struct Holder: Decodable, Sendable, Equatable, Identifiable {
        let name: String
        let path: String
        let pid: Int32?
        let processes: Int
        let memoryBytes: Int64
        let outOfRamBytes: Int64
        /// Why MacLean will not quit it; nil when it may.
        let protected: String?
        var id: String { path + (pid.map { "#\($0)" } ?? "") }
    }

    struct Quit: Decodable, Sendable, Equatable {
        let pid: Int32
        let name: String
        /// quit, stillRunning, refused, notFound or failed.
        let result: String
        let reason: String?
    }

    let swap: Usage
    let holders: [Holder]
    let quit: [Quit]?
    let swapAfter: Usage?
}
