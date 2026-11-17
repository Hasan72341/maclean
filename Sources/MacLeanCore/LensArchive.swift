import CryptoKit
import Foundation




/// Saves Space Lens trees to disk so maps survive relaunches.
///
/// Layout: `MLNS` magic, a version byte, a UInt32 header length, a JSON
/// header (`LensArchive.Header`), then the tree depth-first in a compact
/// binary record per item. Paths are not stored; they are rebuilt from the
/// root path and each item's name.
///
/// This is the format the engine binary writes and reads (version 2). Maps
/// saved by earlier versions of the app (version 1) are still read.
public enum LensArchive {
    /// The limits the engine folded a map with. It brings a stored map up to
    /// date only when these are the ones it would use itself.
    public struct Options: Codable, Sendable, Equatable {
        public let keepFileBytes: Int64
        public let keepTopFiles: Int
        public let keepFolderBytes: Int64
        public let keepTopFolders: Int
        public let largestMinBytes: Int64
        public let largestCount: Int
        public let crossVolumes: Bool
    }

    /// The point in the file-system journal a scan started from. The engine's
    /// next scan of the same folder reads only what changed after it.
    public struct Journal: Codable, Sendable, Equatable {
        public let device: UInt64
        public let uuid: String
        public let eventId: UInt64
    }

    public struct Header: Codable, Sendable {
        public let root: String
        public let scanned: Date
        public let duration: TimeInterval
        public let bytes: Int64
        public let files: Int
        public let folders: Int
        public let volumeTotal: Int64?
        public let volumeAvailable: Int64?
        public let unreadableSamples: [String]
        public let largest: [LensFile]
        public let items: Int
        public let options: Options?
        public let journal: Journal?

        enum CodingKeys: String, CodingKey {
            case root, scanned, duration, bytes, files, folders, volumeTotal, volumeAvailable, unreadableSamples, largest, items, options, journal
        }

        init(root: String, scanned: Date, duration: TimeInterval, bytes: Int64, files: Int, folders: Int,
             volumeTotal: Int64?, volumeAvailable: Int64?, unreadableSamples: [String], largest: [LensFile],
             items: Int, options: Options?, journal: Journal?) {
            self.root = root; self.scanned = scanned; self.duration = duration; self.bytes = bytes
            self.files = files; self.folders = folders; self.volumeTotal = volumeTotal
            self.volumeAvailable = volumeAvailable; self.unreadableSamples = unreadableSamples
            self.largest = largest; self.items = items; self.options = options; self.journal = journal
        }

        public init(from decoder: Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            root = try values.decode(String.self, forKey: .root)
            scanned = Date(timeIntervalSinceReferenceDate: try values.decode(Double.self, forKey: .scanned))
            duration = try values.decode(TimeInterval.self, forKey: .duration)
            bytes = try values.decode(Int64.self, forKey: .bytes)
            files = try values.decode(Int.self, forKey: .files)
            folders = try values.decode(Int.self, forKey: .folders)
            volumeTotal = try values.decodeIfPresent(Int64.self, forKey: .volumeTotal)
            volumeAvailable = try values.decodeIfPresent(Int64.self, forKey: .volumeAvailable)
            unreadableSamples = try values.decode([String].self, forKey: .unreadableSamples)
            largest = try values.decode([StoredFile].self, forKey: .largest).map(\.file)
            items = try values.decode(Int.self, forKey: .items)
            options = try values.decodeIfPresent(Options.self, forKey: .options)
            journal = try values.decodeIfPresent(Journal.self, forKey: .journal)
        }

        public func encode(to encoder: Encoder) throws {
            var values = encoder.container(keyedBy: CodingKeys.self)
            try values.encode(root, forKey: .root)
            try values.encode(scanned.timeIntervalSinceReferenceDate, forKey: .scanned)
            try values.encode(duration, forKey: .duration)
            try values.encode(bytes, forKey: .bytes)
            try values.encode(files, forKey: .files)
            try values.encode(folders, forKey: .folders)
            try values.encodeIfPresent(volumeTotal, forKey: .volumeTotal)
            try values.encodeIfPresent(volumeAvailable, forKey: .volumeAvailable)
            try values.encode(unreadableSamples, forKey: .unreadableSamples)
            try values.encode(largest.map(StoredFile.init), forKey: .largest)
            try values.encode(items, forKey: .items)
            try values.encodeIfPresent(options, forKey: .options)
            try values.encodeIfPresent(journal, forKey: .journal)
        }
    }

