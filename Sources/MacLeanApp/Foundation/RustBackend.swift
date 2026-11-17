import Foundation
import MacLeanCore

enum RustBackendError: LocalizedError, Sendable {
    case binaryNotFound
    case launch(String)
    case failed(code: Int32, message: String)
    case decode(String)
    case timedOut(TimeInterval)
    case cancelled

    var errorDescription: String? {
        switch self {
        case .binaryNotFound:
            return "The maclean backend binary could not be found. Set MACLEAN_RUST_BIN or bundle it at Contents/Resources/bin/maclean."
        case .launch(let message):
            return "Could not start the maclean backend: \(message)"
        case .failed(let code, let message):
            // The binary names itself before what went wrong; here that is noise.
            var detail = message.trimmingCharacters(in: .whitespacesAndNewlines)
            if detail.hasPrefix("maclean: ") { detail.removeFirst("maclean: ".count) }
            return detail.isEmpty ? "The maclean backend exited with status \(code)." : detail
        case .decode(let message):
            return "Could not read the maclean backend output: \(message)"
        case .timedOut(let seconds):
            return "The maclean backend did not finish within \(Int(seconds)) seconds."
        case .cancelled:
            return "Cancelled."
        }
    }
}

/// Runs the Rust `maclean` binary and decodes its JSON into the models the
/// views already use. The binary is always started directly (never through a
/// shell) with its arguments as an array.
enum RustBackend {
    static let defaultTimeout: TimeInterval = 600
    static let scanTimeout: TimeInterval = 1_800

    // MARK: - Binary lookup

    static func binaryPath(fileManager: FileManager = .default) throws -> URL {
        var candidates: [URL] = []

        if let override = ProcessInfo.processInfo.environment["MACLEAN_RUST_BIN"],
           !override.isEmpty {
            candidates.append(URL(fileURLWithPath: override))
        }
        if let resource = Bundle.main.resourceURL {
            candidates.append(resource.appendingPathComponent("bin/maclean"))
        }
        candidates.append(Bundle.main.bundleURL.appendingPathComponent("Contents/Resources/bin/maclean"))

        if let root = ProcessInfo.processInfo.environment["MACLEAN_REPO_ROOT"], !root.isEmpty {
            candidates.append(URL(fileURLWithPath: root).appendingPathComponent("rust/target/release/maclean"))
            candidates.append(URL(fileURLWithPath: root).appendingPathComponent("dist/maclean"))
        }

        var directory = URL(fileURLWithPath: fileManager.currentDirectoryPath)
        for _ in 0 ..< 8 {
            candidates.append(directory.appendingPathComponent("rust/target/release/maclean"))
            candidates.append(directory.appendingPathComponent("dist/maclean"))
            let parent = directory.deletingLastPathComponent()
            if parent.path == directory.path { break }
            directory = parent
        }

        for candidate in candidates where fileManager.isExecutableFile(atPath: candidate.path) {
            return candidate
        }
        throw RustBackendError.binaryNotFound
    }

    static func isAvailable() -> Bool {
        (try? binaryPath()) != nil
    }

    // MARK: - Process

    private final class ProcessHandle: @unchecked Sendable {
        private let lock = NSLock()
        private var process: Process?

        func attach(_ process: Process) {
            lock.lock()
            self.process = process
            lock.unlock()
        }

        @discardableResult
        func terminate() -> Bool {
            lock.lock()
            let process = self.process
            lock.unlock()
            guard let process, process.isRunning else { return false }
            process.terminate()
            return true
        }
    }

    private final class RunFlags: @unchecked Sendable {
        private let lock = NSLock()
        private var cancelled = false
        private var timedOut = false
        private var finished = false

        func cancel() {
            lock.lock()
            cancelled = true
            lock.unlock()
        }

        var isCancelled: Bool {
            lock.lock()
            defer { lock.unlock() }
            return cancelled
        }

        var didTimeOut: Bool {
            lock.lock()
            defer { lock.unlock() }
            return timedOut
        }

        func beginTimeout() -> Bool {
            lock.lock()
            defer { lock.unlock() }
            guard !finished, !cancelled, !timedOut else { return false }
            timedOut = true
            return true
        }

