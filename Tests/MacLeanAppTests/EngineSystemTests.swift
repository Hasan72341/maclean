import Foundation
import MacLeanCore
import XCTest

@testable import MacLeanApp

/// Apps, memory, permissions, startup items, thinning and the administrator
/// retry run in the engine binary. These drive the app's side of each against
/// the real binary, in a home folder made for the test.
final class EngineSystemTests: XCTestCase {
    private var home: URL!
    private var realHome: String?
    /// These check what lands in the test home's Trash, so they run in
    /// "Move to Trash" mode whatever the default is.
    private var removalMode: RemovalModeOverride?

    override func setUpWithError() throws {
        try XCTSkipUnless(RustBackend.isAvailable(), "Rust backend is not built")
        home = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent("maclean-system-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: home.appendingPathComponent(".Trash"), withIntermediateDirectories: true)
        realHome = ProcessInfo.processInfo.environment["HOME"]
        // The engine takes the home folder from this.
        setenv("HOME", home.path, 1)
        removalMode = RemovalModeOverride(RemovalPreference.trashValue)
    }

    override func tearDown() {
        removalMode?.restore()
        removalMode = nil
        if let realHome { setenv("HOME", realHome, 1) }
        if let home { try? FileManager.default.removeItem(at: home) }
    }

    @discardableResult
    private func write(_ relative: String, bytes: Int) throws -> URL {
        let url = home.appendingPathComponent(relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 7, count: bytes).write(to: url)
        return url
    }

    private func exists(_ relative: String) -> Bool {
        FileManager.default.fileExists(atPath: home.appendingPathComponent(relative).path)
    }

    /// An app bundle in the test home's Applications folder.
    private func makeApp(_ name: String, bundleID: String, version: String) throws -> URL {
        let app = home.appendingPathComponent("Applications/\(name).app")
        try FileManager.default.createDirectory(at: app.appendingPathComponent("Contents/MacOS"), withIntermediateDirectories: true)
        let info: [String: Any] = [
            "CFBundleIdentifier": bundleID,
            "CFBundleName": name,
            "CFBundleShortVersionString": version,
            "CFBundleExecutable": name.lowercased(),
            "CFBundlePackageType": "APPL",
        ]
        try PropertyListSerialization.data(fromPropertyList: info, format: .xml, options: 0)
            .write(to: app.appendingPathComponent("Contents/Info.plist"))
        return app
    }

    // MARK: Waiting for the engine

    /// The blocking worker must not reenter the main run loop while waiting.
    func testWaitingForTheEngineDoesNotLetTheMainRunLoopTurn() throws {
        XCTAssertTrue(Thread.isMainThread)
        var turned = false
        CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) { turned = true }

        let book = try RustBackend.blocking(["rules", "--json", "--detail"])
        XCTAssertFalse(book.isEmpty)
        XCTAssertFalse(turned, "the run loop turned while the engine was waited for")

        RunLoop.main.run(until: Date().addingTimeInterval(0.05))
        XCTAssertTrue(turned)
    }

    private final class Count: @unchecked Sendable {
        private let lock = NSLock()
        private var count = 0
        func add() { lock.lock(); count += 1; lock.unlock() }
        var value: Int { lock.lock(); defer { lock.unlock() }; return count }
    }

    /// More waits than the task pool has threads, each holding one for as long
    /// as the engine takes. What feeds the engine and collects its answer must
    /// not need a thread the system hands out, or none of them ever ends: the
    /// engine waits to be fed and the tasks wait for the engine.
    func testEveryTaskWaitingForTheEngineAtOnceGetsItsAnswer() throws {
        let input = try JSONEncoder().encode([home.path, home.path + "/.Trash"])
        for round in 1...6 {
            let count = ProcessInfo.processInfo.activeProcessorCount * 3
            let answered = Count()
            let all = expectation(description: "every call returned")
            all.expectedFulfillmentCount = count
            for _ in 0..<count {
                Task.detached(priority: .userInitiated) {
                    if let data = try? RustBackend.blocking(["measure"], stdin: input, timeout: 60), !data.isEmpty { answered.add() }
                    all.fulfill()
                }
            }
            wait(for: [all], timeout: 20)
            XCTAssertEqual(answered.value, count, "round \(round)")
            if answered.value != count { break }
        }
    }

