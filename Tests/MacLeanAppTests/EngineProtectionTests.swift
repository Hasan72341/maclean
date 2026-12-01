import CryptoKit
import Foundation
import MacLeanCore
import XCTest

@testable import MacLeanApp

/// The protection scan, the bundled rules, the corpus, the quarantine and the
/// deep cleaners all run in the engine binary. These drive the app's side of
/// each against the real binary, in a home folder made for the test.
final class EngineProtectionTests: XCTestCase {
    private var home: URL!
    private var realHome: String?
    /// These check what lands in the test home's Trash, so they run in
    /// "Move to Trash" mode whatever the default is.
    private var removalMode: RemovalModeOverride?

    override func setUpWithError() throws {
        try XCTSkipUnless(RustBackend.isAvailable(), "Rust backend is not built")
        home = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent("maclean-protection-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: home.appendingPathComponent("Library/Caches"), withIntermediateDirectories: true)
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

    private func write(_ relative: String, _ data: Data) throws -> URL {
        let url = home.appendingPathComponent(relative)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try data.write(to: url)
        return url
    }

    private func exists(_ relative: String) -> Bool {
        FileManager.default.fileExists(atPath: home.appendingPathComponent(relative).path)
    }

    /// A corpus that knows one file by its hash and one folder by its path.
    private func makeCorpus(payload: Data, folder: String) throws -> String {
        let corpus = home.appendingPathComponent("corpus.sqlite").path
        let hash = SHA256.hash(data: payload).map { String(format: "%02x", $0) }.joined()
        let sql = """
        CREATE TABLE Metadata (Version TEXT PRIMARY KEY, IsDumpFull INTEGER, UpdateDate TEXT);
        CREATE TABLE Malware (ID INTEGER PRIMARY KEY, Name TEXT, Type TEXT, InfoLink TEXT);
        CREATE TABLE MalwareRuleHash (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Size INTEGER, Hash TEXT);
        CREATE TABLE MalwareRulePath (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Path TEXT, NameRegex TEXT, ContentsRegex TEXT);
        CREATE TABLE MalwareRuleLaunchAgent (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Regex TEXT, Contents TEXT);
        CREATE TABLE MalwareRuleSafariExtension (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Regex TEXT);
        CREATE TABLE MalwareRuleChromeExtension (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, ExtensionID TEXT, ContentsRegex TEXT);
        CREATE TABLE MalwareRuleHomepage (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Regex TEXT);
        CREATE TABLE MalwareRuleProfile (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, IdentifierRegex TEXT);
        CREATE TABLE MalwareRuleTeamID (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, TeamID TEXT, Info TEXT);
        CREATE TABLE MalwareRuleSectionHash (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER);
        CREATE TABLE MalwareRuleSectionHashData (SectionID INTEGER PRIMARY KEY, RuleID TEXT, Segment TEXT, Section TEXT, Size INTEGER, Hash TEXT);
        CREATE TABLE MalwareRuleYara (RuleID TEXT PRIMARY KEY, BaseVersion TEXT, MalwareID INTEGER, Category TEXT, YaraRule TEXT, YaraVersion TEXT);
        CREATE TABLE MalwareRuleYaraDependencies (Category TEXT, Dependency TEXT);
        CREATE TABLE ScanTargetPath (PathID TEXT PRIMARY KEY, PathPattern TEXT, RiskScore INTEGER, ScanDepthLimit INTEGER, EnumerationStrategy INTEGER, IsRootRequired INTEGER, BaseVersion TEXT, MinEngineFullVersion TEXT, MinEngineLiteVersion TEXT, MinSystemVersion TEXT, DetectionMethod INTEGER, Description TEXT);
        CREATE TABLE ScanExclusionPath (ID INTEGER PRIMARY KEY AUTOINCREMENT, ScanPathID TEXT, ExclusionPatterns TEXT, ExclusionDescription TEXT, BaseVersion TEXT);
        INSERT INTO Metadata VALUES ('test-1', 1, '2026-01-01');
        INSERT INTO Malware VALUES (1, 'TestMalware', 'trojan', 'https://example.invalid/test');
        INSERT INTO MalwareRuleHash VALUES ('H1', 'test', 1, \(payload.count), '\(hash)');
        INSERT INTO MalwareRulePath VALUES ('P1', 'test', 1, '\(folder)', '', '');
        INSERT INTO ScanTargetPath VALUES ('T1', '\(home.path)/Library', 70, 10, 0, 0, 'test', '', '', '', 15, 'test target');
        """
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/sqlite3")
        process.arguments = [corpus, sql]
        try process.run()
        process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0, "the test corpus could not be made")
        return corpus
    }

    // MARK: Profiles

    func testTheProfilesAndTheirDetectorsComeFromTheEngine() async throws {
        let plain = try await EngineProtection.profiles(paths: [])
        XCTAssertEqual(plain.detectors.count, 13)
        XCTAssertEqual(Set(plain.profiles.keys).intersection(ProtectionProfile.all.map(\.id)).count, ProtectionProfile.all.count,
                       "the engine knows every profile the app offers")
        let fast = try XCTUnwrap(plain.profiles["fast"])
        XCTAssertEqual(fast.scanMode, .fast)
        XCTAssertLessThan(fast.scanOption.names.count, 13)
        XCTAssertEqual(plain.profiles["protected"]?.scanOption.names, plain.detectors)
        XCTAssertTrue(fast.diskScanURLs.isEmpty)

        // Extra folders are scanned whatever the profile.
        let withFolders = try await EngineProtection.profiles(paths: ["/tmp/somewhere"])
        let extra = try XCTUnwrap(withFolders.profiles["fast"])
        XCTAssertEqual(extra.diskScanURLs, ["/tmp/somewhere"])
        XCTAssertTrue(extra.scanOption.contains(.diskURLs))
    }

    // MARK: Scan

    func testAScanFindsWhatTheCorpusKnowsAndTheReportIsRead() async throws {
        let payload = Data("not-really-malware".utf8)
        let bad = try write("Library/Caches/bad.bin", payload)
        let folder = home.appendingPathComponent("Library/EvilDir")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let corpus = try makeCorpus(payload: payload, folder: folder.path)

        let report = try await EngineProtection.scan(profile: "fast", paths: [], corpus: corpus, corpusYara: false, bundledRules: false)
        XCTAssertEqual(report.configuration.scanMode, .fast)
        XCTAssertEqual(report.corpus?.version, "test-1")
        XCTAssertEqual(report.corpus?.hashRules, 1)
        let malware = report.findings.filter { $0.kind.hasPrefix("malware") }
        XCTAssertEqual(Set(malware.map(\.kind)), ["malware-hash", "malware-path"])
        XCTAssertTrue(malware.allSatisfy { $0.severity == .high })
        XCTAssertTrue(malware.contains { $0.path.hasSuffix(bad.lastPathComponent) })
        XCTAssertTrue(malware.contains { $0.path.hasSuffix("/Library/EvilDir") })

        // Without the corpus the same files are nothing.
        let plain = try await EngineProtection.scan(profile: "fast", paths: [], corpus: nil, corpusYara: nil, bundledRules: true)
        XCTAssertNil(plain.corpus)
        XCTAssertFalse(plain.findings.contains { $0.kind.hasPrefix("malware") })
    }

    func testAScanWithAnUnknownProfileFailsWithTheEnginesReason() async {
        do {
            _ = try await EngineProtection.scan(profile: "no-such", paths: [], corpus: nil, corpusYara: nil, bundledRules: true)
            XCTFail("an unknown profile must not scan")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("unknown profile"), error.localizedDescription)
        }
    }

