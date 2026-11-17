import Foundation
import MacLeanCore

/// Space Lens work, done by the engine binary: the app holds the map and
/// draws it, and never walks a folder itself.
extension RustBackend {
    /// The files a scan talks through: the map it writes, the counters it
    /// keeps up to date twice a second, and the file whose appearance stops
    /// it.
    struct LensFiles: Sendable {
        let archive: String
        let progress: String
        var cancel: String { progress + ".cancel" }

        init(directory: URL, token: String = String(UUID().uuidString.prefix(8))) {
            archive = directory.appendingPathComponent("scan-\(token).mlens").path
            progress = directory.appendingPathComponent("scan-\(token).progress").path
        }

        func remove() {
            for path in [archive, progress, cancel] { try? FileManager.default.removeItem(atPath: path) }
        }
    }

    /// A full scan of `root`, its map written to `files.archive`.
    ///
    /// A scan as the user starts from the engine's stored map and the
    /// file-system journal, so scanning the same folder again reads only what
    /// changed. A scan as root does not: its map would be stored under root's
    /// home, where no later scan as the user would find it.
    static func lensScanArguments(root: String, files: LensFiles, elevated: Bool) -> [String] {
        var arguments = ["lens", root, "--mode", "full", "--archive", files.archive, "--progress-file", files.progress]
        if elevated { arguments += ["--no-cache", "--owner", String(getuid())] }
        return arguments
    }

    /// The counters a running scan last wrote, or nil before it has written any.
    static func lensProgress(_ text: String) -> LensProgress.Snapshot? {
        let parts = text.split(separator: "\t", maxSplits: 4, omittingEmptySubsequences: false).map(String.init)
        guard parts.count == 5, let files = Int(parts[0]), let folders = Int(parts[1]),
              let bytes = Int64(parts[2]), let unreadable = Int(parts[3]) else { return nil }
        return LensProgress.Snapshot(files: files, folders: folders, bytes: bytes, unreadable: unreadable, current: parts[4])
    }

    /// What `folder`'s "smaller items" entry stands for: every entry the map
    /// does not show by name, each measured, largest first.
    static func foldedItems(of folder: LensItem, binary: URL? = nil) async throws -> [LensItem] {
        let kept = folder.children.filter { !$0.isAggregate }.map(\.name)
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("maclean-folded-\(UUID().uuidString).mlens")
        defer { try? FileManager.default.removeItem(at: file) }
        _ = try await data(
            ["lens", "--folded-of", folder.path, "--archive", file.path],
            stdin: try JSONEncoder().encode(kept),
            timeout: scanTimeout,
            binary: binary
        )
        guard let loaded = LensArchive.read(file) else {
            throw RustBackendError.decode("the engine's list of smaller items could not be read")
        }
        return loaded.result.root.children
    }
}
