import Foundation
import Testing
@testable import MacLeanCore

@Suite("Lens tree")
struct LensTreeTests {
    func makeRoot() throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lens-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        return root
    }

    func write(_ root: URL, _ relative: String, _ bytes: Int) throws {
        let url = root.appendingPathComponent(relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 1, count: bytes).write(to: url)
    }

    @Test func totalsKindsAndAggregation() throws {
        let root = try makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try write(root, "a/movie.mov", 2_000_000)
        try write(root, "a/b/c/deep.pdf", 1_000_000)
        for i in 0..<50 { try write(root, "tiny/\(i).txt", 100) }
        let result = LensScanner.scan(root: root)
        let tree = result.root
        #expect(tree.files == 52)
        #expect(tree.folders == 4) // a, a/b, a/b/c, tiny
        #expect(tree.kindBytes[LensKind.video.rawValue] >= 2_000_000)
        #expect(tree.kindBytes[LensKind.documents.rawValue] >= 1_000_000)
        let tiny = try #require(tree.find(tree.path + "/tiny"))
        let aggregate = try #require(tiny.children.first { $0.isAggregate })
        #expect(aggregate.aggregateCount == 50 - LensOptions().keepTopFiles)
        #expect(tiny.children.reduce(0) { $0 + $1.files } == 50)
        #expect(tree.find(tree.path + "/a/b/c/deep.pdf")?.lineage.count == 5)
    }

    @Test func hardLinksCountOnce() throws {
        let root = try makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try write(root, "one/data.bin", 3_000_000)
        try FileManager.default.createDirectory(at: root.appendingPathComponent("two"), withIntermediateDirectories: true)
        try FileManager.default.linkItem(at: root.appendingPathComponent("one/data.bin"), to: root.appendingPathComponent("two/data.bin"))
        let tree = LensScanner.scan(root: root).root
        #expect(tree.bytes < 4_000_000)
        #expect(tree.files == 2)
    }

    @Test func symlinksAreNotFollowed() throws {
        let root = try makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try write(root, "real/big.bin", 2_000_000)
        try FileManager.default.createSymbolicLink(at: root.appendingPathComponent("loop"), withDestinationURL: root)
        let tree = LensScanner.scan(root: root).root
        #expect(tree.bytes < 3_000_000)
    }

    @Test func removeUpdatesAncestors() throws {
        let root = try makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try write(root, "x/y/big.bin", 2_000_000)
        try write(root, "x/keep.bin", 1_000_000)
        let tree = LensScanner.scan(root: root).root
        let before = tree.bytes
        let big = try #require(tree.find(tree.path + "/x/y/big.bin"))
        big.remove()
        #expect(tree.find(tree.path + "/x/y/big.bin") == nil)
        #expect(tree.bytes == before - big.bytes)
        #expect(tree.files == 1)
        #expect(tree.find(tree.path + "/x")?.bytes == tree.bytes)
    }

    @Test func cancelStopsEarly() throws {
        let root = try makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        for i in 0..<20 { try write(root, "d\(i)/f.bin", 1000) }
        let progress = LensProgress()
        progress.cancel()
        let result = LensScanner.scan(root: root, progress: progress)
        #expect(result.cancelled)
        #expect(result.root.files == 0)
    }
}