    // MARK: Rules and corpus

    func testTheBundledRuleFilesAreListedWithTheRulesTheyDefine() async throws {
        let bundled = try await EngineProtection.ruleFiles()
        let directory = try XCTUnwrap(bundled.directory)
        XCTAssertTrue(FileManager.default.fileExists(atPath: directory))
        XCTAssertFalse(directory.contains("/../"))
        XCTAssertFalse(bundled.files.isEmpty)
        XCTAssertTrue(bundled.files.allSatisfy { $0.path.hasPrefix(directory + "/") && $0.bytes > 0 && $0.allocated > 0 })
        XCTAssertGreaterThan(bundled.files.reduce(0) { $0 + $1.rules.count }, bundled.files.count)
        XCTAssertNotNil(bundled.files.first?.modified)
        XCTAssertTrue(bundled.binaries.contains { $0.name == "yara" && $0.bytes > 0 })
        let resources = try XCTUnwrap(bundled.resources)
        XCTAssertFalse(SettingsStore.findLicenses(rules: directory, resources: resources).isEmpty)
    }

    func testACorpusIsDescribedAndAMissingOneIsSaidToBeMissing() async throws {
        let corpus = try makeCorpus(payload: Data("x".utf8), folder: home.path + "/Library/EvilDir")
        let status = try await EngineProtection.corpusStatus(source: corpus, refresh: false)
        XCTAssertFalse(status.remote)
        XCTAssertTrue(status.cached)
        XCTAssertGreaterThan(status.cacheBytes, 0)
        XCTAssertEqual(status.cacheLifetime, 24 * 3_600)
        XCTAssertEqual(status.info?.version, "test-1")
        XCTAssertEqual(status.info?.pathRules, 1)
        XCTAssertNil(status.infoError)
        XCTAssertNil(status.meta)

        let missing = try await EngineProtection.corpusStatus(source: home.path + "/none.sqlite", refresh: false)
        XCTAssertFalse(missing.cached)
        XCTAssertNil(missing.info)

        // A remote corpus that was never downloaded: where it would be kept.
        let remote = try await EngineProtection.corpusStatus(source: "https://example.invalid/corpus.sqlite", refresh: false)
        XCTAssertTrue(remote.remote)
        XCTAssertFalse(remote.cached)
        XCTAssertTrue(try XCTUnwrap(remote.cachePath).hasPrefix(home.path + "/"))

        // What a download leaves beside the copy is read as it is.
        let cache = URL(fileURLWithPath: try XCTUnwrap(remote.cachePath))
        try FileManager.default.createDirectory(at: cache.deletingLastPathComponent(), withIntermediateDirectories: true)
        try FileManager.default.copyItem(atPath: corpus, toPath: cache.path)
        let meta = #"{"url":"https://example.invalid/corpus.sqlite","etag":"\"abc\"","downloadedAt":"2026-11-01T10:00:00Z","size":5,"sha256":"00ff"}"#
        try Data(meta.utf8).write(to: cache.deletingPathExtension().appendingPathExtension("json"))
        let kept = try await EngineProtection.corpusStatus(source: "https://example.invalid/corpus.sqlite", refresh: false)
        XCTAssertTrue(kept.cached)
        XCTAssertEqual(kept.meta?.etag, "\"abc\"")
        XCTAssertEqual(kept.meta?.sha256, "00ff")
        XCTAssertEqual(kept.meta?.downloadedAt, ISO8601DateFormatter().date(from: "2026-11-01T10:00:00Z"))
        XCTAssertEqual(kept.info?.hashRules, 1)
    }