        func finish() {
            lock.lock()
            finished = true
            lock.unlock()
        }
    }

    private final class DataBox: @unchecked Sendable {
        private let lock = NSLock()
        private var data = Data()

        func append(_ chunk: Data) {
            lock.lock()
            data.append(chunk)
            lock.unlock()
        }

        var value: Data {
            lock.lock()
            defer { lock.unlock() }
            return data
        }
    }

    static func data(
        _ arguments: [String],
        stdin: Data? = nil,
        timeout: TimeInterval = defaultTimeout,
        binary override: URL? = nil
    ) async throws -> Data {
        let binary = try override ?? binaryPath()
        let handle = ProcessHandle()
        let flags = RunFlags()

        return try await withTaskCancellationHandler {
            try await Task.detached(priority: .userInitiated) {
                try runSync(
                    binary: binary,
                    arguments: arguments,
                    stdin: stdin,
                    timeout: timeout,
                    handle: handle,
                    flags: flags
                )
            }.value
        } onCancel: {
            flags.cancel()
            handle.terminate()
        }
    }

    /// Runs the binary and hands over its output a line at a time, as each
    /// line arrives: for work that reports what it is doing while it does it.
    /// Cancelling the task ends the process; the lines already handed over
    /// stand.
    static func lines(
        _ arguments: [String],
        stdin: Data? = nil,
        timeout: TimeInterval = scanTimeout,
        binary override: URL? = nil,
        onLine: @escaping @Sendable (Data) -> Void
    ) async throws {
        let binary = try override ?? binaryPath()
        let handle = ProcessHandle()
        let flags = RunFlags()

        _ = try await withTaskCancellationHandler {
            try await Task.detached(priority: .userInitiated) {
                try runSync(
                    binary: binary,
                    arguments: arguments,
                    stdin: stdin,
                    timeout: timeout,
                    handle: handle,
                    flags: flags,
                    onLine: onLine
                )
            }.value
        } onCancel: {
            flags.cancel()
            handle.terminate()
        }
    }

    /// Runs the binary and waits for it, on the calling thread. Only for
    /// calls that answer in milliseconds and whose answer the caller cannot
    /// go on without, such as reading or changing the rule book.
    static func blocking(
        _ arguments: [String],
        stdin: Data? = nil,
        timeout: TimeInterval = 30,
        binary override: URL? = nil
    ) throws -> Data {
        try runSync(
            binary: try override ?? binaryPath(),
            arguments: arguments,
            stdin: stdin,
            timeout: timeout,
            handle: ProcessHandle(),
            flags: RunFlags()
        )
    }

    private static func runSync(
        binary: URL,
        arguments: [String],
        stdin: Data?,
        timeout: TimeInterval,
        handle: ProcessHandle,
        flags: RunFlags,
        onLine: (@Sendable (Data) -> Void)? = nil
    ) throws -> Data {
        if flags.isCancelled { throw RustBackendError.cancelled }

        let process = Process()
        process.executableURL = binary
        process.arguments = arguments
        process.qualityOfService = .userInitiated

        let outputPipe = Pipe()
        let errorPipe = Pipe()
        process.standardOutput = outputPipe
        process.standardError = errorPipe

        var inputPipe: Pipe?
        if stdin != nil {
            let pipe = Pipe()
            inputPipe = pipe
            process.standardInput = pipe
        } else {
            process.standardInput = FileHandle.nullDevice
        }

        var environment = ProcessInfo.processInfo.environment
        environment["NO_COLOR"] = "1"
        process.environment = environment

        // Signalled when the binary ends. `waitUntilExit()` is not used: it
        // keeps the calling thread's run loop turning, and on the main thread
        // that lets a redraw begin inside a call that holds a lock the redraw
        // then asks for.
        let exited = DispatchSemaphore(value: 0)
        process.terminationHandler = { _ in exited.signal() }

        do {
            try process.run()
        } catch {
            throw RustBackendError.launch(error.localizedDescription)
        }
        handle.attach(process)

        if flags.isCancelled {
            handle.terminate()
        }

        let output = DataBox()
        let errorOutput = DataBox()
        let group = DispatchGroup()
        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            let reader = outputPipe.fileHandleForReading
            guard let onLine else {
                output.append(reader.readDataToEndOfFile())
                group.leave()
                return
            }
            // Whole lines as they arrive; what follows the last newline waits
            // for the rest of its line.
            var pending = Data()
            while true {
                let chunk = reader.availableData
                if chunk.isEmpty { break }
                pending.append(chunk)
                while let newline = pending.firstIndex(of: 0x0A) {
                    let line = pending.subdata(in: pending.startIndex..<newline)
                    pending.removeSubrange(pending.startIndex...newline)
                    if !line.isEmpty { onLine(line) }
                }
            }
            if !pending.isEmpty { onLine(pending) }
            group.leave()
        }
        group.enter()
        DispatchQueue.global(qos: .userInitiated).async {
            errorOutput.append(errorPipe.fileHandleForReading.readDataToEndOfFile())
            group.leave()
        }
        if let stdin, let inputPipe {
            group.enter()
            DispatchQueue.global(qos: .userInitiated).async {
                let writer = inputPipe.fileHandleForWriting
                writer.write(stdin)
                try? writer.close()
                group.leave()
            }
        }