    /// A large file as the header lists it. Its date is text, as the engine
    /// writes it; version 1 wrote a number.
    private struct StoredFile: Codable {
        let file: LensFile

        enum CodingKeys: String, CodingKey { case path, bytes, modified, kind }

        init(_ file: LensFile) { self.file = file }

        init(from decoder: Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            var modified: Date?
            if let seconds = try? values.decode(Double.self, forKey: .modified) {
                modified = Date(timeIntervalSinceReferenceDate: seconds)
            } else if let text = try? values.decode(String.self, forKey: .modified) {
                modified = LensArchive.date(text)
            }
            file = LensFile(path: try values.decode(String.self, forKey: .path), bytes: try values.decode(Int64.self, forKey: .bytes),
                            modified: modified, kind: LensKind(rawValue: try values.decode(Int.self, forKey: .kind)) ?? .other)
        }

        func encode(to encoder: Encoder) throws {
            var values = encoder.container(keyedBy: CodingKeys.self)
            try values.encode(file.path, forKey: .path)
            try values.encode(file.bytes, forKey: .bytes)
            try values.encodeIfPresent(file.modified.map(LensArchive.text), forKey: .modified)
            try values.encode(file.kind.rawValue, forKey: .kind)
        }
    }

    /// `2023-11-14T22:13:20Z`, the engine's date text.
    private static func text(_ date: Date) -> String { date.formatted(.iso8601) }
    private static func date(_ text: String) -> Date? { try? Date(text, strategy: .iso8601) }

    static let magic: [UInt8] = Array("MLNS".utf8)
    /// The version written, which is the engine's.
    static let version: UInt8 = 2
    static let readable: ClosedRange<UInt8> = 1...2

    public static var directory: URL {
        if let custom = ProcessInfo.processInfo.environment["MACLEAN_LENS_CACHE"] { return URL(fileURLWithPath: custom) }
        return FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Caches/MacLean/Lens")
    }

    public static func file(for root: String) -> URL {
        let digest = SHA256.hash(data: Data(root.utf8)).prefix(10).map { String(format: "%02x", $0) }.joined()
        return directory.appendingPathComponent("\(digest).mlens")
    }

    // MARK: Write

    @discardableResult
    public static func write(_ result: LensResult, scanned: Date = Date(), keep: Int = 8) -> URL? {
        let (data, url) = encode(result, scanned: scanned)
        guard let data else { return nil }
        return store(data, to: url, keep: keep)
    }

    /// Serialises a tree (call on the thread that owns the tree).
    ///
    /// `source` is the header the tree was read with. Its limits and journal
    /// point are written back, so a map the engine stored, edited here and
    /// stored again is still one its next scan can start from: that scan
    /// reads what changed after the journal point, edits included.
    public static func encode(_ result: LensResult, scanned: Date = Date(), source: Header? = nil) -> (Data?, URL) {
        var body = [UInt8]()
        body.reserveCapacity(1 << 20)
        var count = 0
        encode(result.root, into: &body, count: &count)
        let kept = source?.root == result.root.path ? source : nil
        let header = Header(root: result.root.path, scanned: scanned, duration: result.duration, bytes: result.root.bytes,
                            files: result.root.files, folders: result.root.folders, volumeTotal: result.volumeTotal,
                            volumeAvailable: result.volumeAvailable, unreadableSamples: result.unreadableSamples,
                            largest: result.largest, items: count, options: kept?.options, journal: kept?.journal)
        guard let json = try? JSONEncoder().encode(header) else { return (nil, file(for: result.root.path)) }
        var out = Data(magic)
        out.append(version)
        appendInt(&out, UInt32(json.count))
        out.append(json)
        out.append(contentsOf: body)
        return (out, file(for: result.root.path))
    }