@Suite("Lens archive and folded items")
struct LensArchiveTests {
    func tree() throws -> (URL, LensResult) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lensarc-\(UUID().uuidString)")
        for (path, size) in [("a/movie.mov", 2_000_000), ("a/b/doc.pdf", 900_000), ("pkg.app/Contents/x", 50_000)] {
            let url = root.appendingPathComponent(path)
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(repeating: 2, count: size).write(to: url)
        }
        for i in 0..<30 {
            let url = root.appendingPathComponent("many/f\(i).txt")
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try Data(repeating: 3, count: 100 + i).write(to: url)
        }
        return (root, LensScanner.scan(root: root))
    }

    @Test func roundTripPreservesTree() throws {
        let (root, result) = try tree()
        defer { try? FileManager.default.removeItem(at: root) }
        let (data, _) = LensArchive.encode(result)
        let file = root.appendingPathComponent("map.mlens")
        try #require(data).write(to: file)
        let loaded = try #require(LensArchive.read(file))
        let back = loaded.result.root
        #expect(back.path == result.root.path)
        #expect(back.bytes == result.root.bytes && back.files == result.root.files && back.folders == result.root.folders)
        #expect(back.kindBytes == result.root.kindBytes)
        #expect(back.find(result.root.path + "/a/b/doc.pdf")?.bytes == result.root.find(result.root.path + "/a/b/doc.pdf")?.bytes)
        #expect(back.find(result.root.path + "/pkg.app")?.isPackage == true)
        let many = try #require(back.find(back.path + "/many"))
        #expect(many.children.contains { $0.isAggregate && $0.parent === many })
        #expect(LensArchive.header(at: file)?.items == loaded.header.items)
    }

    @Test func readsMapsSavedByEarlierVersions() throws {
        // Version 1, as the app wrote maps before it used the engine's
        // format: every date a number, every kind's bytes written out.
        var body = [UInt8]()
        func put<T: FixedWidthInteger>(_ value: T) { withUnsafeBytes(of: value.littleEndian) { body.append(contentsOf: $0) } }
        func item(flags: UInt8, kind: UInt8, name: String, bytes: Int64, modified: Double, kinds: [Int64]?, children: UInt32) {
            body.append(flags); body.append(kind)
            put(UInt16(name.utf8.count)); body.append(contentsOf: Array(name.utf8))
            put(bytes); put(UInt32(1)); put(UInt32(0)); put(modified.bitPattern); put(UInt32(0)); put(UInt32(0))
            for value in kinds ?? [] { put(value) }
            put(children)
        }
        item(flags: 1 | 8, kind: 7, name: "old", bytes: 5_000, modified: .nan, kinds: [0, 5_000, 0, 0, 0, 0, 0, 0], children: 1)
        item(flags: 0, kind: 1, name: "clip.mov", bytes: 5_000, modified: 1_700_000_000.5, kinds: nil, children: 0)
        let header = #"{"root":"/tmp/old","scanned":700000000,"duration":1.5,"bytes":5000,"files":1,"folders":0,"unreadableSamples":[],"largest":[{"path":"/tmp/old/clip.mov","bytes":5000,"modified":721692800,"kind":1}],"items":2}"#
        var data = Data("MLNS".utf8)
        data.append(1)
        withUnsafeBytes(of: UInt32(header.utf8.count).littleEndian) { data.append(contentsOf: $0) }
        data.append(Data(header.utf8))
        data.append(contentsOf: body)
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("lens-v1-\(UUID().uuidString).mlens")
        defer { try? FileManager.default.removeItem(at: file) }
        try data.write(to: file)

        let loaded = try #require(LensArchive.read(file))
        #expect(loaded.header.scanned == Date(timeIntervalSinceReferenceDate: 700_000_000))
        #expect(loaded.header.options == nil && loaded.header.journal == nil)
        #expect(loaded.header.largest.first?.modified == Date(timeIntervalSinceReferenceDate: 721_692_800))
        #expect(loaded.result.root.kindBytes == [0, 5_000, 0, 0, 0, 0, 0, 0])
        #expect(loaded.result.root.modified == nil)
        let clip = try #require(loaded.result.root.find("/tmp/old/clip.mov"))
        #expect(clip.kind == .video && clip.bytes == 5_000)
        #expect(clip.modified == Date(timeIntervalSince1970: 1_700_000_000.5))
        #expect(LensArchive.header(at: file)?.items == 2)
    }

    @Test func aSavedMapKeepsWhatTheEngineContinuesFrom() throws {
        let (root, result) = try tree()
        defer { try? FileManager.default.removeItem(at: root) }
        // The header of a map the engine stored: the limits it folded with,
        // the journal point of its scan, and dates as text.
        let stored = """
        {"root":"\(result.root.path)","scanned":700000000.25,"duration":0.5,"bytes":1,"files":1,"folders":1,"unreadableSamples":[],
         "largest":[{"path":"\(result.root.path)/a/movie.mov","bytes":2000000,"modified":"2023-11-14T22:13:20Z","kind":1}],"items":1,
         "options":{"keepFileBytes":1048576,"keepTopFiles":12,"keepFolderBytes":1048576,"keepTopFolders":24,"largestMinBytes":52428800,"largestCount":300,"crossVolumes":false},
         "journal":{"device":16777234,"uuid":"0A1B2C3D-0000-4000-8000-00000000ABCD","eventId":18446744073709551000}}
        """
        let source = try JSONDecoder().decode(LensArchive.Header.self, from: Data(stored.utf8))
        #expect(source.largest.first?.modified == Date(timeIntervalSince1970: 1_700_000_000))
        #expect(source.journal?.eventId == 18_446_744_073_709_551_000)

        let file = root.appendingPathComponent("map.mlens")
        try #require(LensArchive.encode(result, source: source).0).write(to: file)
        let back = try #require(LensArchive.read(file)).header
        #expect(back.options == source.options && back.options?.keepTopFolders == 24)
        #expect(back.journal == source.journal)
        #expect(back.files == result.root.files, "the totals are the tree's, not the old header's")

        // Another folder's journal point says nothing about this tree.
        let other = try JSONDecoder().decode(LensArchive.Header.self, from: Data(stored.replacingOccurrences(of: "\"root\":\"\(result.root.path)\"", with: "\"root\":\"/elsewhere\"").utf8))
        try #require(LensArchive.encode(result, source: other).0).write(to: file)
        #expect(LensArchive.header(at: file)?.journal == nil)
    }

    @Test func datesAndKindsSurviveTheRoundTrip() throws {
        let (root, result) = try tree()
        defer { try? FileManager.default.removeItem(at: root) }
        let file = root.appendingPathComponent("map.mlens")
        try #require(LensArchive.encode(result).0).write(to: file)
        let back = try #require(LensArchive.read(file)).result
        func pairs(_ item: LensItem) -> [String] {
            ["\(item.path)|\(item.kindBytes)|\(item.modified.map { Int($0.timeIntervalSince1970 * 1_000) } ?? -1)"] + item.children.flatMap(pairs)
        }
        #expect(pairs(back.root) == pairs(result.root))
        #expect(back.largest.map(\.path) == result.largest.map(\.path))
    }

    @Test func foldedItemsListAndShrink() throws {
        let (root, result) = try tree()
        defer { try? FileManager.default.removeItem(at: root) }
        let many = try #require(result.root.find(result.root.path + "/many"))
        let aggregate = try #require(many.children.first { $0.isAggregate })
        let folded = LensScanner.foldedItems(of: many)
        #expect(folded.count == aggregate.aggregateCount)
        #expect(folded.reduce(0) { $0 + $1.files } == aggregate.files)
        let before = (result.root.bytes, result.root.files, aggregate.aggregateCount)
        let victim = try #require(folded.first)
        many.removeFolded(bytes: victim.bytes, files: 1, folders: 0, kind: victim.kind)
        #expect(result.root.bytes == before.0 - victim.bytes)
        #expect(result.root.files == before.1 - 1)
        #expect(aggregate.aggregateCount == before.2 - 1)
    }
}

