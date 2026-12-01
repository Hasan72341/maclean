import Foundation
import MacLeanCore
import XCTest

@testable import MacLeanApp

/// Sets the app's removal mode (Settings → General) for one test and puts
/// back whatever was saved before. Nil leaves the key unset: the default.
final class RemovalModeOverride {
    private let previous: Any?

    init(_ value: String?) {
        previous = UserDefaults.standard.object(forKey: RemovalPreference.key)
        Self.write(value)
    }

    func restore() {
        Self.write(previous)
    }

    private static func write(_ value: Any?) {
        if let value {
            UserDefaults.standard.set(value, forKey: RemovalPreference.key)
        } else {
            UserDefaults.standard.removeObject(forKey: RemovalPreference.key)
        }
    }
}

final class RemovalPreferenceTests: XCTestCase {
    private var suiteName: String!
    private var defaults: UserDefaults!
    private var mode: RemovalModeOverride?
    private var folder: URL!

    override func setUpWithError() throws {
        suiteName = "maclean-removal-test-\(UUID().uuidString)"
        defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        folder = FileManager.default.temporaryDirectory.appendingPathComponent("maclean-removal-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
    }

    override func tearDown() {
        mode?.restore()
        mode = nil
        defaults.removePersistentDomain(forName: suiteName)
        try? FileManager.default.removeItem(at: folder)
    }

    private func script(_ body: String) throws -> URL {
        let url = folder.appendingPathComponent("fake-maclean-\(UUID().uuidString)")
        try body.write(to: url, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: url.path)
        return url
    }

    // MARK: The preference

    func testNothingSavedMeansDeletePermanently() {
        XCTAssertNil(defaults.string(forKey: RemovalPreference.key))
        XCTAssertTrue(RemovalPreference.permanent(in: defaults))
    }

    func testTrashIsTheOnlyValueThatKeepsItems() {
        defaults.set("trash", forKey: RemovalPreference.key)
        XCTAssertFalse(RemovalPreference.permanent(in: defaults))
        defaults.set("delete", forKey: RemovalPreference.key)
        XCTAssertTrue(RemovalPreference.permanent(in: defaults))
        defaults.set("something else", forKey: RemovalPreference.key)
        XCTAssertTrue(RemovalPreference.permanent(in: defaults), "anything but trash deletes, as the engine reads it")
    }

    func testSettingWritesTheStringsTheEngineReads() {
        RemovalPreference.set(permanent: false, in: defaults)
        XCTAssertEqual(defaults.string(forKey: RemovalPreference.key), "trash")
        RemovalPreference.set(permanent: true, in: defaults)
        XCTAssertEqual(defaults.string(forKey: RemovalPreference.key), "delete")
    }

    func testSwiftRemovalSettingSurvivesFirstLaunch() {
        defaults.set(false, forKey: "maclean.permanentDelete")
        RemovalPreference.initialize(in: defaults)
        XCTAssertEqual(defaults.string(forKey: RemovalPreference.key), "trash")

        defaults.set(true, forKey: "maclean.permanentDelete")
        RemovalPreference.initialize(in: defaults)
        XCTAssertFalse(RemovalPreference.permanent(in: defaults), "the new setting wins")
        defaults.removeObject(forKey: RemovalPreference.key)
        XCTAssertTrue(RemovalPreference.permanent(in: defaults))

        defaults.removeObject(forKey: "maclean.permanentDelete")
        defaults.set("0.4.0", forKey: "update.notified")
        XCTAssertFalse(RemovalPreference.permanent(in: defaults), "an untouched Swift profile used Trash")
    }

    func testTheStandardDefaultsDecideTheModeInForce() {
        mode = RemovalModeOverride(nil)
        XCTAssertTrue(RemovalPreference.permanent)
        XCTAssertEqual(RemovalPreference.engineValue, "delete")
        XCTAssertEqual(RemovalPreference.flag, "--permanent")
        mode?.restore()
        mode = RemovalModeOverride("trash")
        XCTAssertFalse(RemovalPreference.permanent)
        XCTAssertEqual(RemovalPreference.engineValue, "trash")
        XCTAssertEqual(RemovalPreference.flag, "--to-trash")
    }

    func testWordingTellsTheTruthForEachMode() {
        let delete = RemovalWording(permanent: true)
        let trash = RemovalWording(permanent: false)
        XCTAssertEqual(delete.actionTitle, "Delete")
        XCTAssertEqual(trash.actionTitle, "Move to Trash")
        XCTAssertEqual(delete.done, "deleted permanently")
        XCTAssertEqual(trash.done, "moved to the Trash")
        XCTAssertFalse(delete.sentence.contains("Trash"))
        XCTAssertFalse(delete.settingNote.contains("Trash"))
        XCTAssertTrue(trash.settingNote.contains("Trash"))
    }

    @MainActor
    func testSettingsStoreReadsAndWritesTheOneKey() {
        mode = RemovalModeOverride(nil)
        XCTAssertTrue(SettingsStore().permanentDelete, "delete is the default for everyone")
        mode?.restore()
        mode = RemovalModeOverride("trash")
        let store = SettingsStore()
        XCTAssertFalse(store.permanentDelete)
        store.setPermanentDelete(true)
        XCTAssertEqual(UserDefaults.standard.string(forKey: RemovalPreference.key), "delete")
        XCTAssertTrue(RemovalPreference.permanent, "saved before anyone redraws")
        store.setPermanentDelete(false)
        XCTAssertEqual(UserDefaults.standard.string(forKey: RemovalPreference.key), "trash")
        XCTAssertEqual(store.removal.actionTitle, "Move to Trash")
    }

    func testOldCleanupSettingsWithTheirOwnSwitchStillLoad() throws {
        let old = #"{"minSizeMB":5,"largeThresholdMB":800,"enabled":["system"],"includeCaution":false,"permanent":true}"#
        let settings = try JSONDecoder().decode(CleanupSettings.self, from: Data(old.utf8))
        XCTAssertEqual(settings.minSizeMB, 5)
        XCTAssertEqual(settings.largeThresholdMB, 800)
        XCTAssertFalse(settings.includeCaution)
        let saved = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(settings)) as? [String: Any])
        XCTAssertNil(saved["permanent"], "the scan options no longer keep a removal switch")
    }

    // MARK: What the engine is told

    func testTheSpawnEnvironmentCarriesTheMode() {
        let environment = RustBackend.spawnEnvironment(base: ["PATH": "/usr/bin", "MACLEAN_REMOVAL": "delete"], removal: "trash")
        XCTAssertEqual(environment["MACLEAN_REMOVAL"], "trash", "the app's choice wins over an inherited one")
        XCTAssertEqual(environment["NO_COLOR"], "1")
        XCTAssertEqual(environment["PATH"], "/usr/bin")

        mode = RemovalModeOverride(nil)
        XCTAssertEqual(RustBackend.spawnEnvironment()["MACLEAN_REMOVAL"], "delete")
        mode?.restore()
        mode = RemovalModeOverride("trash")
        XCTAssertEqual(RustBackend.spawnEnvironment()["MACLEAN_REMOVAL"], "trash")
    }

    func testEveryEngineRunGetsTheModeInItsEnvironment() async throws {
        let binary = try script("#!/bin/sh\nprintf '\"%s\"' \"$MACLEAN_REMOVAL\"\n")
        mode = RemovalModeOverride(nil)
        let unset = try await RustBackend.json(String.self, ["probe"], binary: binary)
        XCTAssertEqual(unset, "delete")
        mode?.restore()
        mode = RemovalModeOverride("trash")
        let trash = try await RustBackend.json(String.self, ["probe"], binary: binary)
        XCTAssertEqual(trash, "trash")
    }

    func testPickedFilesAndStartupItemsSayTheModeInTheRequest() async throws {
        let capture = folder.appendingPathComponent("input.json")
        let binary = try script(
            "#!/bin/sh\ncat > '\(capture.path)'\nprintf '{\"apply\":true,\"removed\":0,\"bytes\":0,\"failures\":[]}'\n"
        )
        func sent() throws -> [String: Any] {
            try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: capture)) as? [String: Any])
        }
        mode = RemovalModeOverride(nil)
        _ = try await RustBackend.removeFiles(["/tmp/x"], binary: binary)
        XCTAssertEqual(try sent()["permanent"] as? Bool, true)
        _ = try await RustBackend.removeStartupItems(["/tmp/x.plist"], binary: binary)
        XCTAssertEqual(try sent()["kind"] as? String, "startup")
        XCTAssertEqual(try sent()["permanent"] as? Bool, true)
        mode?.restore()
        mode = RemovalModeOverride("trash")
        _ = try await RustBackend.removeFiles(["/tmp/x"], binary: binary)
        XCTAssertEqual(try sent()["permanent"] as? Bool, false)
    }

    func testDuplicateRemovalSendsTheScannedGroupForRevalidation() async throws {
        let capture = folder.appendingPathComponent("duplicates.json")
        let binary = try script("#!/bin/sh\ncat > '\(capture.path)'\nprintf '{\"apply\":true,\"removed\":0,\"bytes\":0,\"failures\":[]}'\n")
        let group = DuplicateGroup(size: 3, hash: "abc123", paths: ["/tmp/one", "/tmp/two"])
        _ = try await RustBackend.removeDuplicates(["/tmp/two"], groups: [group], binary: binary)
        let request = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: capture)) as? [String: Any])
        XCTAssertEqual(request["kind"] as? String, "duplicates")
        XCTAssertEqual(request["paths"] as? [String], ["/tmp/two"])
        let groups = try XCTUnwrap(request["groups"] as? [[String: Any]])
        XCTAssertEqual(groups.first?["hash"] as? String, "abc123")
        XCTAssertEqual(groups.first?["paths"] as? [String], ["/tmp/one", "/tmp/two"])
    }

    // MARK: Commands run as administrator

    func testRootOwnedLeftoversAreDeletedOrTrashedAsSettingsSay() {
        let path = "/Library/LaunchDaemons/com.example.helper.plist"
        let delete = AppsAdmin.commands(for: [path], permanent: true)
        XCTAssertEqual(delete.count, 1)
        XCTAssertTrue(delete[0].hasSuffix("/bin/rm -rf -- '\(path)'"), delete[0])
        XCTAssertTrue(delete[0].hasPrefix("/bin/launchctl bootout system"))
        let trash = AppsAdmin.commands(for: [path], permanent: false)
        XCTAssertTrue(trash[0].contains("/bin/mv '\(path)' '"), trash[0])
        XCTAssertTrue(trash[0].contains("/.Trash/"))
        XCTAssertEqual(AppsAdmin.commands(for: ["/System/Library/x"], permanent: true), [], "only eligible paths")
    }

    func testSystemStartupJobsAreDeletedOrTrashedAsSettingsSay() {
        let path = "/Library/LaunchAgents/com.example.agent.plist"
        let delete = PerformanceStore.systemRemovalCommands([path], home: "/Users/someone", permanent: true)
        XCTAssertEqual(delete, ["/bin/launchctl bootout system '\(path)' 2>/dev/null; /bin/rm -f -- '\(path)'"])
        let trash = PerformanceStore.systemRemovalCommands([path], home: "/Users/someone", permanent: false, now: Date(timeIntervalSince1970: 100))
        XCTAssertEqual(trash, ["/bin/launchctl bootout system '\(path)' 2>/dev/null; /bin/mv -n '\(path)' '/Users/someone/.Trash/100-com.example.agent.plist'"])
    }
}
