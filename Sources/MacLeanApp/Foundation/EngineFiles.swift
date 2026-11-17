import Foundation
import MacLeanCore

/// Sizes of files and folders, measured by the engine binary.
///
/// These wait for the binary on the calling thread, so they are for code that
/// is already off the main thread (inside `engine { }`). Measure many paths in
/// one call: each call starts one process.
enum EngineFiles {
    struct Entry: Decodable, Sendable {
        let path: String
        let exists: Bool
        let bytes: Int64
        let files: Int
        let isDirectory: Bool
        let modified: Date?
        let isSymbolicLink: Bool
        let device: UInt64?
        let inode: UInt64?

        var url: URL { URL(fileURLWithPath: path) }
        var name: String { (path as NSString).lastPathComponent }
        var size: SizeInfo {
            SizeInfo(bytes: bytes, files: files, isDirectory: isDirectory, modified: modified,
                     isSymbolicLink: isSymbolicLink, device: device, inode: inode)
        }

        static func missing(_ path: String) -> Entry {
            Entry(path: path, exists: false, bytes: 0, files: 0, isDirectory: false, modified: nil, isSymbolicLink: false, device: nil, inode: nil)
        }
    }

    /// A folder's entries, each measured.
    struct Folder: Decodable, Sendable {
        let path: String
        let readable: Bool
        /// How many entries the folder has; `entries` holds fewer when a limit was given.
        let count: Int
        let entries: [Entry]

        static func unread(_ path: String) -> Folder { Folder(path: path, readable: false, count: 0, entries: []) }
    }

    /// Each path's size, in the order given. A path that is not there, or an
    /// engine that could not be run, measures as nothing.
    static func measure(_ paths: [String]) -> [Entry] {
        guard !paths.isEmpty else { return [] }
        guard let input = try? JSONEncoder().encode(paths),
              let data = try? RustBackend.blocking(["measure"], stdin: input, timeout: RustBackend.scanTimeout),
              let entries = try? RustBackend.makeDecoder().decode([Entry].self, from: data), entries.count == paths.count
        else { return paths.map(Entry.missing) }
        return entries
    }

    static func measure(_ urls: [URL]) -> [SizeInfo] { measure(urls.map(\.path)).map(\.size) }
    static func measure(_ url: URL) -> SizeInfo { measure([url.path]).first?.size ?? .empty }
    static func measure(_ path: String) -> Entry { measure([path]).first ?? .missing(path) }

    /// The entries of each folder, each measured, at most `top` per folder.
    static func entries(of folders: [String], top: Int? = nil) -> [Folder] {
        guard !folders.isEmpty else { return [] }
        var arguments = ["measure", "--entries"]
        if let top { arguments += ["--top", String(top)] }
        guard let input = try? JSONEncoder().encode(folders),
              let data = try? RustBackend.blocking(arguments, stdin: input, timeout: RustBackend.scanTimeout),
              let listed = try? RustBackend.makeDecoder().decode([Folder].self, from: data), listed.count == folders.count
        else { return folders.map(Folder.unread) }
        return listed
    }

    static func entries(of folder: URL, top: Int? = nil) -> Folder {
        entries(of: [folder.path], top: top).first ?? .unread(folder.path)
    }
}