        if timeout > 0 {
            DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + timeout) {
                if flags.beginTimeout() {
                    handle.terminate()
                }
            }
        }

        exited.wait()
        flags.finish()
        group.wait()

        let status = process.terminationStatus
        if flags.isCancelled, status != 0 { throw RustBackendError.cancelled }
        if flags.didTimeOut, status != 0 { throw RustBackendError.timedOut(timeout) }

        guard status == 0 else {
            let message = String(data: errorOutput.value, encoding: .utf8) ?? ""
            throw RustBackendError.failed(code: status, message: message)
        }
        return output.value
    }

    // MARK: - JSON

    static func json<T: Decodable & Sendable>(
        _ type: T.Type,
        _ arguments: [String],
        stdin: Data? = nil,
        timeout: TimeInterval = defaultTimeout,
        binary: URL? = nil
    ) async throws -> T {
        let raw = try await data(arguments, stdin: stdin, timeout: timeout, binary: binary)
        do {
            return try makeDecoder().decode(T.self, from: raw)
        } catch {
            let preview = String(data: raw.prefix(400), encoding: .utf8) ?? ""
            throw RustBackendError.decode("\(error.localizedDescription) — \(preview)")
        }
    }

    static func makeDecoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let container = try decoder.singleValueContainer()
            let text = try container.decode(String.self)
            let plain = ISO8601DateFormatter()
            if let date = plain.date(from: text) { return date }
            plain.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
            if let date = plain.date(from: text) { return date }
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unrecognised date \(text)"
            )
        }
        return decoder
    }

    static func makeEncoder() -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }
}

// MARK: - Payloads

struct RustAppsPayload: Decodable, Sendable {
    let apps: [InstalledApp]
}

struct RustArtifactPayload: Decodable, Sendable {
    let title: String
    let artifacts: [Artifact]
}

struct RustLeftoverPayload: Decodable, Sendable {
    let appID: String
    let name: String
    let confidence: String
    let reasons: [String]
    let items: [Artifact]
    let vendorInstalled: Bool?
    let trashedApp: String?
}

struct RustPerformancePayload: Decodable, Sendable {
    let startupItems: [StartupItem]
    let localSnapshots: [String]
    let memory: MemoryStats?
}

struct RustUpdatesPayload: Decodable, Sendable {
    let updates: [String]
}

struct RustDuplicatesPayload: Decodable, Sendable {
    let duplicateGroups: [DuplicateGroup]
    let similarImageGroups: [SimilarImageGroup]
}

struct RustUninstallPayload: Decodable, Sendable {
    let result: RustArtifactPayload
}

struct RustFailurePayload: Decodable, Sendable {
    let path: String
    let reason: String
}

struct RustRemovePayload: Decodable, Sendable {
    let removed: Int
    let bytes: Int64
    let failures: [RustFailurePayload]
}

struct RustRemoveJunkRequest: Encodable, Sendable {
    let kind = "junk"
    let items: [JunkItem]
    let permanent: Bool
}

struct RustRemoveStartupRequest: Encodable, Sendable {
    let kind = "startup"
    let paths: [String]
}

