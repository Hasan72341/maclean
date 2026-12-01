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
            return "The maclean engine is missing from the app. Reinstall MacLean."
        case .launch(let message):
            return "Could not start the maclean backend: \(message)"
        case .failed(let code, let message):
            // The binary names itself before what went wrong; here that is noise.
            var detail = message.trimmingCharacters(in: .whitespacesAndNewlines)
            if detail.hasPrefix("maclean: ") { detail.removeFirst("maclean: ".count) }
            // With --json the binary reports failures as {"code":…,"error":"…"}.
            if detail.hasPrefix("{"), let data = detail.data(using: .utf8),
               let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
               let error = object["error"] as? String, !error.isEmpty {
                detail = error
            }
            return detail.isEmpty ? "The maclean backend exited with status \(code)." : detail
        case .decode(let message):
            return "Could not read the maclean backend output: \(message)"
        case .timedOut(let seconds):
            return "The maclean backend did not finish within \(Int(seconds)) seconds."
        case .cancelled:
            return "Cancelled."
        }
    }

    /// What was wrong with a piece of the engine's output, in a few words:
    /// which field, and what it held. Foundation's own text for a decoding
    /// error names neither.
    static func describe(_ error: Error) -> String {
        guard let error = error as? DecodingError else { return error.localizedDescription }
        func place(_ context: DecodingError.Context) -> String {
            let path = context.codingPath.map { $0.intValue.map(String.init) ?? $0.stringValue }.joined(separator: ".")
            return path.isEmpty ? "" : path + ": "
        }
        switch error {
        case .keyNotFound(let key, let context): return "\(place(context))no \(key.stringValue)"
        case .valueNotFound(_, let context): return "\(place(context))empty"
        case .typeMismatch(_, let context), .dataCorrupted(let context): return place(context) + context.debugDescription
        @unknown default: return error.localizedDescription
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

    /// The engine process of one call, for ending it from another thread.
    private final class ProcessHandle: @unchecked Sendable {
        private let lock = NSLock()
        /// Zero before the process starts and once it has ended.
        private var pid: pid_t = 0

        func attach(_ pid: pid_t) {
            lock.lock()
            self.pid = pid
            lock.unlock()
        }

        /// Called once the process has ended and before it is collected:
        /// from then on its number may come to belong to another process.
        func detach() {
            lock.lock()
            pid = 0
            lock.unlock()
        }

        @discardableResult
        func terminate() -> Bool {
            lock.lock()
            defer { lock.unlock() }
            guard pid > 0 else { return false }
            return kill(pid, SIGTERM) == 0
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

    /// How many awaited calls run at once; the rest wait their turn. A call
    /// costs a process and three threads, and the engine itself uses every
    /// core it can.
    private static let turns = DispatchSemaphore(value: max(4, ProcessInfo.processInfo.activeProcessorCount))

    /// Runs `work` on a thread of its own and resumes when it is done. The
    /// engine is waited for there, not on a thread of the task pool: the pool
    /// has one thread per core, and a wait on each of them stops every other
    /// task in the app.
    private static func onOwnThread<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { continuation in
            start("maclean engine call") {
                turns.wait()
                let result = Result { try work() }
                turns.signal()
                continuation.resume(with: result)
            }
        }
    }

    private static func start(_ name: String, _ body: @escaping @Sendable () -> Void) {
        let thread = Thread(block: body)
        thread.name = name
        thread.qualityOfService = .userInitiated
        thread.start()
    }

    static func data(
        _ arguments: [String],
        stdin: Data? = nil,
        timeout: TimeInterval = defaultTimeout,
        binary override: URL? = nil,
        acceptedStatuses: Set<Int32> = [0]
    ) async throws -> Data {
        let binary = try override ?? binaryPath()
        let handle = ProcessHandle()
        let flags = RunFlags()

        return try await withTaskCancellationHandler {
            try await onOwnThread {
                try runSync(
                    binary: binary,
                    arguments: arguments,
                    stdin: stdin,
                    timeout: timeout,
                    handle: handle,
                    flags: flags,
                    acceptedStatuses: acceptedStatuses
                )
            }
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
            try await onOwnThread {
                try runSync(
                    binary: binary,
                    arguments: arguments,
                    stdin: stdin,
                    timeout: timeout,
                    handle: handle,
                    flags: flags,
                    onLine: onLine
                )
            }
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

    /// Both ends of a pipe, closed in a child process unless handed to it.
    private static func makePipe() throws -> (read: Int32, write: Int32) {
        var ends: [Int32] = [-1, -1]
        guard pipe(&ends) == 0 else { throw RustBackendError.launch(String(cString: strerror(errno))) }
        for end in ends { _ = fcntl(end, F_SETFD, FD_CLOEXEC) }
        return (ends[0], ends[1])
    }

    /// Starts the binary with the given ends as its input, output and error
    /// output, and nothing else of this process's open files.
    private static func spawn(binary: URL, arguments: [String], input: Int32?, output: Int32, errors: Int32) throws -> pid_t {
        var actions: posix_spawn_file_actions_t?
        posix_spawn_file_actions_init(&actions)
        defer { posix_spawn_file_actions_destroy(&actions) }
        if let input {
            posix_spawn_file_actions_adddup2(&actions, input, 0)
        } else {
            posix_spawn_file_actions_addopen(&actions, 0, "/dev/null", O_RDONLY, 0)
        }
        posix_spawn_file_actions_adddup2(&actions, output, 1)
        posix_spawn_file_actions_adddup2(&actions, errors, 2)

        var attributes: posix_spawnattr_t?
        posix_spawnattr_init(&attributes)
        defer { posix_spawnattr_destroy(&attributes) }
        // Signals as a new program expects them, whatever this app has set.
        var all = sigset_t()
        sigfillset(&all)
        var none = sigset_t()
        sigemptyset(&none)
        posix_spawnattr_setsigdefault(&attributes, &all)
        posix_spawnattr_setsigmask(&attributes, &none)
        posix_spawnattr_setflags(&attributes, Int16(POSIX_SPAWN_CLOEXEC_DEFAULT | POSIX_SPAWN_SETSIGDEF | POSIX_SPAWN_SETSIGMASK))
        posix_spawnattr_set_qos_class_np(&attributes, QOS_CLASS_USER_INITIATED)

        let environment = spawnEnvironment()
        let argv: [UnsafeMutablePointer<CChar>?] = ([binary.path] + arguments).map { strdup($0) } + [nil]
        let envp: [UnsafeMutablePointer<CChar>?] = environment.map { strdup("\($0.key)=\($0.value)") } + [nil]
        defer {
            for pointer in argv { free(pointer) }
            for pointer in envp { free(pointer) }
        }

        var pid: pid_t = 0
        let code = posix_spawn(&pid, binary.path, &actions, &attributes, argv, envp)
        guard code == 0 else { throw RustBackendError.launch(String(cString: strerror(code))) }
        return pid
    }

    /// The environment every engine run gets: this app's, without colour, and
    /// with the removal mode from Settings → General, so the engine never
    /// reads a stale choice from the preferences file.
    static func spawnEnvironment(
        base: [String: String] = ProcessInfo.processInfo.environment,
        removal: String = RemovalPreference.engineValue
    ) -> [String: String] {
        var environment = base
        environment["NO_COLOR"] = "1"
        environment[RemovalPreference.environmentKey] = removal
        return environment
    }

    /// Everything that can be read from `descriptor`, which is then closed.
    private static func readToEnd(_ descriptor: Int32) -> Data {
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 65_536)
        while true {
            let count = read(descriptor, &buffer, buffer.count)
            if count > 0 {
                data.append(buffer, count: count)
            } else if count == 0 || errno != EINTR {
                break
            }
        }
        close(descriptor)
        return data
    }

    /// Writes all of `data` to `descriptor`, or as much as the reader takes
    /// before it goes away, and closes it.
    private static func writeAll(_ data: Data, to descriptor: Int32) {
        // A reader that has gone is an error here, not the end of this app.
        _ = fcntl(descriptor, F_SETNOSIGPIPE, 1)
        data.withUnsafeBytes { (bytes: UnsafeRawBufferPointer) in
            var offset = 0
            while offset < bytes.count {
                let count = write(descriptor, bytes.baseAddress! + offset, bytes.count - offset)
                if count > 0 {
                    offset += count
                } else if errno != EINTR {
                    break
                }
            }
        }
        close(descriptor)
    }

    private static func now() -> UInt64 { clock_gettime_nsec_np(CLOCK_MONOTONIC) }

    /// Starts the binary, feeds it, collects what it writes and waits for it
    /// to end, on the calling thread and two threads started for the call.
    ///
    /// Nothing here is handed to a system queue or left to a run loop. A wait
    /// that turns the run loop lets the main thread begin a redraw inside a
    /// call that holds a lock the redraw then asks for. Work handed to a
    /// system queue may never be started while every thread of the task pool
    /// waits for an engine call: the engine then waits to be fed, and the
    /// tasks wait for the engine, for good.
    private static func runSync(
        binary: URL,
        arguments: [String],
        stdin: Data?,
        timeout: TimeInterval,
        handle: ProcessHandle,
        flags: RunFlags,
        onLine: (@Sendable (Data) -> Void)? = nil,
        acceptedStatuses: Set<Int32> = [0]
    ) throws -> Data {
        if flags.isCancelled { throw RustBackendError.cancelled }

        let outputPipe = try makePipe()
        var opened = [outputPipe.read, outputPipe.write]
        let errorPipe: (read: Int32, write: Int32)
        var inputPipe: (read: Int32, write: Int32)?
        let pid: pid_t
        do {
            errorPipe = try makePipe()
            opened += [errorPipe.read, errorPipe.write]
            if stdin != nil {
                let pipe = try makePipe()
                inputPipe = pipe
                opened += [pipe.read, pipe.write]
            }
            pid = try spawn(binary: binary, arguments: arguments, input: inputPipe?.read, output: outputPipe.write, errors: errorPipe.write)
        } catch {
            for descriptor in opened { close(descriptor) }
            throw error
        }
        // The process holds its own ends now.
        close(outputPipe.write)
        close(errorPipe.write)
        if let inputPipe { close(inputPipe.read) }

        handle.attach(pid)
        if flags.isCancelled { handle.terminate() }

        let errorOutput = DataBox()
        let helpers = DispatchGroup()
        helpers.enter()
        start("maclean engine errors") {
            errorOutput.append(readToEnd(errorPipe.read))
            helpers.leave()
        }
        if let stdin, let inputPipe {
            helpers.enter()
            start("maclean engine input") {
                writeAll(stdin, to: inputPipe.write)
                helpers.leave()
            }
        }

        // What the process writes, read here until it closes its output.
        var output = Data()
        var pending = Data()
        var buffer = [UInt8](repeating: 0, count: 65_536)
        var deadline: UInt64? = timeout > 0 ? now() + UInt64(timeout * 1_000_000_000) : nil
        while true {
            var wait: Int32 = -1
            if let limit = deadline {
                let current = now()
                if current >= limit {
                    if flags.beginTimeout() { handle.terminate() }
                    deadline = nil
                } else {
                    wait = Int32(min((limit - current) / 1_000_000 + 1, 60_000))
                }
            }
            var watched = pollfd(fd: outputPipe.read, events: Int16(POLLIN), revents: 0)
            let ready = poll(&watched, 1, wait)
            if ready == 0 { continue }
            if ready < 0 {
                if errno == EINTR { continue }
                break
            }
            let count = read(outputPipe.read, &buffer, buffer.count)
            if count < 0 {
                if errno == EINTR { continue }
                break
            }
            if count == 0 { break }
            guard let onLine else {
                output.append(buffer, count: count)
                continue
            }
            // Whole lines as they arrive; what follows the last newline waits
            // for the rest of its line.
            pending.append(buffer, count: count)
            while let newline = pending.firstIndex(of: 0x0A) {
                let line = pending.subdata(in: pending.startIndex..<newline)
                pending.removeSubrange(pending.startIndex...newline)
                if !line.isEmpty { onLine(line) }
            }
        }
        close(outputPipe.read)
        if let onLine, !pending.isEmpty { onLine(pending) }

        helpers.wait()

        // Wait for the end without collecting the process, so that it cannot
        // be signalled once its number is free to be given to another.
        var info = siginfo_t()
        while waitid(P_PID, id_t(pid), &info, WEXITED | WNOWAIT) == -1, errno == EINTR {}
        handle.detach()
        var raw: Int32 = 0
        while waitpid(pid, &raw, 0) == -1, errno == EINTR {}
        flags.finish()

        // The exit code, or the number of the signal that ended it.
        let signal = raw & 0x7f
        let status = signal == 0 ? (raw >> 8) & 0xff : signal
        if flags.isCancelled, status != 0 { throw RustBackendError.cancelled }
        if flags.didTimeOut, status != 0 { throw RustBackendError.timedOut(timeout) }

        guard acceptedStatuses.contains(status) else {
            let message = String(data: errorOutput.value, encoding: .utf8) ?? ""
            throw RustBackendError.failed(code: status, message: message)
        }
        return output
    }

    // MARK: - JSON

    static func json<T: Decodable & Sendable>(
        _ type: T.Type,
        _ arguments: [String],
        stdin: Data? = nil,
        timeout: TimeInterval = defaultTimeout,
        binary: URL? = nil,
        acceptedStatuses: Set<Int32> = [0]
    ) async throws -> T {
        let raw = try await data(arguments, stdin: stdin, timeout: timeout, binary: binary, acceptedStatuses: acceptedStatuses)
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

struct RustTrashMove: Codable, Sendable {
    let from: String
    let to: String
}

struct RustRemovePayload: Decodable, Sendable {
    let removed: Int
    let bytes: Int64
    let failures: [RustFailurePayload]
    let trashMoves: [RustTrashMove]?
}

struct RustRestoreRequest: Encodable, Sendable {
    let moves: [RustTrashMove]
}

struct RustRestorePayload: Decodable, Sendable {
    let restored: [String]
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
    var permanent = RemovalPreference.permanent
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
    var permanent = RemovalPreference.permanent
}

struct RustRemoveDuplicatesRequest: Encodable, Sendable {
    let kind = "duplicates"
    let paths: [String]
    let groups: [DuplicateGroup]
    var permanent = RemovalPreference.permanent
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
            failures: payload.failures.map { ($0.path, $0.reason) },
            trashMoves: payload.trashMoves?.map { ($0.from, $0.to) } ?? []
        )
    }

    /// Moves previously trashed items back to their original paths.
    static func restoreTrash(_ moves: [(from: String, to: String)], binary: URL? = nil) async throws -> RemovalSummary {
        let request = RustRestoreRequest(moves: moves.map { RustTrashMove(from: $0.from, to: $0.to) })
        let payload = try await json(
            RustRestorePayload.self,
            ["restore-items", "--apply", "--yes", "--json"],
            stdin: try makeEncoder().encode(request),
            timeout: scanTimeout,
            binary: binary
        )
        return RemovalSummary(
            removed: payload.restored.count,
            bytes: 0,
            failures: payload.failures.map { ($0.path, $0.reason) }
        )
    }
    /// path and refuses what lies outside the places files may be removed
    /// from; `bytes` gives the sizes already known.
    static func removeFiles(_ paths: [String], bytes: [String: Int64] = [:], binary: URL? = nil) async throws -> RemovalSummary {
        try await remove(try makeEncoder().encode(RustRemoveFilesRequest(paths: paths, bytes: bytes)), binary: binary)
    }

    static func removeDuplicates(_ paths: [String], groups: [DuplicateGroup], binary: URL? = nil) async throws -> RemovalSummary {
        try await remove(try makeEncoder().encode(RustRemoveDuplicatesRequest(paths: paths, groups: groups)), binary: binary)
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
        return RemovalSummary(
            removed: payload.removed,
            bytes: payload.bytes,
            failures: payload.failures.map { ($0.path, $0.reason) },
            trashMoves: payload.trashMoves?.map { ($0.from, $0.to) } ?? []
        )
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
            failures: payload.failures.map { ($0.path, $0.reason) },
            trashMoves: payload.trashMoves?.map { ($0.from, $0.to) } ?? []
        )
    }
}