    // MARK: Quarantine

    func testAFileIsQuarantinedPutBackAndDeleted() async throws {
        let bad = try write("Downloads/bad.bin", Data(repeating: 7, count: 30_000))
        let empty = try await EngineProtection.quarantine()
        XCTAssertTrue(empty.entries.isEmpty)
        XCTAssertTrue(empty.root.hasSuffix("/Library/Application Support/MacLean/Quarantine"))
        XCTAssertTrue(empty.root.hasPrefix(home.path + "/"), "the test must not touch the real quarantine")

        let record = try await EngineProtection.quarantine(path: bad.path, reason: "test finding")
        XCTAssertEqual(record.reason, "test finding")
        XCTAssertFalse(exists("Downloads/bad.bin"))
        var listed = try await EngineProtection.quarantine()
        XCTAssertEqual(listed.entries.map(\.record.id), [record.id])
        XCTAssertTrue(try XCTUnwrap(listed.entries.first).present)
        XCTAssertFalse(try XCTUnwrap(listed.entries.first).originalOccupied)
        XCTAssertGreaterThanOrEqual(try XCTUnwrap(listed.entries.first).bytes, 30_000)
        XCTAssertLessThan(abs(record.date.timeIntervalSinceNow), 60)

        // Something else took its place: it stays where it is, and says why.
        _ = try write("Downloads/bad.bin", Data("new".utf8))
        do {
            try await EngineProtection.restore(id: record.id.uuidString)
            XCTFail("a restore must not replace a file")
        } catch {
            XCTAssertEqual(error.localizedDescription, "a file already exists at the original location")
        }
        try FileManager.default.removeItem(at: bad)
        try await EngineProtection.restore(id: record.id.uuidString)
        XCTAssertEqual(try Data(contentsOf: bad).count, 30_000)
        listed = try await EngineProtection.quarantine()
        XCTAssertTrue(listed.entries.isEmpty)

        let again = try await EngineProtection.quarantine(path: bad.path, reason: "again")
        let summary = try await EngineProtection.deleteQuarantined(ids: [again.id.uuidString, "00000000-0000-0000-0000-000000000000"])
        XCTAssertEqual(summary.removed, 1)
        XCTAssertGreaterThanOrEqual(summary.bytes, 30_000)
        XCTAssertEqual(summary.failures.map(\.0), ["00000000-0000-0000-0000-000000000000"])
        XCTAssertFalse(exists("Downloads/bad.bin"))
        listed = try await EngineProtection.quarantine()
        XCTAssertTrue(listed.entries.isEmpty)
    }