@Suite("Scanner self-detection")
struct ScannerSelfDetectionTests {
    @Test func yaraRuleSourcesAreRecognised() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("yarself-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let rule = dir.appendingPathComponent("evil.yar")
        try "rule EvilOSX_1 {\n strings:\n  $a = \"EvilOSX\"\n condition:\n  $a\n}\n".write(to: rule, atomically: true, encoding: .utf8)
        let renamedBinary = dir.appendingPathComponent("payload.yar")
        try Data([0xCF, 0xFA, 0xED, 0xFE, 0, 0, 1, 0] + Array("rule x { condition: true }".utf8)).write(to: renamedBinary)
        let plain = dir.appendingPathComponent("notes.yar")
        try "EvilOSX was mentioned here".write(to: plain, atomically: true, encoding: .utf8)
        #expect(CorpusScanner.isYaraRuleFile(rule))
        #expect(!CorpusScanner.isYaraRuleFile(renamedBinary))
        #expect(!CorpusScanner.isYaraRuleFile(plain))
    }
}

@Suite("Administrator retry")
struct AdminRemovalTests {
    @Test func onlySafePathsQualify() throws {
        let home = NSHomeDirectory()
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("adm-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("leftover.plist")
        try Data("x".utf8).write(to: file)
        let link = dir.appendingPathComponent("link")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: file)

        #expect(AdminRemoval.verdict(path: file.path, reason: "Permission denied") == .elevate)
        #expect(AdminRemoval.verdict(path: dir.appendingPathComponent("missing").path, reason: "x") == .gone)
        #expect(AdminRemoval.verdict(path: link.path, reason: "x") == .refused("symbolic link"))
        #expect(AdminRemoval.verdict(path: "Safari (412)", reason: "x") == .notAPath)
        #expect(AdminRemoval.verdict(path: file.path, reason: "Foo is running — quit it first") == .refused("the app is running — quit it first"))
        #expect(AdminRemoval.verdict(path: "/System/Library/CoreServices", reason: "x") == .refused("protected by macOS"))
        #expect(AdminRemoval.verdict(path: "/usr/bin", reason: "x") == .refused("protected by macOS"))
        #expect(AdminRemoval.verdict(path: "/Library/Application Support", reason: "x") == .refused("a system folder"))
        #expect(AdminRemoval.verdict(path: "/Applications", reason: "x") == .refused("a system folder"))
        #expect(AdminRemoval.verdict(path: home, reason: "x") == .refused("a home folder"))
        #expect(AdminRemoval.verdict(path: home + "/Documents", reason: "x") == .refused("a protected folder in your home"))
        #expect(AdminRemoval.verdict(path: home + "/Library/Keychains", reason: "x") == .refused("protected personal data"))
    }

