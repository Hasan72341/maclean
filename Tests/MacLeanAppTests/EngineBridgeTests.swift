import Foundation
import MacLeanCore
import XCTest

@testable import MacLeanApp

/// The junk scan, the rule book, measuring and removal all run in the engine
/// binary. These drive the app's side of each against the real binary, in a
/// home folder and a rule book made for the test.
final class EngineBridgeTests: XCTestCase {
    private var home: URL!
    private var realHome: String?
    /// These check what lands in the test home's Trash, so they run in
    /// "Move to Trash" mode whatever the default is.
    private var removalMode: RemovalModeOverride?

    override func setUpWithError() throws {
        try XCTSkipUnless(RustBackend.isAvailable(), "Rust backend is not built")
        home = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent("maclean-engine-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: home.appendingPathComponent("Library/Caches"), withIntermediateDirectories: true)
        realHome = ProcessInfo.processInfo.environment["HOME"]
        // The engine takes the home folder and the rule book from these.
        setenv("HOME", home.path, 1)
        removalMode = RemovalModeOverride(RemovalPreference.trashValue)
        setenv("MACLEAN_RULES_FILE", home.appendingPathComponent("rules.json").path, 1)
        EngineRules.reload()
    }

    override func tearDown() {
        removalMode?.restore()
        removalMode = nil
        if let realHome { setenv("HOME", realHome, 1) }
        unsetenv("MACLEAN_RULES_FILE")
        EngineRules.reload()
        if let home { try? FileManager.default.removeItem(at: home) }
    }

    private func write(_ relative: String, bytes: Int) throws {
        let url = home.appendingPathComponent(relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data(repeating: 5, count: bytes).write(to: url)
    }

    private final class Heard: @unchecked Sendable {
        private let lock = NSLock()
        private var events: [ScanEvent] = []
        func add(_ event: ScanEvent) { lock.lock(); events.append(event); lock.unlock() }
        var all: [ScanEvent] { lock.lock(); defer { lock.unlock() }; return events }
    }

    private func draft(_ path: String, title: String = "Test caches") -> CustomRule {
        CustomRule(id: "custom-test0001", title: title, category: .system, relativePath: path, mode: .contents, risk: .safe, autoselect: true)
    }

    // MARK: Scan

    func testAScanReportsItsStepsAndEndsWithWhatItFound() async throws {
        try write("Library/Caches/com.example.tested/a/blob.bin", bytes: 300_000)
        try write("Library/Caches/com.example.tested/b.bin", bytes: 120_000)
        try write("Library/Caches/com.example.tested/tiny.txt", bytes: 10)

        let heard = Heard()
        let report = try await RustBackend.scan(minBytes: 50_000, draft: .custom(draft("Library/Caches/com.example.tested")), observer: { heard.add($0) })
        let root = home.path + "/Library/Caches/com.example.tested"
        XCTAssertEqual(Set(report.items.map(\.path)), [root + "/a", root + "/b.bin"])
        XCTAssertTrue(report.items.allSatisfy { $0.ruleID == "custom-test0001" && $0.ruleTitle == "Test caches" && $0.category == .system })
        XCTAssertGreaterThanOrEqual(report.items.first { $0.path == root + "/a" }?.bytes ?? 0, 300_000)

        var started = 0, found = 0, finished = 0, small = 0
        for event in heard.all {
            switch event {
            case .ruleStarted(let id, _, _, let roots): started += 1; XCTAssertEqual(id, "custom-test0001"); XCTAssertEqual(roots, 1)
            case .itemFound: found += 1
            case .ruleFinished(_, _, let items, _, _, _, _): finished += 1; XCTAssertEqual(items, 2)
            case .entrySkipped(_, let path, let reason):
                if case .belowMinimum = reason { small += 1; XCTAssertEqual(path, root + "/tiny.txt") }
            default: break
            }
        }
        XCTAssertEqual([started, found, finished, small], [1, 2, 1, 1])
    }

    func testARuleTheEngineWillNotTakeIsNotScanned() async {
        do {
            _ = try await RustBackend.scan(draft: .custom(draft("../../etc")))
            XCTFail("a rule outside the home folder was scanned")
        } catch {
            XCTAssertFalse(error.localizedDescription.hasPrefix("maclean:"), "the reason is given without the tool's name")
            XCTAssertFalse(error.localizedDescription.isEmpty)
        }
    }

    func testStoppingAScanKeepsWhatItHadFound() async throws {
        // A stand-in engine that finds two items and then never ends.
        func item(_ name: String) -> String {
            #"{"event":"itemFound","item":{"path":"/tmp/\#(name)","bytes":10,"files":1,"ruleID":"r","ruleTitle":"R","category":"system","risk":"safe","autoselect":true,"requiresRoot":false,"isDirectory":false}}"#
        }
        let script = home.appendingPathComponent("fake-engine")
        try "#!/bin/sh\necho '\(item("one"))'\necho '\(item("two"))'\nexec sleep 30\n".write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)

        let heard = Heard()
        let scan = Task { try await RustBackend.scan(observer: { heard.add($0) }, binary: script) }
        let deadline = Date().addingTimeInterval(10)
        while heard.all.count < 2, Date() < deadline { try await Task.sleep(nanoseconds: 20_000_000) }
        scan.cancel()
        let report = try await scan.value
        XCTAssertEqual(report.items.map(\.path), ["/tmp/one", "/tmp/two"])
        guard case .cancelled? = heard.all.last else { return XCTFail("the scan did not say it was stopped") }
    }

    func testScanLinesBecomeEvents() throws {
        func event(_ json: String) -> ScanEvent? {
            if case .event(let event)? = RustBackend.scanLine(Data(json.utf8)) { return event }
            return nil
        }
        guard case .rootEntered("r", "/p", 3)? = event(#"{"event":"rootEntered","ruleID":"r","path":"/p","entries":3}"#) else { return XCTFail("rootEntered") }
        guard case .entrySkipped("r", "/p", .belowMinimum(42))? = event(#"{"event":"entrySkipped","ruleID":"r","path":"/p","reason":"belowMinimum","minimum":42}"#) else { return XCTFail("belowMinimum") }
        guard case .entrySkipped(_, _, .claimed)? = event(#"{"event":"entrySkipped","ruleID":"r","path":"/p","reason":"claimed"}"#) else { return XCTFail("claimed") }
        guard case .ruleFinished("r", "T", 4, 9, 1_000, 12, 0.5)? = event(#"{"event":"ruleFinished","ruleID":"r","title":"T","items":4,"files":9,"bytes":1000,"examined":12,"seconds":0.5}"#) else { return XCTFail("ruleFinished") }
        guard case .ruleStarted("r", "T", .browser, 2)? = event(#"{"event":"ruleStarted","ruleID":"r","title":"T","category":"browser","roots":2}"#) else { return XCTFail("ruleStarted") }
        guard case .report(let items)? = RustBackend.scanLine(Data(#"{"event":"report","items":[],"totalBytes":0,"totalFiles":0}"#.utf8)) else { return XCTFail("report") }
        XCTAssertTrue(items.isEmpty)
        XCTAssertNil(RustBackend.scanLine(Data("not json".utf8)))
        XCTAssertNil(RustBackend.scanLine(Data(#"{"event":"somethingNew"}"#.utf8)), "a line this app does not know is passed over")

        XCTAssertEqual(RustBackend.scanArguments(categories: [.browser, .dev], minBytes: 5, largeBytes: 9, draft: false),
                       ["scan", "--events", "--min-bytes", "5", "--large-bytes", "9", "--category", "browser,dev"])
        XCTAssertEqual(RustBackend.scanArguments(categories: nil, minBytes: -1, largeBytes: 0, draft: true),
                       ["scan", "--events", "--min-bytes", "0", "--large-bytes", "1", "--rule-draft"])
    }

    // MARK: Rule book

    func testTheRuleBookIsReadAndChangedThroughTheEngine() async throws {
        await EngineRules.load()
        let book = home.appendingPathComponent("rules.json")
        XCTAssertEqual(EngineRules.bookURL.path, book.path)
        let shipped = EngineRules.resolved
        XCTAssertGreaterThan(shipped.count, 20)
        XCTAssertEqual(EngineRules.all.count, shipped.count, "every rule is on in a new book")
        XCTAssertEqual(EngineRules.catalog.bundled.map(\.id), shipped.map(\.id))
        XCTAssertNil(EngineRules.catalog.failure)
        let first = try XCTUnwrap(shipped.first { !$0.requiresRoot })

        try EngineRules.setEnabled(false, for: first.id)
        XCTAssertFalse(EngineRules.isEnabled(first.id))
        XCTAssertFalse(EngineRules.all.contains { $0.id == first.id })
        XCTAssertNotNil(EngineRules.rule(id: first.id), "a rule that is off is still a rule")
        XCTAssertTrue(FileManager.default.fileExists(atPath: book.path), "the change is in the book on disk")

        try EngineRules.setOverride(RuleOverride(title: "Renamed", risk: .caution), for: first.id)
        XCTAssertEqual(EngineRules.rule(id: first.id)?.title, "Renamed")
        XCTAssertEqual(EngineRules.rule(id: first.id)?.risk, .caution)
        XCTAssertEqual(EngineRules.rule(id: first.id)?.origin, .edited)
        XCTAssertEqual(EngineRules.bundled(id: first.id)?.title, first.title, "the rule as shipped is kept beside the edit")
        XCTAssertEqual(EngineRules.overrides[first.id]?.title, "Renamed")
        XCTAssertTrue(EngineRules.isEnabled(first.id), "saving edits without `enabled` switches the rule back on")

        try EngineRules.setOverride(nil, for: first.id)
        XCTAssertEqual(EngineRules.rule(id: first.id)?.title, first.title)

        let custom = draft("Library/Caches/com.example.mine", title: "Mine")
        guard case .success("Library/Caches/com.example.mine") = await EngineRules.validation(of: custom) else { return XCTFail("a good rule was refused") }
        try EngineRules.upsert(custom)
        XCTAssertTrue(EngineRules.isCustom(custom.id))
        XCTAssertEqual(EngineRules.rule(id: custom.id)?.origin, .custom)
        XCTAssertEqual(EngineRules.customRules.map(\.title), ["Mine"])
        if case .home(let path)? = EngineRules.rule(id: custom.id)?.location { XCTAssertEqual(path, "Library/Caches/com.example.mine") } else { XCTFail("location") }

        guard case .failure(let refusal) = await EngineRules.validation(of: draft("/etc")) else { return XCTFail("a rule outside the home folder was accepted") }
        XCTAssertTrue(refusal.localizedDescription.contains("outside your home folder"), refusal.localizedDescription)
        XCTAssertThrowsError(try EngineRules.upsert(draft("Library", title: "Whole library")))
        XCTAssertThrowsError(try EngineRules.setEnabled(false, for: "no-such-rule"))

        let exported = try EngineRules.exportData()
        try EngineRules.deleteCustom(id: custom.id)
        XCTAssertFalse(EngineRules.isCustom(custom.id))
        try EngineRules.importData(exported)
        XCTAssertTrue(EngineRules.isCustom(custom.id))
        try EngineRules.resetAll()
        XCTAssertTrue(EngineRules.customRules.isEmpty)
        XCTAssertEqual(EngineRules.all.count, shipped.count)
    }

    func testARuleInAShapeThisAppDoesNotKnowIsLeftOutOfTheBook() throws {
        func rule(_ id: String, location: String, category: String = "dev") -> String {
            #"{"id":"\#(id)","title":"\#(id)","category":"\#(category)","location":\#(location),"mode":{"kind":"contents"},"excludes":[],"risk":"safe","autoselect":true,"requiresRoot":false,"scanOnly":false,"origin":"bundled","enabled":true}"#
        }
        let rules = [
            rule("plain", location: #"{"kind":"home","path":"Library/Caches/x"}"#),
            rule("tool-uv", location: #"{"kind":"tool","path":"uv"}"#),
            rule("from-later", location: #"{"kind":"somethingNew","path":"x"}"#),
            rule("new-kind", location: #"{"kind":"home","path":"y"}"#, category: "notYetInvented"),
        ].joined(separator: ",")
        let book = try EngineRules.decode(Data(#"{"bookPath":"/b","rules":[\#(rules)],"bundled":[\#(rules)],"overrides":{},"custom":[]}"#.utf8))
        XCTAssertEqual(book.rules.map(\.id), ["plain", "tool-uv"])
        XCTAssertEqual(book.bundled.map(\.id), ["plain", "tool-uv"])
        XCTAssertEqual(book.enabled, ["plain", "tool-uv"])
        if case .tool("uv")? = book.rule(id: "tool-uv")?.location {} else { XCTFail("a tool's cleanup is a place a rule can name") }
        XCTAssertEqual(book.unread.count, 2)
        XCTAssertTrue(book.unread.contains { $0.contains("from-later") }, "\(book.unread)")
        XCTAssertTrue(book.unread.contains { $0.contains("new-kind") && $0.contains("category") }, "\(book.unread)")
        XCTAssertNil(book.failure)
    }

    func testEveryRuleTheEngineShipsIsOneThisAppCanShow() async {
        await EngineRules.load()
        XCTAssertNil(EngineRules.catalog.failure)
        XCTAssertEqual(EngineRules.catalog.unread, [])
        XCTAssertTrue(EngineRules.resolved.contains { if case .tool = $0.location { return true } else { return false } })
    }

    func testABookThatCouldNotBeReadIsNotAskedForAgainByEveryReader() async throws {
        // An engine that only counts how often it is started, and fails.
        let count = home.appendingPathComponent("starts")
        let engine = home.appendingPathComponent("failing-engine")
        try "#!/bin/sh\necho x >> '\(count.path)'\n/bin/sleep 0.25\necho 'no book today' >&2\nexit 3\n".write(to: engine, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: engine.path)
        setenv("MACLEAN_RUST_BIN", engine.path, 1)
        defer { unsetenv("MACLEAN_RUST_BIN"); EngineRules.reload() }
        EngineRules.reload()
        XCTAssertNil(EngineRules.catalog.failure, "the cache read returns before the slow engine answers")
        await EngineRules.load()

        for _ in 0 ..< 40 {
            XCTAssertEqual(EngineRules.failure, "no book today")
            XCTAssertTrue(EngineRules.all.isEmpty)
            XCTAssertNil(EngineRules.rule(id: "user-caches"))
        }
        let starts = try String(contentsOf: count, encoding: .utf8).split(separator: "\n").count
        XCTAssertEqual(starts, 1, "a screen that draws forty times must not start forty engines")

        // Asked for by hand, the engine is started again, and a book it then gives is kept.
        unsetenv("MACLEAN_RUST_BIN")
        EngineRules.reload()
        await EngineRules.load()
        XCTAssertNil(EngineRules.failure)
        XCTAssertGreaterThan(EngineRules.all.count, 20)
    }

    func testAScanReportKeepsTheItemsItCanRead() {
        let good = #"{"path":"/p/a","bytes":5,"files":1,"ruleID":"r","ruleTitle":"R","category":"dev","risk":"safe","autoselect":true,"requiresRoot":false,"isDirectory":false}"#
        let odd = #"{"path":"/p/b","bytes":5,"files":1,"ruleID":"r","ruleTitle":"R","category":"notYetInvented","risk":"safe","autoselect":true,"requiresRoot":false,"isDirectory":false}"#
        guard case .report(let items)? = RustBackend.scanLine(Data(#"{"event":"report","items":[\#(good),\#(odd)]}"#.utf8)) else { return XCTFail("report") }
        XCTAssertEqual(items.map(\.path), ["/p/a"])
    }

    func testWhereARuleLooksComesFromTheEngine() async throws {
        try write("Library/Caches/com.example.mine/x.bin", bytes: 100)
        try write("Library/Caches/com.example.mine/y.bin", bytes: 100)
        try EngineRules.upsert(draft("Library/Caches/com.example.mine", title: "Mine"))
        let roots = try await EngineRules.roots(of: ["custom-test0001", "no-such-rule"])
        XCTAssertEqual(roots.keys.sorted(), ["custom-test0001"])
        let root = try XCTUnwrap(roots["custom-test0001"]?.first)
        XCTAssertEqual(root.path, home.path + "/Library/Caches/com.example.mine")
        XCTAssertTrue(root.exists && root.readable)
        XCTAssertEqual(root.entries, 2)
    }

    // MARK: Files

    func testMeasuringGoesThroughTheEngine() throws {
        try write("data/one.bin", bytes: 40_000)
        try write("data/sub/two.bin", bytes: 90_000)
        let data = home.appendingPathComponent("data")
        let sizes = EngineFiles.measure([data.path, data.path + "/one.bin", data.path + "/missing"])
        XCTAssertEqual(sizes.map(\.exists), [true, true, false])
        XCTAssertEqual(sizes[0].files, 2)
        XCTAssertTrue(sizes[0].isDirectory)
        XCTAssertGreaterThanOrEqual(sizes[0].bytes, 130_000)
        XCTAssertGreaterThanOrEqual(sizes[1].bytes, 40_000)
        XCTAssertNotNil(sizes[1].modified)
        XCTAssertEqual(sizes[2].bytes, 0)
        XCTAssertEqual(EngineFiles.measure(data).files, 2)

        let listed = EngineFiles.entries(of: data)
        XCTAssertTrue(listed.readable)
        XCTAssertEqual(listed.entries.map(\.name), ["one.bin", "sub"])
        XCTAssertEqual(listed.entries.last?.files, 1)
        let limited = EngineFiles.entries(of: data, top: 1)
        XCTAssertEqual(limited.count, 2, "the folder's own count is not the limit")
        XCTAssertEqual(limited.entries.count, 1)
        XCTAssertFalse(EngineFiles.entries(of: data.appendingPathComponent("missing")).readable)
    }

    func testFilesOutsideTheUsersPlacesAreNotRemoved() async throws {
        // The engine's home is the test's own folder, so a file beside that
        // folder is outside every place it may remove from.
        let outside = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent("maclean-outside-\(UUID().uuidString).bin")
        try Data(repeating: 1, count: 1_000).write(to: outside)
        defer { try? FileManager.default.removeItem(at: outside) }
        let summary = try await RustBackend.removeFiles([outside.path, home.path, home.path + "/Library"])
        XCTAssertEqual(summary.removed, 0)
        XCTAssertEqual(summary.failures.map(\.0), [outside.path, home.path, home.path + "/Library"])
        XCTAssertTrue(FileManager.default.fileExists(atPath: outside.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: home.path + "/Library"))
    }

    func testAPickedFileGoesToTheTrashAndTheTrashIsEmptied() async throws {
        try write("Downloads/old.iso", bytes: 70_000)
        try write(".Trash/earlier.bin", bytes: 20_000)
        let file = home.path + "/Downloads/old.iso"
        let trashed = try await RustBackend.removeFiles([file], bytes: [file: 70_000])
        XCTAssertTrue(trashed.failures.isEmpty, "\(trashed.failures)")
        XCTAssertEqual(trashed.removed, 1)
        XCTAssertEqual(trashed.bytes, 70_000, "a size already known is the one reported")
        XCTAssertFalse(FileManager.default.fileExists(atPath: file))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: home.path + "/.Trash").sorted(), ["earlier.bin", "old.iso"])

        let emptied = try await RustBackend.emptyTrash()
        XCTAssertEqual(emptied.removed, 2)
        XCTAssertGreaterThanOrEqual(emptied.bytes, 90_000)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: home.path + "/.Trash"), [])
    }
}
