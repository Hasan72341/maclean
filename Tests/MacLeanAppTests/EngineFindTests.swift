import Foundation
import MacLeanCore
import XCTest

@testable import MacLeanApp

/// The Space searches (large files, archives, empty folders, kinds of file,
/// similar images, project build folders) run in the engine binary. These
/// drive the app's side of each against the real binary, in a home folder
/// made for the test.
final class EngineFindTests: XCTestCase {
    private var home: URL!
    private var realHome: String?

    override func setUpWithError() throws {
        try XCTSkipUnless(RustBackend.isAvailable(), "Rust backend is not built")
        home = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent("maclean-find-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: home, withIntermediateDirectories: true)
        realHome = ProcessInfo.processInfo.environment["HOME"]
        // The engine takes the home folder from this.
        setenv("HOME", home.path, 1)
    }

    override func tearDown() {
        if let realHome { setenv("HOME", realHome, 1) }
        if let home { try? FileManager.default.removeItem(at: home) }
    }

    @discardableResult
    private func write(_ relative: String, bytes: Int) throws -> URL {
        let url = home.appendingPathComponent(relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 5, count: bytes).write(to: url)
        return url
    }

    private func folder(_ relative: String) throws {
        try FileManager.default.createDirectory(at: home.appendingPathComponent(relative), withIntermediateDirectories: true)
    }

    /// Paths below the test home, as the engine names them, sorted.
    private func names(_ files: [RustBackend.FoundFile]) -> [String] {
        files.map { path in
            let text = path.path
            guard let range = text.range(of: home.lastPathComponent + "/") else { return text }
            return String(text[range.upperBound...])
        }.sorted()
    }

    private final class Heard: @unchecked Sendable {
        private let lock = NSLock()
        private var seen: [RustBackend.FindProgress] = []
        func add(_ progress: RustBackend.FindProgress) { lock.lock(); seen.append(progress); lock.unlock() }
        var all: [RustBackend.FindProgress] { lock.lock(); defer { lock.unlock() }; return seen }
    }

    // MARK: Searches

    func testLargeFilesAreFoundWithTheirDatesAndHiddenOnesAreLeftAlone() async throws {
        try write("Movies/film.mov", bytes: 400_000)
        try write("Movies/deep/clip.mov", bytes: 300_000)
        try write("Movies/small.txt", bytes: 2_000)
        try write(".cache/blob.bin", bytes: 400_000)
        try write("Library/Caches/blob.bin", bytes: 400_000)
        try write(".Trash/gone.bin", bytes: 400_000)
        try write("Apps/Thing.app/Contents/big.bin", bytes: 400_000)

        let heard = Heard()
        let outcome = try await RustBackend.find(mode: .large(minBytes: 100_000)) { heard.add($0) }
        XCTAssertEqual(names(outcome.files), ["Movies/deep/clip.mov", "Movies/film.mov"])
        XCTAssertFalse(outcome.cancelled)
        XCTAssertFalse(outcome.limited)
        XCTAssertEqual(outcome.progress.matched, 2)
        XCTAssertGreaterThanOrEqual(outcome.progress.scanned, 5)
        XCTAssertEqual(heard.all.last, outcome.progress, "the last report is the final count")

        let film = try XCTUnwrap(outcome.files.first { $0.path.hasSuffix("film.mov") })
        XCTAssertGreaterThanOrEqual(film.bytes, 400_000)
        XCTAssertFalse(film.isDirectory)
        for date in [film.modified, film.created, film.accessed, film.added] {
            XCTAssertLessThan(abs(try XCTUnwrap(date).timeIntervalSinceNow), 120)
        }
        let shown = SpaceFile(found: film)
        XCTAssertEqual(shown.kind, .video)
        XCTAssertEqual(shown.ageReference, film.added)

        // Asked about Library itself, it is read.
        let library = try await RustBackend.find(roots: [home.path + "/Library"], mode: .large(minBytes: 100_000))
        XCTAssertEqual(names(library.files), ["Library/Caches/blob.bin"])
    }

    func testArchivesAreFoundByExtensionAndAFolderAmongThemIsMeasured() async throws {
        try write("Downloads/a.ZIP", bytes: 5_000)
        try write("Downloads/b.dmg", bytes: 7_000)
        try write("Downloads/notes.txt", bytes: 7_000)
        try write("Downloads/Disk.sparseimage/band1", bytes: 40_000)
        try write("Downloads/Disk.sparseimage/band2", bytes: 40_000)

        let outcome = try await RustBackend.find(mode: .extensions(SpaceKind.archiveExtensions))
        XCTAssertEqual(names(outcome.files), ["Downloads/Disk.sparseimage", "Downloads/a.ZIP", "Downloads/b.dmg"])
        let image = try XCTUnwrap(outcome.files.first { $0.isDirectory })
        XCTAssertEqual(image.files, 2)
        XCTAssertGreaterThanOrEqual(image.bytes, 80_000)
    }

    func testEmptyFoldersAreFoundAndTheOnesAHomeIsMadeOfAreNot() async throws {
        try folder("Documents/old/empty")
        try write("Documents/old/finder/.DS_Store", bytes: 10)
        try write("Documents/old/dotfile/.keep", bytes: 10)
        try write("Documents/old/full/a.txt", bytes: 10)
        try folder("Movies")
        try folder("Library/Caches/empty")

        let outcome = try await RustBackend.find(mode: .empty)
        XCTAssertEqual(names(outcome.files), ["Documents/old/empty", "Documents/old/finder"])
        let byName = Dictionary(outcome.files.map { (($0.path as NSString).lastPathComponent, $0) }, uniquingKeysWith: { a, _ in a })
        XCTAssertEqual(byName["empty"]?.note, "Empty")
        XCTAssertEqual(byName["finder"]?.note, "Only Finder metadata")
        XCTAssertTrue(outcome.files.allSatisfy { $0.isDirectory && $0.bytes == 0 && $0.files == 0 })
    }

    func testFilesAreCountedByTheAppsKindsAndTheLargestOfEachAreListed() async throws {
        try write("Movies/a.mov", bytes: 300_000)
        try write("Movies/b.MP4", bytes: 200_000)
        try write("Movies/tiny.mov", bytes: 10)
        try write("Docs/a.pdf", bytes: 50_000)
        try write("Docs/code.swift", bytes: 50_000)
        try write("Docs/README", bytes: 20_000)

        let outcome = try await RustBackend.find(
            roots: [home.path],
            mode: .kinds(SpaceKind.extensionsByKind, other: SpaceKind.other.rawValue, keepBytes: 40_000, keep: 1)
        )
        XCTAssertTrue(outcome.files.isEmpty)
        let kinds = try XCTUnwrap(outcome.kinds)
        XCTAssertTrue(kinds.stats.keys.allSatisfy { SpaceKind(rawValue: $0) != nil }, "every kind the engine names is one the app shows")
        XCTAssertEqual(kinds.stats["video"]?.count, 3)
        XCTAssertEqual(kinds.stats["documents"]?.count, 1)
        XCTAssertEqual(kinds.stats["code"]?.count, 1)
        XCTAssertEqual(kinds.stats["other"]?.count, 1)
        XCTAssertEqual(kinds.extensions["mov"]?.count, 2)
        XCTAssertEqual(kinds.extensions["(none)"]?.count, 1)
        XCTAssertEqual(names(kinds.files["video"] ?? []), ["Movies/a.mov"], "only the largest is listed when one is kept")
        XCTAssertNil(kinds.files["other"], "below the size that is listed")
        XCTAssertEqual(outcome.progress.matched, 6)

        // Every extension the app knows is handed to the engine under its kind.
        XCTAssertEqual(SpaceKind.extensionsByKind.values.reduce(0) { $0 + $1.count }, SpaceKind.map.count)
        XCTAssertTrue(SpaceKind.extensionsByKind.allSatisfy { kind, extensions in extensions.allSatisfy { SpaceKind.map[$0]?.rawValue == kind } })
    }

    func testAStoppedSearchReturnsWhatItHadAndSaysItWasStopped() async throws {
        // Large enough that it is still running when it is stopped.
        let task = Task { try await RustBackend.find(roots: ["/System/Library"], mode: .large(minBytes: 1)) }
        try await Task.sleep(nanoseconds: 60_000_000)
        let began = Date()
        task.cancel()
        let outcome = try await task.value
        XCTAssertTrue(outcome.cancelled)
        XCTAssertLessThan(Date().timeIntervalSince(began), 3, "stopping ends the engine at once")
    }

    func testAnUnreadableAnswerIsAnErrorNotAnEmptyResult() async {
        do {
            _ = try await RustBackend.find(roots: [home.path], mode: .extensions([]))
            XCTFail("a search for no extensions is refused")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("--ext"), error.localizedDescription)
        }
    }