    /// A call that is awaited does not hold a thread of the task pool while
    /// the engine works: other tasks run meanwhile.
    func testAwaitedEngineCallsLeaveTheTaskPoolFree() throws {
        let count = ProcessInfo.processInfo.activeProcessorCount * 2
        let started = Date()
        // Each walks a large folder: a second or more.
        let searches = (0..<count).map { _ in
            Task.detached(priority: .userInitiated) { try await RustBackend.find(roots: ["/System/Library"], mode: .large(minBytes: 1 << 40)) }
        }
        let small = expectation(description: "a small task ran")
        Thread.sleep(forTimeInterval: 0.15)
        let asked = Date()
        Task.detached(priority: .userInitiated) { small.fulfill() }
        wait(for: [small], timeout: 10)
        let waited = Date().timeIntervalSince(asked)

        let ended = expectation(description: "the searches ended")
        Task.detached {
            var finished = 0
            for search in searches where (try? await search.value) != nil { finished += 1 }
            XCTAssertEqual(finished, count)
            ended.fulfill()
        }
        wait(for: [ended], timeout: 120)
        let whole = Date().timeIntervalSince(started)
        // On a pool thread held by a search it would have waited for a search
        // to end. The machine is busy with the searches, so not "at once".
        XCTAssertGreaterThan(whole, 0.4, "the searches were long enough to tell")
        XCTAssertLessThan(waited, min(1, whole / 2), "the small task waited \(waited) s of the \(whole) s the searches took")
    }

    func testMoreThanAPipeHoldsGoesInAndComesOutWhole() async throws {
        // Far more than the 64 KB a pipe holds, each way.
        let paths = (0..<6_000).map { "\(home.path)/Library/Application Support/Some Application/file-\($0).bin" }
        let input = try JSONEncoder().encode(paths)
        XCTAssertGreaterThan(input.count, 400_000)

        let awaited = try await RustBackend.data(["measure"], stdin: input)
        XCTAssertGreaterThan(awaited.count, 400_000)
        struct Entry: Decodable { let path: String }
        XCTAssertEqual(try JSONDecoder().decode([Entry].self, from: awaited).map(\.path), paths)

        let waited = try RustBackend.blocking(["measure"], stdin: input)
        XCTAssertEqual(waited, awaited)
        XCTAssertEqual(EngineFiles.measure(paths).count, paths.count)
    }

    func testACallThatTakesTooLongIsEndedAndSaysSo() async throws {
        let began = Date()
        do {
            _ = try await RustBackend.data(["find", "/System/Library", "--mode", "large", "--min-bytes", "1"], timeout: 0.05)
            XCTFail("the search cannot end in a twentieth of a second")
        } catch RustBackendError.timedOut(let seconds) {
            XCTAssertEqual(seconds, 0.05)
        }
        XCTAssertLessThan(Date().timeIntervalSince(began), 3)

        // What cannot be started is an error, and leaves nothing open.
        let before = try FileManager.default.contentsOfDirectory(atPath: "/dev/fd").count
        for _ in 0..<50 {
            do {
                _ = try RustBackend.blocking(["version"], stdin: Data([1]), binary: URL(fileURLWithPath: "/no/such/engine"))
                XCTFail("there is no such program")
            } catch RustBackendError.launch(let message) {
                XCTAssertFalse(message.isEmpty)
            }
        }
        // A finished call leaves nothing open either.
        for _ in 0..<50 { _ = try RustBackend.blocking(["version"], stdin: Data([1])) }
        let after = try FileManager.default.contentsOfDirectory(atPath: "/dev/fd").count
        // A hundred calls: one file left open by each would show plainly.
        XCTAssertLessThan(after, before + 20, "open files before \(before), after \(after)")
    }