    func testWhatMayNotBeQuarantinedIsRefused() async throws {
        do {
            _ = try await EngineProtection.quarantine(path: "/usr/bin/true", reason: "test")
            XCTFail("a system file must not be quarantined")
        } catch {
            XCTAssertTrue(error.localizedDescription.contains("refusing to quarantine"), error.localizedDescription)
        }
        XCTAssertTrue(FileManager.default.fileExists(atPath: "/usr/bin/true"))
    }

    // MARK: Deep cleaning

    func testMailTrashIsCleanedOnlyInsideMail() async throws {
        let mailbox = home.appendingPathComponent("Library/Mail/V10/Account/Deleted Messages.mbox")
        _ = try write("Library/Mail/V10/Account/Deleted Messages.mbox/Data/Messages/1.emlx", Data(repeating: 1, count: 4_000))
        _ = try write("Library/Mail/V10/Account/Deleted Messages.mbox/Data/Messages/2.emlx", Data(repeating: 1, count: 4_000))
        _ = try write("Library/Mail/V10/Account/Deleted Messages.mbox/Info.plist", Data("keep".utf8))
        _ = try write("Library/Mail/V10/Account/INBOX.mbox/Data/Messages/9.emlx", Data(repeating: 1, count: 4_000))
        _ = try write("Documents/letters/3.emlx", Data(repeating: 1, count: 4_000))

        let picked = MailTrashReport(
            mailboxes: [
                MailTrashMailbox(path: mailbox.path, account: "Account", mailbox: "Deleted Messages", messageCount: 2, bytes: 8_000),
                MailTrashMailbox(path: home.path + "/Documents/letters", account: "x", mailbox: "x", messageCount: 1, bytes: 4_000),
            ],
            totalBytes: 12_000,
            error: nil
        )
        let result = try await EngineProtection.cleanMailTrash(picked)
        XCTAssertEqual(result.movedToTrash.count, 2)
        XCTAssertEqual(result.failed.map(\.reason), ["not one of Mail's mailboxes"])
        XCTAssertFalse(exists("Library/Mail/V10/Account/Deleted Messages.mbox/Data/Messages/1.emlx"))
        XCTAssertTrue(exists("Library/Mail/V10/Account/Deleted Messages.mbox/Info.plist"))
        XCTAssertTrue(exists("Library/Mail/V10/Account/INBOX.mbox/Data/Messages/9.emlx"))
        XCTAssertTrue(exists("Documents/letters/3.emlx"))
        XCTAssertTrue(exists(".Trash/1.emlx"), "the messages went to the test home's Trash")
    }

    func testFindingIndexKeepsSeverityOrderAndExcludesReviewedFindings() {
        let low = ProtectionFinding(path: "/a", kind: "Files", title: "Low", detail: "", severity: .low, requiresRoot: false)
        let high = ProtectionFinding(path: "/z", kind: "Files", title: "High", detail: "", severity: .high, requiresRoot: false)
        let reviewed = ProtectionFinding(path: "/b", kind: "Apps", title: "Reviewed", detail: "", severity: .medium, requiresRoot: false)
        var index = ProtectionFindingIndex([low, reviewed, high, high])
        index.updateOpen(excluding: [reviewed.protectionID])

        XCTAssertEqual(index.open.map(\.id), [high.protectionID, low.protectionID])
        XCTAssertEqual(index.bySeverity[.high]?.map(\.id), [high.protectionID])
        XCTAssertEqual(index.byKind["Files"]?.count, 2)
        XCTAssertEqual(index.byID[reviewed.protectionID], reviewed)
        XCTAssertNil(index.bySeverity[.medium])
    }