    @Test func removesEachItemAndReportsPerItem() throws {
        let base = FileManager.default.temporaryDirectory.appendingPathComponent("adm-run-\(UUID().uuidString)")
        let fakeHome = base.appendingPathComponent("home")
        try FileManager.default.createDirectory(at: fakeHome.appendingPathComponent(".Trash"), withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: base) }
        let a = base.appendingPathComponent("it's a leftover")   // quote in the name
        try FileManager.default.createDirectory(at: a.appendingPathComponent("inner"), withIntermediateDirectories: true)
        let b = base.appendingPathComponent("b.cache")
        try Data("x".utf8).write(to: b)
        let gone = base.appendingPathComponent("gone").path
        let outcome = AdminRemoval.run([a.path, b.path, gone], elevated: false, home: fakeHome.path)
        #expect(outcome.error == nil)
        #expect(Set(outcome.removed) == Set([a.path, b.path, gone]))
        #expect(!FileManager.default.fileExists(atPath: a.path))
        #expect(FileManager.default.fileExists(atPath: fakeHome.appendingPathComponent(".Trash/it's a leftover/inner").path))
    }

    @Test func parsesOsascriptOutput() {
        let parsed = AdminRemoval.parse("OK\t/a b\tmoved to Trash\rFAIL\t/c\tOperation not permitted\r")
        #expect(parsed.count == 2)
        #expect(parsed[1] == .init(path: "/c", ok: false, message: "Operation not permitted"))
    }
}