    /// Work that waits, handed to `engine`, waits on a thread of its own and
    /// not on one of the task pool's: other tasks of the app run meanwhile.
    func testWorkThatWaitsLeavesTheTaskPoolFree() async {
        let count = ProcessInfo.processInfo.activeProcessorCount * 2
        let ran = Count()
        let work = (0..<count).map { _ in
            Task {
                await engine {
                    Thread.sleep(forTimeInterval: 0.6)
                    ran.add()
                }
            }
        }
        try? await Task.sleep(nanoseconds: 100_000_000)
        let asked = Date()
        await Task.detached(priority: .userInitiated) {}.value
        let waited = Date().timeIntervalSince(asked)
        for task in work { await task.value }
        XCTAssertEqual(ran.value, count)
        XCTAssertLessThan(waited, 0.3, "a task of the pool waited \(waited) s behind work that only waits")

        // What the work returns or throws comes back to the caller.
        struct Refused: Error {}
        let answer = await engine(priority: .utility) { Thread.current.isMainThread ? -1 : 42 }
        XCTAssertEqual(answer, 42)
        do {
            _ = try await engine { () throws -> Int in throw Refused() }
            XCTFail("the error is the caller's to see")
        } catch {
            XCTAssertTrue(error is Refused)
        }
    }

    // MARK: Apps

    func testAppsComeWithTheirDetailsAndOneAppCanBeAskedFor() async throws {
        let app = try makeApp("Sample", bundleID: "xyz.nyora.sample", version: "3.2")
        try write("Applications/Sample.app/Contents/MacOS/sample", bytes: 60_000)

        let all = try await RustBackend.installedAppsWithLastUsed()
        let listed = try XCTUnwrap(all.first { $0.path == app.path }, "\(all.map(\.path))")
        XCTAssertEqual(listed.name, "Sample")
        XCTAssertEqual(listed.bundleID, "xyz.nyora.sample")
        XCTAssertEqual(listed.version, "3.2")
        XCTAssertGreaterThanOrEqual(listed.bytes, 60_000)

        let one = try XCTUnwrap(try RustBackend.installedApp(path: app.path))
        XCTAssertEqual(one.bundleID, "xyz.nyora.sample")
        XCTAssertEqual(one.bytes, listed.bytes)
        XCTAssertNil(try RustBackend.installedApp(path: home.path + "/Applications/Missing.app"))
        XCTAssertNil(try RustBackend.installedApp(path: home.path + "/Applications"), "a folder that is not an app")

        // What the screens show is built from the engine's answer.
        let shown = try XCTUnwrap(AppsScan.singleApp(path: app.path))
        XCTAssertEqual(shown.bundleID, "xyz.nyora.sample")
        XCTAssertEqual(shown.bytes, one.bytes)
        XCTAssertEqual(shown.executable, "sample")
        XCTAssertNil(AppsScan.singleApp(path: home.path + "/Applications/Missing.app"))

        let rows = AppsScan.apps(from: all)
        XCTAssertEqual(rows.count, all.count)
        let row = try XCTUnwrap(rows.first { $0.path == app.path })
        XCTAssertEqual(row.version, "3.2")
        // When it was last opened is the engine's answer, carried as it came.
        // (Spotlight answers with the file's own date for a folder it has not
        // indexed, such as this one, so there is a date here.)
        XCTAssertEqual(row.lastUsed, listed.lastUsed)
        if let opened = listed.lastUsed { XCTAssertLessThan(opened.timeIntervalSinceNow, 60) }
    }

    // MARK: Memory and permissions

    func testMemoryIsReadFromTheEngine() async throws {
        let answer = try await RustBackend.memory()
        let memory = try XCTUnwrap(answer)
        XCTAssertEqual(memory.totalBytes, ProcessInfo.processInfo.physicalMemory)
        XCTAssertGreaterThan(memory.freeBytes, 0)
        XCTAssertLessThan(memory.freeBytes, memory.totalBytes)
    }