struct RustRemoveArtifactRequest: Encodable, Sendable {
    let kind = "artifact"
    let items: [Artifact]
    let permanent: Bool
}

struct RustRemoveFilesRequest: Encodable, Sendable {
    let kind = "files"
    let paths: [String]
    let bytes: [String: Int64]
}

struct RustEmptyTrashRequest: Encodable, Sendable {
    let kind = "trash"
}

// MARK: - Feature calls

extension RustBackend {
    static func installedApps(binary: URL? = nil) async throws -> [InstalledApp] {
        try await json(RustAppsPayload.self, ["apps", "--json"], binary: binary).apps
    }

    static func leftoverGroups(binary: URL? = nil) async throws -> [LeftoverGroup] {
        let payload = try await json([RustLeftoverPayload].self, ["leftovers", "--json", "--detail"], binary: binary)
        return payload.map { group in
            let confidence: LeftoverGroup.Confidence
            switch group.confidence.lowercased() {
            case "high": confidence = .high
            case "medium": confidence = .medium
            default: confidence = .low
            }
            return LeftoverGroup(
                appID: group.appID,
                displayName: group.name,
                items: group.items,
                confidence: confidence,
                reasons: group.reasons,
                vendorInstalled: group.vendorInstalled ?? false,
                trashedApp: group.trashedApp
            )
        }
    }

    static func artifacts(
        _ arguments: [String],
        timeout: TimeInterval = scanTimeout,
        binary: URL? = nil
    ) async throws -> [Artifact] {
        try await json(RustArtifactPayload.self, arguments, timeout: timeout, binary: binary).artifacts
    }

    static func privacyArtifacts(binary: URL? = nil) async throws -> [Artifact] {
        try await artifacts(["privacy", "--json"], binary: binary)
    }

    static func mailAttachments(binary: URL? = nil) async throws -> [Artifact] {
        try await artifacts(["mail", "--json"], binary: binary)
    }

    static func diskImages(olderThanDays: Int, minBytes: Int64, binary: URL? = nil) async throws -> [Artifact] {
        try await artifacts([
            "diskimages",
            "--json",
            "--older-than", String(max(0, olderThanDays)),
            "--min-size", String(max(0, minBytes / 1_048_576)),
        ], binary: binary)
    }

    static func uninstallPlan(path: String, binary: URL? = nil) async throws -> [Artifact] {
        try await json(
            RustUninstallPayload.self,
            ["uninstall", path, "--json"],
            timeout: scanTimeout,
            binary: binary
        ).result.artifacts
    }

    static func permissions(binary: URL? = nil) async throws -> PermissionReport {
        try await json(PermissionReport.self, ["permissions", "--json"], binary: binary)
    }

    static func performance(binary: URL? = nil) async throws -> (startupItems: [StartupItem], localSnapshots: [String], memory: MemoryStats?) {
        let payload = try await json(RustPerformancePayload.self, ["performance", "--json"], binary: binary)
        return (payload.startupItems, payload.localSnapshots, payload.memory)
    }

    static func updates(binary: URL? = nil) async throws -> [String] {
        try await json(RustUpdatesPayload.self, ["updates", "--json"], timeout: 300, binary: binary).updates
    }

    static func cloud(binary: URL? = nil) async throws -> CloudScan {
        try await json(CloudScan.self, ["cloud", "--json"], timeout: scanTimeout, binary: binary)
    }

    static func photos(includeSimilar: Bool, binary: URL? = nil) async throws -> PhotosDuplicateReport {
        var arguments = ["photos", "--json"]
        if includeSimilar { arguments.append("--similar") }
        return try await json(PhotosDuplicateReport.self, arguments, timeout: scanTimeout, binary: binary)
    }

    static func documentVersions(binary: URL? = nil) async throws -> DocumentVersionsReport {
        try await json(DocumentVersionsReport.self, ["documentversions", "--json"], timeout: scanTimeout, binary: binary)
    }

    static func protectedStores(binary: URL? = nil) async throws -> ProtectedStoreReport {
        try await json(ProtectedStoreReport.self, ["system", "--json"], timeout: scanTimeout, binary: binary)
    }

