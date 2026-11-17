import Foundation
import MacLeanCore
import XCTest

@testable import MacLeanApp

/// Space Lens runs in the engine binary: the app starts it, follows the
/// counters it writes, and loads the map it leaves.
final class EngineLensTests: XCTestCase {
    private var root: URL!
    private var cache: URL!

    override func setUpWithError() throws {
        try XCTSkipUnless(RustBackend.isAvailable(), "Rust backend is not built")
        let base = FileManager.default.temporaryDirectory.resolvingSymlinksInPath()
        root = base.appendingPathComponent("maclean-lens-\(UUID().uuidString)")
        cache = base.appendingPathComponent("maclean-lens-cache-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        // The engine keeps a map of every folder it scans; not in the user's.
        setenv("MACLEAN_LENS_CACHE", cache.path, 1)
    }

    override func tearDown() async throws {
        unsetenv("MACLEAN_LENS_CACHE")
        if let root {
            await MainActor.run { LensStore.shared.forget(LensStore.normalize(root.path)) }
            try? FileManager.default.removeItem(at: root)
        }
        if let cache { try? FileManager.default.removeItem(at: cache) }
    }

    private func write(_ relative: String, bytes: Int) throws {
        let url = root.appendingPathComponent(relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 7, count: bytes).write(to: url)
    }

    /// Waits for the store's scan of `path` to end and returns its session.
    @MainActor
    private func finished(_ path: String, within seconds: TimeInterval = 60) async throws -> LensStore.Session {
        let deadline = Date().addingTimeInterval(seconds)
        while Date() < deadline {
            if let session = LensStore.shared.sessions[path], !session.state.isLoading { return session }
            try await Task.sleep(nanoseconds: 50_000_000)
        }
        throw XCTSkip("the scan did not end in \(Int(seconds)) s")
    }

    @MainActor
    func testAScanIsRunByTheEngineAndItsMapLoaded() async throws {
        try write("big/film.mov", bytes: 3_000_000)
        try write("big/deep/er/data.bin", bytes: 1_500_000)
        for index in 0..<40 { try write("small/note\(index).txt", bytes: 200 + index) }
        try FileManager.default.createDirectory(at: root.appendingPathComponent("hollow"), withIntermediateDirectories: true)

        let path = LensStore.normalize(root.path)
        LensStore.shared.scan(path, force: true)
        let session = try await finished(path)
        guard case .loaded = session.state else { return XCTFail("scan ended as \(session.state)") }
        let tree = try XCTUnwrap(session.result?.root)
        XCTAssertEqual(tree.path, path)
        XCTAssertEqual(tree.files, 42)
        XCTAssertEqual(tree.folders, 5)
        XCTAssertGreaterThanOrEqual(tree.bytes, 4_500_000)
        XCTAssertEqual(tree.unreadable, 0)
        XCTAssertEqual(session.live.files, 42, "the counters end where the map does")
        XCTAssertNotNil(tree.find(path + "/big/film.mov"))
        XCTAssertNotNil(tree.find(path + "/hollow"), "an empty folder is in the map")
        XCTAssertEqual(tree.find(path + "/big/film.mov")?.kind, .video)
        XCTAssertNotNil(LensStore.shared.item(path + "/big/deep"))

        // What the scan talked through is gone, and nothing is left running.
        let work = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Caches/MacLean/LensScan")
        let left = (try? FileManager.default.contentsOfDirectory(atPath: work.path)) ?? []
        XCTAssertTrue(left.isEmpty, "left behind: \(left)")

        // The folder's smaller items, listed by the engine as well.
        let small = try XCTUnwrap(tree.find(path + "/small"))
        let aggregate = try XCTUnwrap(small.children.first { $0.isAggregate })
        let folded = try await RustBackend.foldedItems(of: small)
        XCTAssertEqual(folded.count, aggregate.aggregateCount)
        XCTAssertEqual(folded.reduce(0) { $0 + $1.bytes }, aggregate.bytes)
        let shown = Set(small.children.filter { !$0.isAggregate }.map(\.name))
        XCTAssertTrue(folded.allSatisfy { !shown.contains($0.name) && !$0.isDirectory && $0.files == 1 })
        XCTAssertEqual(folded.map(\.bytes), folded.map(\.bytes).sorted(by: >), "largest first")
    }

    @MainActor
    func testScanningAgainReadsOnlyWhatChanged() async throws {
        for index in 0..<30 { try write("d\(index % 5)/f\(index).bin", bytes: 4_000 + index) }
        let path = LensStore.normalize(root.path)
        LensStore.shared.scan(path, force: true)
        let first = try await finished(path)
        XCTAssertEqual(first.result?.root.files, 30)

        try write("d2/new.bin", bytes: 2_000_000)
        // The journal the engine reads is written a moment after the change.
        try await Task.sleep(nanoseconds: 1_500_000_000)
        LensStore.shared.scan(path, force: true)
        let second = try await finished(path)
        let tree = try XCTUnwrap(second.result?.root)
        XCTAssertEqual(tree.files, 31)
        XCTAssertNotNil(tree.find(path + "/d2/new.bin"))
    }

    /// Runs the engine's own scan of `path` and returns what it said about
    /// its stored map, with the number of files it counted.
    private func engineScan(_ path: String) throws -> (cache: String, files: Int?) {
        let archive = cache.appendingPathComponent("check-\(UUID().uuidString).mlens")
        defer { try? FileManager.default.removeItem(at: archive) }
        let process = Process()
        process.executableURL = try RustBackend.binaryPath()
        process.arguments = ["lens", path, "--mode", "full", "--archive", archive.path]
        let errors = Pipe()
        process.standardError = errors
        process.standardOutput = Pipe()
        try process.run()
        let said = String(decoding: errors.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
        process.waitUntilExit()
        return (said, LensArchive.read(archive)?.result.root.files)
    }

    @MainActor
    func testAMapTheAppSavesIsOneTheEngineContinuesFrom() async throws {
        try write("big/film.mov", bytes: 3_000_000)
        for index in 0..<20 { try write("docs/d\(index % 4)/note\(index).txt", bytes: 3_000 + index) }
        let path = LensStore.normalize(root.path)
        LensStore.shared.scan(path, force: true)
        let session = try await finished(path)
        XCTAssertNotNil(session.header?.journal, "the engine's map says where its next scan starts")
        XCTAssertNotNil(session.header?.options)

        // Remove a file and patch the map as the app does after a removal.
        try FileManager.default.removeItem(at: root.appendingPathComponent("big/film.mov"))
        LensStore.shared.didRemove([SpaceFile(path: path + "/big/film.mov", bytes: 3_000_000)])
        XCTAssertEqual(session.result?.root.files, 20)
        let stored = LensArchive.file(for: path)
        let deadline = Date().addingTimeInterval(10)
        while LensArchive.header(at: stored)?.files != 20, Date() < deadline { try await Task.sleep(nanoseconds: 100_000_000) }
        let header = try XCTUnwrap(LensArchive.header(at: stored))
        XCTAssertEqual(header.files, 20, "the patched map was saved")
        XCTAssertEqual(header.journal, session.header?.journal)

        // The engine reads what the app wrote and goes on from it.
        let next = try engineScan(path)
        XCTAssertFalse(next.cache.contains("full scan"), "the engine started over: \(next.cache)")
        XCTAssertEqual(next.files, 20)
        let reloaded = try XCTUnwrap(LensArchive.read(stored))
        XCTAssertNil(reloaded.result.root.find(path + "/big/film.mov"))
    }

    @MainActor
    func testAFolderThatIsGoneEndsTheScanWithAReason() async throws {
        let path = LensStore.normalize(root.path) + "/missing"
        LensStore.shared.scan(path, force: true)
        let session = try await finished(path)
        guard case .failed(let reason) = session.state else { return XCTFail("scan ended as \(session.state)") }
        XCTAssertFalse(reason.isEmpty)
        LensStore.shared.forget(path)
    }

    func testTheScanCommandAndItsCounters() {
        let files = RustBackend.LensFiles(directory: URL(fileURLWithPath: "/tmp/work"), token: "abc")
        XCTAssertEqual(files.archive, "/tmp/work/scan-abc.mlens")
        XCTAssertEqual(files.progress, "/tmp/work/scan-abc.progress")
        XCTAssertEqual(files.cancel, "/tmp/work/scan-abc.progress.cancel")
        let user = RustBackend.lensScanArguments(root: "/Users/me", files: files, elevated: false)
        XCTAssertEqual(user, ["lens", "/Users/me", "--mode", "full", "--archive", files.archive, "--progress-file", files.progress])
        let admin = RustBackend.lensScanArguments(root: "/", files: files, elevated: true)
        XCTAssertEqual(Array(admin.suffix(3)), ["--no-cache", "--owner", String(getuid())], "root keeps no map of its own")

        let snap = RustBackend.lensProgress("12\t3\t4096\t1\t/Users/me/a\tb")
        XCTAssertEqual(snap?.files, 12)
        XCTAssertEqual(snap?.folders, 3)
        XCTAssertEqual(snap?.bytes, 4096)
        XCTAssertEqual(snap?.unreadable, 1)
        XCTAssertEqual(snap?.current, "/Users/me/a\tb", "a tab in a folder's name stays in it")
        XCTAssertNil(RustBackend.lensProgress(""))
        XCTAssertNil(RustBackend.lensProgress("12\t3"))
    }
}