    func testFindingFileProbeDistinguishesFoldersEmptyFilesAndMissingFiles() async throws {
        let file = try write("Findings/empty.txt", Data())
        let folder = file.deletingLastPathComponent()
        let missing = folder.appendingPathComponent("missing.txt")
        let entries = [file, folder, missing].map { url in
            let finding = ProtectionFinding(path: url.path, kind: "Fixtures", title: url.lastPathComponent,
                                            detail: "", severity: .low, requiresRoot: false)
            return ProtectionFindingIndex.Entry(id: finding.protectionID, finding: finding)
        }
        let files = await ProtectionFindingFile.read(entries)

        XCTAssertEqual(files[file.path]?.bytes, 0)
        XCTAssertNotNil(files[folder.path])
        XCTAssertNil(files[folder.path]?.bytes)
        XCTAssertNil(files[missing.path])
    }

    @MainActor
    func testPhotoSelectAllIncludesIdenticalGroupsInSeparateLibraries() async throws {
        let photo = Data(repeating: 7, count: 9_000)
        for library in ["First", "Second"] {
            try write("Pictures/\(library).photoslibrary/originals/A/one.jpg", photo)
            try write("Pictures/\(library).photoslibrary/originals/B/two.jpg", photo)
        }
        let store = ProtectionStore()
        await store.scanPhotos()

        XCTAssertEqual(store.photoGroups.count, 2)
        XCTAssertEqual(Set(store.photoGroups.map { $0.group.hash }).count, 1)
        store.selectAllPhotoGroups()
        XCTAssertEqual(store.photoSelection.count, 2)
        XCTAssertEqual(store.selectedPhotoGroups.reduce(0) { $0 + $1.group.wastedBytes }, 18_000)

        let first = try XCTUnwrap(store.photoGroups.first)
        store.photoSelection.remove(first.id)
        XCTAssertEqual(store.selectedPhotoGroups.count, 1)
        XCTAssertFalse(store.selectedPhotoGroups.contains { $0.id == first.id })

        await store.scanPhotos()
        XCTAssertTrue(store.photoSelection.isEmpty, "a fresh scan requires a fresh selection")
    }

    func testDuplicateOriginalsAreRemovedOnlyFromAPhotosLibrary() async throws {
        let first = try write("Pictures/Photos Library.photoslibrary/originals/A/one.jpg", Data(repeating: 3, count: 9_000))
        let second = try write("Pictures/Photos Library.photoslibrary/originals/B/two.jpg", Data(repeating: 3, count: 9_000))
        let stray = try write("Pictures/elsewhere/three.jpg", Data(repeating: 3, count: 9_000))
        let report = PhotosDuplicateReport(
            libraries: [],
            exactGroups: [
                DuplicateGroup(size: 9_000, hash: "aa", paths: [second.path, first.path]),
                DuplicateGroup(size: 9_000, hash: "bb", paths: [first.path, stray.path]),
            ],
            similarGroups: [],
            wastedBytes: 0,
            similarBytes: 0,
            error: nil
        )
        let result = try await EngineProtection.cleanPhotoDuplicates(report)
        XCTAssertEqual(result.movedToTrash.count, 1)
        XCTAssertTrue(try XCTUnwrap(result.movedToTrash.first).hasSuffix("/originals/B/two.jpg"))
        XCTAssertEqual(result.failed.map(\.reason), ["outside Photos originals"])
        XCTAssertTrue(FileManager.default.fileExists(atPath: first.path), "one copy of each group is kept")
        XCTAssertFalse(FileManager.default.fileExists(atPath: second.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: stray.path))
    }

    func testDocumentVersionsThatAreNotThereAreReportedNotInvented() async throws {
        let document = try write("Documents/report.txt", Data("text".utf8))
        let report = DocumentVersionsReport(
            files: [
                DocumentVersionFile(
                    path: document.path,
                    app: "TextEdit",
                    bytes: 10,
                    versions: [DocumentVersionItem(filePath: document.path, versionPath: "/no/such/version", modified: Date(timeIntervalSince1970: 1_700_000_000), bytes: 10, selected: true)]
                ),
            ],
            totalBytes: 10,
            selectedBytes: 10,
            error: nil
        )
        let result = try await EngineProtection.cleanDocumentVersions(report)
        XCTAssertTrue(result.deleted.isEmpty)
        XCTAssertEqual(result.failed.count, 1)
        XCTAssertTrue(FileManager.default.fileExists(atPath: document.path))
    }
}