    static func mailTrash(includeJunk: Bool, binary: URL? = nil) async throws -> MailTrashReport {
        var arguments = ["mail", "--trash", "--json"]
        if includeJunk { arguments.append("--include-junk") }
        return try await json(MailTrashReport.self, arguments, timeout: scanTimeout, binary: binary)
    }

    static func deep(includeSimilar: Bool, binary: URL? = nil) async throws -> DeepReport {
        var arguments = ["deep", "--no-permissions", "--json"]
        if includeSimilar { arguments.append("--similar") }
        return try await json(DeepReport.self, arguments, timeout: 3_600, binary: binary)
    }

    static func duplicates(paths: [String], minBytes: Int64, binary: URL? = nil) async throws -> [DuplicateGroup] {
        var arguments = ["duplicates", "--json", "--min-size", String(max(0, minBytes / 1_048_576))]
        for path in paths {
            arguments.append("--path")
            arguments.append(path)
        }
        return try await json(RustDuplicatesPayload.self, arguments, timeout: scanTimeout, binary: binary).duplicateGroups
    }

    /// Images that look alike, in the given folders.
    static func similarImages(paths: [String], maxDistance: Int, binary: URL? = nil) async throws -> [SimilarImageGroup] {
        var arguments = ["duplicates", "--similar-images", "--json", "--max-distance", String(max(0, maxDistance))]
        for path in paths {
            arguments.append("--path")
            arguments.append(path)
        }
        return try await json(RustDuplicatesPayload.self, arguments, timeout: scanTimeout, binary: binary).similarImageGroups
    }

    /// Build folders of code projects that can be made again.
    static func projectArtifacts(recentDays: Int, minBytes: Int64, binary: URL? = nil) async throws -> [Artifact] {
        try await artifacts(
            ["purge", "--json", "--recent-days", String(max(0, recentDays)), "--min-size", String(max(0, minBytes / 1_048_576))],
            binary: binary
        )
    }

    static func removeJunk(_ items: [JunkItem], permanent: Bool, binary: URL? = nil) async throws -> RemovalSummary {
        let request = RustRemoveJunkRequest(items: items, permanent: permanent)
        let input = try makeEncoder().encode(request)
        let payload = try await json(
            RustRemovePayload.self,
            ["remove-items", "--apply", "--yes", "--json"],
            stdin: input,
            timeout: scanTimeout,
            binary: binary
        )
        return RemovalSummary(
            removed: payload.removed,
            bytes: payload.bytes,
            failures: payload.failures.map { ($0.path, $0.reason) }
        )
    }

    /// Moves files the user picked to the Trash. The engine resolves each
    /// path and refuses what lies outside the places files may be removed
    /// from; `bytes` gives the sizes already known.
    static func removeFiles(_ paths: [String], bytes: [String: Int64] = [:], binary: URL? = nil) async throws -> RemovalSummary {
        try await remove(try makeEncoder().encode(RustRemoveFilesRequest(paths: paths, bytes: bytes)), binary: binary)
    }

    /// Deletes what is in the user's Trash.
    static func emptyTrash(binary: URL? = nil) async throws -> RemovalSummary {
        try await remove(try makeEncoder().encode(RustEmptyTrashRequest()), binary: binary)
    }

    private static func remove(_ request: Data, binary: URL?) async throws -> RemovalSummary {
        let payload = try await json(
            RustRemovePayload.self,
            ["remove-items", "--apply", "--yes", "--json"],
            stdin: request,
            timeout: scanTimeout,
            binary: binary
        )
        return RemovalSummary(removed: payload.removed, bytes: payload.bytes, failures: payload.failures.map { ($0.path, $0.reason) })
    }

    static func removeArtifacts(_ artifacts: [Artifact], permanent: Bool, binary: URL? = nil) async throws -> RemovalSummary {
        let request = RustRemoveArtifactRequest(items: artifacts, permanent: permanent)
        let input = try makeEncoder().encode(request)
        let payload = try await json(
            RustRemovePayload.self,
            ["remove-items", "--apply", "--yes", "--json"],
            stdin: input,
            timeout: scanTimeout,
            binary: binary
        )
        return RemovalSummary(
            removed: payload.removed,
            bytes: payload.bytes,
            failures: payload.failures.map { ($0.path, $0.reason) }
        )
    }
}
