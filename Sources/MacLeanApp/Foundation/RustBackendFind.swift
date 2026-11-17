import Foundation

/// Finding files by what they are: the engine walks, and says what it finds
/// a line at a time while it goes.
extension RustBackend {
    /// Something the engine found.
    struct FoundFile: Decodable, Sendable, Equatable {
        let path: String
        let bytes: Int64
        let isDirectory: Bool
        let files: Int
        let modified: Date?
        let created: Date?
        let accessed: Date?
        let added: Date?
        let note: String?
    }

    struct KindStat: Decodable, Sendable, Equatable {
        let bytes: Int64
        let count: Int
    }

    /// The room files take by kind and by extension, with the largest files
    /// of each kind.
    struct KindReport: Decodable, Sendable {
        let stats: [String: KindStat]
        let extensions: [String: KindStat]
        let files: [String: [FoundFile]]
    }

    enum FindMode: Sendable {
        /// Files that take at least this much room.
        case large(minBytes: Int64)
        /// Files and folders with one of these extensions.
        case extensions(Set<String>)
        /// Folders that hold nothing and may be removed.
        case empty
        /// Every file, counted by kind; `kinds` names the extensions of each.
        case kinds([String: [String]], other: String, keepBytes: Int64, keep: Int)
    }

    struct FindProgress: Sendable, Equatable {
        var scanned = 0
        var matched = 0
        var current = ""
    }

    struct FindOutcome: Sendable {
        var files: [FoundFile] = []
        var kinds: KindReport?
        var progress = FindProgress()
        /// The walk ended at its limit with more left unread.
        var limited = false
        /// The walk was stopped; what is here is what it had found.
        var cancelled = false
    }

    private enum FindLine: Decodable {
        case progress(FindProgress)
        case found(FoundFile)
        case kinds(KindReport)
        case done(FindProgress, limited: Bool)

        private enum Key: String, CodingKey { case event, scanned, matched, current, file, report, limited }

        init(from decoder: Decoder) throws {
            let box = try decoder.container(keyedBy: Key.self)
            func progress() throws -> FindProgress {
                FindProgress(
                    scanned: try box.decode(Int.self, forKey: .scanned),
                    matched: try box.decode(Int.self, forKey: .matched),
                    current: try box.decodeIfPresent(String.self, forKey: .current) ?? ""
                )
            }
            switch try box.decode(String.self, forKey: .event) {
            case "progress": self = .progress(try progress())
            case "found": self = .found(try box.decode(FoundFile.self, forKey: .file))
            case "kinds": self = .kinds(try box.decode(KindReport.self, forKey: .report))
            case "done": self = .done(try progress(), limited: try box.decode(Bool.self, forKey: .limited))
            case let other:
                throw DecodingError.dataCorruptedError(forKey: .event, in: box, debugDescription: "unknown line \(other)")
            }
        }
    }

    private struct KindsInput: Encodable {
        let kinds: [String: [String]]
        let other: String
    }

    static func findArguments(roots: [String], mode: FindMode, includeLibrary: Bool) -> [String] {
        var arguments = ["find"] + roots
        switch mode {
        case .large(let minBytes):
            arguments += ["--mode", "large", "--min-bytes", String(minBytes)]
        case .extensions(let extensions):
            arguments += ["--mode", "extensions", "--ext", extensions.sorted().joined(separator: ",")]
        case .empty:
            arguments += ["--mode", "empty"]
        case .kinds(_, _, let keepBytes, let keep):
            arguments += ["--mode", "kinds", "--keep-bytes", String(keepBytes), "--keep", String(keep)]
        }
        if includeLibrary { arguments.append("--include-library") }
        return arguments
    }

    private final class FindState: @unchecked Sendable {
        private let lock = NSLock()
        private var outcome = FindOutcome()
        private var finished = false

        func take(_ line: FindLine) -> FindProgress? {
            lock.lock()
            defer { lock.unlock() }
            switch line {
            case .progress(let progress):
                outcome.progress = progress
                return progress
            case .found(let file):
                outcome.files.append(file)
                return nil
            case .kinds(let report):
                outcome.kinds = report
                return nil
            case .done(let progress, let limited):
                outcome.progress = progress
                outcome.limited = limited
                finished = true
                return progress
            }
        }

        var soFar: FindOutcome { lock.lock(); defer { lock.unlock() }; return outcome }
        var isFinished: Bool { lock.lock(); defer { lock.unlock() }; return finished }
    }

    /// Walks `roots` (the home folder when there are none) for `mode`.
    /// Cancelling the task ends the engine; what it had found is returned,
    /// marked as cancelled.
    static func find(
        roots: [String] = [],
        mode: FindMode,
        includeLibrary: Bool = false,
        progress: (@Sendable (FindProgress) -> Void)? = nil,
        binary: URL? = nil
    ) async throws -> FindOutcome {
        var stdin: Data?
        if case .kinds(let kinds, let other, _, _) = mode {
            stdin = try makeEncoder().encode(KindsInput(kinds: kinds, other: other))
        }
        let state = FindState()
        let decoder = makeDecoder()
        do {
            try await lines(findArguments(roots: roots, mode: mode, includeLibrary: includeLibrary), stdin: stdin, binary: binary) { line in
                guard let decoded = try? decoder.decode(FindLine.self, from: line) else { return }
                if let now = state.take(decoded) { progress?(now) }
            }
        } catch RustBackendError.cancelled {
            var outcome = state.soFar
            outcome.cancelled = true
            return outcome
        }
        guard state.isFinished else {
            throw RustBackendError.decode("the search ended without saying it was done")
        }
        return state.soFar
    }
}