    func testAskedNotToApplyAPermissionResetOnlyNamesItsCommand() async throws {
        let planned = try await RustBackend.resetPermission(service: "kTCCServiceCamera", client: "com.example.app", apply: false)
        XCTAssertFalse(planned.apply)
        XCTAssertNil(planned.status, "nothing was run")
        XCTAssertEqual(planned.command, "tccutil reset Camera com.example.app")
        // The screens name the service the same way.
        XCTAssertEqual(planned.command, "tccutil reset \(PrivacyTCC.toolName("kTCCServiceCamera")) com.example.app")
        XCTAssertEqual(PrivacyTCC.toolName("Camera"), "Camera")

        do {
            _ = try await RustBackend.resetPermission(service: "kTCCServiceCamera", client: "", apply: false)
            XCTFail("a reset for no app is refused")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("must not be empty"), error.localizedDescription)
        }
    }

    // MARK: Startup items

    func testInDeleteModeAPickedLaunchAgentIsDeletedNotTrashed() async throws {
        removalMode?.restore()
        removalMode = RemovalModeOverride(nil)
        let agent = try write("Library/LaunchAgents/com.example.gone.plist", bytes: 400)

        let summary = try await RustBackend.removeStartupItems([agent.path])
        XCTAssertEqual(summary.removed, 1, "\(summary.failures)")
        XCTAssertFalse(exists("Library/LaunchAgents/com.example.gone.plist"))
        XCTAssertFalse(exists(".Trash/com.example.gone.plist"), "deleted, not moved to the Trash")
    }

    func testAPickedLaunchAgentGoesToTheTrashAndAMissingOneIsReported() async throws {
        let agent = try write("Library/LaunchAgents/com.example.agent.plist", bytes: 400)
        let link = home.appendingPathComponent("Library/LaunchAgents/com.example.link.plist")
        let kept = try write("Documents/kept.plist", bytes: 400)
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: kept)
        let missing = home.path + "/Library/LaunchAgents/com.example.missing.plist"

        let summary = try await RustBackend.removeStartupItems([agent.path, link.path, missing])
        XCTAssertEqual(summary.removed, 1)
        XCTAssertFalse(exists("Library/LaunchAgents/com.example.agent.plist"))
        XCTAssertTrue(exists(".Trash/com.example.agent.plist"), "moved to the Trash, not deleted")
        XCTAssertTrue(exists("Documents/kept.plist"), "what a link points at is left alone")
        XCTAssertEqual(Set(summary.failures.map(\.path)), [link.path, missing])
        XCTAssertTrue(summary.failures.allSatisfy { $0.reason == "not found or not a regular file" }, "\(summary.failures)")
    }

    // MARK: Thinning

    func testAUniversalAppIsCutToOneArchitectureWithABackupKept() async throws {
        let app = try makeApp("Fat", bundleID: "xyz.nyora.fat", version: "1.0")
        let binary = app.appendingPathComponent("Contents/MacOS/fat")
        try FileManager.default.copyItem(atPath: "/usr/bin/true", toPath: binary.path)
        func archs() throws -> [String] { AppsScan.architectures(executable: binary.path) }
        let before = try archs()
        try XCTSkipUnless(before.contains("arm64e") && before.contains("x86_64"), "needs a universal system tool to copy: \(before)")
        let size = try XCTUnwrap(FileManager.default.attributesOfItem(atPath: binary.path)[.size] as? Int64)

        let loose = try write("Tools/loose", bytes: 100)
        let items = [
            UniversalBinaryItem(path: binary.path, name: "Fat", archs: ["x86_64", "arm64e"], bytes: size, estimatedSavings: size / 2, device: nil, inode: nil),
            UniversalBinaryItem(path: loose.path, name: "loose", archs: ["x86_64", "arm64e"], bytes: 100, estimatedSavings: 50, device: nil, inode: nil),
            UniversalBinaryItem(path: home.path + "/Applications/One.app/Contents/MacOS/one", name: "One", archs: ["arm64e"], bytes: 1, estimatedSavings: 0, device: nil, inode: nil),
        ]
        let result = try await RustBackend.thin(items, architecture: "arm64e")

        XCTAssertEqual(result.thinned.count, 1, "\(result.failed)")
        XCTAssertEqual(try archs(), ["arm64e"])
        let after = try XCTUnwrap(FileManager.default.attributesOfItem(atPath: binary.path)[.size] as? Int64)
        XCTAssertLessThan(after, size)
        XCTAssertEqual(result.failed.map(\.reason), ["not inside an app bundle"], "a loose file is refused; a one-architecture app is passed over")
        XCTAssertEqual((try Data(contentsOf: loose)).count, 100)

        // The untouched original is kept below the test home.
        let backup = try XCTUnwrap(result.backups.first)
        XCTAssertTrue(backup.contains("/Library/Application Support/MacLean/UniversalBackups/"), backup)
        XCTAssertTrue(backup.contains(home.lastPathComponent), backup)
        XCTAssertEqual(try XCTUnwrap(FileManager.default.attributesOfItem(atPath: backup)[.size] as? Int64), size)
    }

    // MARK: What a removal left behind

    func testTheEngineSaysWhatARetryAsAdministratorCouldHelp() async throws {
        let stuck = try write("Old Tool/data.bin", bytes: 10)
        try FileManager.default.createDirectory(at: home.appendingPathComponent("Documents"), withIntermediateDirectories: true)
        let failures: [(path: String, reason: String)] = [
            (stuck.path, "Permission denied"),
            (home.path + "/Documents", "Permission denied"),
            ("/usr/bin/true", "Operation not permitted"),
            (home.path + "/gone.bin", "Permission denied"),
            ("com.example.service", "could not be stopped"),
            (stuck.path + "x", "refused: a top-level home folder"),
        ]
        let assessed = try await RustBackend.rescueAssess(failures)
        XCTAssertEqual(assessed.map(\.path), failures.map(\.path))
        XCTAssertEqual(assessed.map(\.verdict), ["elevate", "refused", "refused", "gone", "notAPath", "refused"])
        XCTAssertEqual(assessed[1].why, "a protected folder in your home", "the test home is the home, however it is reached")
        XCTAssertEqual(assessed[2].why, "protected by macOS")
        XCTAssertEqual(assessed[2].hint?.hasPrefix("Protected by System Integrity Protection"), true)
        XCTAssertEqual(assessed[5].why, "refused by MacLean's safety rules")
        XCTAssertEqual(assessed[0].command, "sudo rm -rf '\(stuck.path)'")
        XCTAssertNil(assessed[0].hint)

        // The sheet offers the retry only for what it could help.
        let (shown, retried, commands) = await MainActor.run { () -> ([RemovalRescue.Item], [String], String) in
            let rescue = RemovalRescue()
            rescue.present(module: "Test", title: "Remove", assessed: assessed)
            return (rescue.items, rescue.elevatable.map(\.path), rescue.manualCommands)
        }
        XCTAssertEqual(shown.map(\.path), [stuck.path, home.path + "/Documents", "/usr/bin/true", stuck.path + "x"])
        XCTAssertEqual(retried, [stuck.path])
        XCTAssertEqual(commands, "sudo rm -rf '\(stuck.path)'", "commands are suggested only for what MacLean itself would retry")
        XCTAssertEqual(shown[2].verdict, .refused("protected by macOS"))
    }

    func testTheRetryRemovesOnlyWhatItWouldItselfOffer() async throws {
        let stuck = try write("Old Tool/data.bin", bytes: 10)
        try write("Documents/letter.txt", bytes: 10)
        let paths = [stuck.path, home.path + "/Documents", "/usr/bin/true", home.path + "/gone.bin", "not a path"]

        // No password prompt: the retry runs as this user.
        let outcome = try await RustBackend.rescueRun(paths, prompt: false)
        XCTAssertFalse(outcome.cancelled)
        XCTAssertNil(outcome.error)
        let byPath = Dictionary(outcome.results.map { ($0.path, $0) }, uniquingKeysWith: { a, _ in a })
        XCTAssertEqual(byPath.count, paths.count)
        XCTAssertEqual(byPath[stuck.path]?.ok, true)
        XCTAssertEqual(byPath[stuck.path]?.message, "moved to Trash")
        XCTAssertFalse(exists("Old Tool/data.bin"))
        XCTAssertTrue(exists(".Trash/data.bin"))

        XCTAssertEqual(byPath[home.path + "/Documents"]?.message, "refused: a protected folder in your home")
        XCTAssertTrue(exists("Documents/letter.txt"))
        XCTAssertEqual(byPath["/usr/bin/true"]?.message, "refused: protected by macOS")
        XCTAssertTrue(FileManager.default.fileExists(atPath: "/usr/bin/true"))
        XCTAssertEqual(byPath[home.path + "/gone.bin"]?.ok, true)
        XCTAssertEqual(byPath[home.path + "/gone.bin"]?.message, "already gone")
        XCTAssertEqual(byPath["not a path"]?.message, "not a file path")
        XCTAssertEqual(Set(outcome.removed), [stuck.path, home.path + "/gone.bin"])
    }
}