    /// Writes encoded data (safe on any thread).
    @discardableResult
    public static func store(_ out: Data, to url: URL, keep: Int = 8) -> URL? {
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            try out.write(to: url, options: .atomic)
        } catch {
            return nil
        }
        prune(keep: keep)
        return url
    }

    private static func appendInt<T: FixedWidthInteger>(_ data: inout Data, _ value: T) {
        withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
    }

    private static func put<T: FixedWidthInteger>(_ buffer: inout [UInt8], _ value: T) {
        withUnsafeBytes(of: value.littleEndian) { buffer.append(contentsOf: $0) }
    }

    private static func encode(_ item: LensItem, into buffer: inout [UInt8], count: inout Int) {
        count += 1
        var flags: UInt8 = 0
        if item.isDirectory { flags |= 1 }
        if item.isPackage { flags |= 2 }
        if item.isAggregate { flags |= 4 }
        let hasKinds = !item.kindBytes.isEmpty
        if hasKinds { flags |= 8 }
        buffer.append(flags)
        buffer.append(UInt8(item.kind.rawValue))
        let name = Array(item.name.utf8.prefix(Int(UInt16.max)))
        put(&buffer, UInt16(name.count))
        buffer.append(contentsOf: name)
        put(&buffer, item.bytes)
        put(&buffer, UInt32(clamping: item.files))
        put(&buffer, UInt32(clamping: item.folders))
        if let seconds = item.modified?.timeIntervalSince1970, seconds.isFinite {
            let whole = seconds.rounded(.down)
            put(&buffer, Int64(whole))
            put(&buffer, UInt32(min(999_999_999, max(0, (seconds - whole) * 1_000_000_000))))
        } else {
            put(&buffer, Int64.min)
            put(&buffer, UInt32(0))
        }
        put(&buffer, UInt32(clamping: item.unreadable))
        put(&buffer, UInt32(clamping: item.aggregateCount))
        if hasKinds {
            // Which kinds have bytes, then only those.
            var mask: UInt8 = 0
            for kind in LensKind.allCases where kind.rawValue < item.kindBytes.count && item.kindBytes[kind.rawValue] != 0 {
                mask |= 1 << UInt8(kind.rawValue)
            }
            buffer.append(mask)
            for kind in LensKind.allCases where mask & (1 << UInt8(kind.rawValue)) != 0 { put(&buffer, item.kindBytes[kind.rawValue]) }
        }
        put(&buffer, UInt32(item.children.count))
        for child in item.children { encode(child, into: &buffer, count: &count) }
    }

    // MARK: Read

    public static func header(at url: URL) -> Header? {
        guard let handle = try? FileHandle(forReadingFrom: url) else { return nil }
        defer { try? handle.close() }
        guard let prefix = try? handle.read(upToCount: 9), prefix.count == 9,
              Array(prefix.prefix(4)) == magic, readable.contains(prefix[4]) else { return nil }
        let length = prefix.subdata(in: 5..<9).withUnsafeBytes { $0.loadUnaligned(as: UInt32.self).littleEndian }
        guard let json = try? handle.read(upToCount: Int(length)) else { return nil }
        return try? JSONDecoder().decode(Header.self, from: json)
    }

    /// Every saved map, newest first.
    public static func saved() -> [(url: URL, header: Header)] {
        let files = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)) ?? []
        return files.filter { $0.pathExtension == "mlens" }
            .compactMap { url in header(at: url).map { (url, $0) } }
            .sorted { $0.header.scanned > $1.header.scanned }
    }

    public static func read(_ url: URL) -> (header: Header, result: LensResult)? {
        guard let data = try? Data(contentsOf: url, options: .mappedIfSafe), data.count > 9,
              Array(data.prefix(4)) == magic, readable.contains(data[4]) else { return nil }
        let length = Int(data.subdata(in: 5..<9).withUnsafeBytes { $0.loadUnaligned(as: UInt32.self).littleEndian })
        guard data.count >= 9 + length, let header = try? JSONDecoder().decode(Header.self, from: data.subdata(in: 9..<(9 + length))) else { return nil }
        var reader = Reader(data: data, offset: 9 + length, version: data[4])
        guard let root = reader.item(path: header.root, isRoot: true) else { return nil }
        let result = LensResult(root: root, largest: header.largest, duration: header.duration,
                                unreadableSamples: header.unreadableSamples, cancelled: false,
                                volumeTotal: header.volumeTotal, volumeAvailable: header.volumeAvailable)
        return (header, result)
    }

    public static func delete(root: String) {
        try? FileManager.default.removeItem(at: file(for: root))
    }

    static func prune(keep: Int) {
        for stale in saved().dropFirst(keep) { try? FileManager.default.removeItem(at: stale.url) }
    }

    struct Reader {
        let data: Data
        var offset: Int
        var version: UInt8 = LensArchive.version

        mutating func take<T: FixedWidthInteger>(_: T.Type) -> T? {
            let size = MemoryLayout<T>.size
            guard offset + size <= data.count else { return nil }
            let value = data.withUnsafeBytes { $0.loadUnaligned(fromByteOffset: offset, as: T.self) }
            offset += size
            return T(littleEndian: value)
        }

        mutating func item(path: String?, parentPath: String = "", isRoot: Bool = false) -> LensItem? {
            guard let flags = take(UInt8.self), let kindRaw = take(UInt8.self), let nameLength = take(UInt16.self) else { return nil }
            guard offset + Int(nameLength) <= data.count else { return nil }
            let name = String(decoding: data[offset..<(offset + Int(nameLength))], as: UTF8.self)
            offset += Int(nameLength)
            guard let bytes = take(Int64.self), let files = take(UInt32.self), let folders = take(UInt32.self) else { return nil }
            let modified: Date?
            if version >= 2 {
                guard let seconds = take(Int64.self), let nanos = take(UInt32.self) else { return nil }
                modified = seconds == .min ? nil : Date(timeIntervalSince1970: Double(seconds) + Double(nanos) / 1_000_000_000)
            } else {
                guard let bits = take(UInt64.self) else { return nil }
                let seconds = Double(bitPattern: bits)
                modified = seconds.isNaN ? nil : Date(timeIntervalSince1970: seconds)
            }
            guard let unreadable = take(UInt32.self), let aggregate = take(UInt32.self) else { return nil }
            var kindBytes: [Int64] = []
            if flags & 8 != 0 {
                let mask: UInt8
                if version >= 2 { guard let stored = take(UInt8.self) else { return nil }; mask = stored } else { mask = .max }
                for kind in LensKind.allCases {
                    if mask & (1 << UInt8(kind.rawValue)) != 0 {
                        guard let value = take(Int64.self) else { return nil }
                        kindBytes.append(value)
                    } else {
                        kindBytes.append(0)
                    }
                }
            }
            guard let childCount = take(UInt32.self) else { return nil }
            let isAggregate = flags & 4 != 0
            let ownPath: String
            if let path { ownPath = path }
            else if isAggregate { ownPath = parentPath + "/\u{2026}smaller-items" }
            else { ownPath = parentPath == "/" ? "/" + name : parentPath + "/" + name }
            var children: [LensItem] = []
            children.reserveCapacity(Int(childCount))
            for _ in 0..<childCount {
                guard let child = item(path: nil, parentPath: ownPath) else { return nil }
                children.append(child)
            }
            return LensItem(path: ownPath, name: name, isDirectory: flags & 1 != 0, isPackage: flags & 2 != 0,
                            isAggregate: isAggregate, aggregateCount: Int(aggregate), kind: LensKind(rawValue: Int(kindRaw)) ?? .other,
                            bytes: bytes, files: Int(files), folders: Int(folders),
                            modified: modified,
                            children: children, kindBytes: kindBytes, unreadable: Int(unreadable))
        }
    }
}