    // MARK: Similar images and project folders

    func testSimilarImagesAndProjectFoldersComeFromTheEngine() async throws {
        // No images: the answer is an empty list, read without error.
        try write("Pictures/notes.txt", bytes: 100)
        let similar = try await RustBackend.similarImages(paths: [home.path + "/Pictures"], maxDistance: 8)
        XCTAssertTrue(similar.isEmpty)

        // A Rust project's build folder beside its manifest.
        try write("Developer/app/Cargo.toml", bytes: 50)
        try write("Developer/app/target/debug/blob.bin", bytes: 3_000_000)
        let found = try await RustBackend.projectArtifacts(recentDays: 0, minBytes: 1_048_576)
        let target = try XCTUnwrap(found.first { $0.path.hasSuffix("/Developer/app/target") }, "\(found.map(\.path))")
        XCTAssertGreaterThanOrEqual(target.bytes, 3_000_000)
        XCTAssertTrue(target.isDirectory)

        // Below the size asked for, it is not listed.
        let none = try await RustBackend.projectArtifacts(recentDays: 0, minBytes: 50 * 1_048_576)
        XCTAssertFalse(none.contains { $0.path.hasSuffix("/Developer/app/target") })
    }

    // MARK: What may be removed

    func testTheAppAndTheEngineAgreeOnWhatMayBeRemoved() async throws {
        // The app's check uses the real home folder; so must the engine here.
        if let realHome { setenv("HOME", realHome, 1) }
        let user = SpaceSafety.home
        let paths = [
            user, "/", user + "/Movies", user + "/Library", user + "/.Trash", user + "/Library/Caches",
            user + "/Library/CloudStorage/SomeDrive", user + "/Library/Mobile Documents/com~apple~CloudDocs",
            "/Volumes/NoSuchVolume", "/System/Library/CoreServices", "/etc/hosts", "/Applications", "/Users/Shared",
            user + "/Downloads/maclean-no-such-file.bin", user + "/Library/Caches/maclean-no-such-folder/x",
            "/Applications/MacLean No Such.app", "/Volumes/NoSuchVolume/file.bin", "/Users/Shared/maclean-no-such-file",
        ]
        struct Request: Encodable { let kind = "files"; let paths: [String] }
        // No --apply: the engine only says what it would do.
        let payload = try await RustBackend.json(
            RustRemovePayload.self,
            ["remove-items", "--json"],
            stdin: try JSONEncoder().encode(Request(paths: paths))
        )
        let refused = Dictionary(
            payload.failures.filter { $0.reason.hasPrefix("refused: ") }.map { ($0.path, String($0.reason.dropFirst("refused: ".count))) },
            uniquingKeysWith: { a, _ in a }
        )
        for path in paths {
            XCTAssertEqual(refused[path], SpaceSafety.refusal(path), path)
        }
        XCTAssertEqual(payload.removed, 0, "none of these exist to be removed")
        XCTAssertEqual(refused.count, 13)
    }
}
