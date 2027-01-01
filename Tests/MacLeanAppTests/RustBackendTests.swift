import Foundation
import MacLeanCore
import XCTest

@testable import MacLeanApp

final class RustBackendTests: XCTestCase {
    private var fixtures: URL {
        Bundle.module.resourceURL!.appendingPathComponent("Fixtures")
    }

    private func fixtureScript(_ name: String, in directory: TempDirectory) throws -> URL {
        let path = fixtures.appendingPathComponent(name).path
        return try directory.script("#!/bin/sh\ncat '\(path)'\n")
    }

    // MARK: - Decoding captured backend output

    func testDecodesApps() async throws {
        let directory = try TempDirectory()
        let apps = try await RustBackend.installedApps(binary: try fixtureScript("apps.json", in: directory))
        XCTAssertFalse(apps.isEmpty)
        XCTAssertTrue(apps.allSatisfy { !$0.path.isEmpty && $0.bytes > 0 })
    }

    func testDecodesPrivacyArtifacts() async throws {
        let directory = try TempDirectory()
        let artifacts = try await RustBackend.privacyArtifacts(binary: try fixtureScript("privacy.json", in: directory))
        XCTAssertFalse(artifacts.isEmpty)
        XCTAssertTrue(artifacts.allSatisfy { !$0.allowedRoot.isEmpty })
    }

    func testDecodesMailAttachmentsAndDiskImages() async throws {
        let directory = try TempDirectory()
        let mail = try await RustBackend.mailAttachments(binary: try fixtureScript("mail.json", in: directory))
        let images = try await RustBackend.diskImages(
            olderThanDays: 30,
            minBytes: 1,
            binary: try fixtureScript("diskimages.json", in: directory)
        )
        XCTAssertTrue(mail.isEmpty)
        XCTAssertTrue(images.isEmpty)
    }

    func testDecodesPermissions() async throws {
        let directory = try TempDirectory()
        let report = try await RustBackend.permissions(binary: try fixtureScript("permissions.json", in: directory))
        XCTAssertFalse(report.grants.isEmpty)
        XCTAssertFalse(report.database.isEmpty)
    }

    func testDecodesPerformance() async throws {
        let directory = try TempDirectory()
        let payload = try await RustBackend.performance(binary: try fixtureScript("performance.json", in: directory))
        XCTAssertFalse(payload.startupItems.isEmpty)
        XCTAssertNotNil(payload.memory)
    }

    func testDecodesUpdates() async throws {
        let directory = try TempDirectory()
        let updates = try await RustBackend.updates(binary: try fixtureScript("updates.json", in: directory))
        XCTAssertFalse(updates.isEmpty)
    }

    func testDecodesCloud() async throws {
        let directory = try TempDirectory()
        let cloud = try await RustBackend.cloud(binary: try fixtureScript("cloud.json", in: directory))
        XCTAssertFalse(cloud.locations.isEmpty)
    }

    func testDecodesPhotos() async throws {
        let directory = try TempDirectory()
        let report = try await RustBackend.photos(includeSimilar: false, binary: try fixtureScript("photos.json", in: directory))
        XCTAssertFalse(report.libraries.isEmpty)
    }

    func testDecodesDocumentVersions() async throws {
        let directory = try TempDirectory()
        let report = try await RustBackend.documentVersions(binary: try fixtureScript("documentversions.json", in: directory))
        XCTAssertEqual(report.totalBytes, 0)
        XCTAssertTrue(report.files.isEmpty)
    }

    func testDecodesProtectedStores() async throws {
        let directory = try TempDirectory()
        let report = try await RustBackend.protectedStores(binary: try fixtureScript("system.json", in: directory))
        XCTAssertEqual(report.systemCaches.count, 3)
        XCTAssertEqual(report.universalBinaries.count, 3)
    }

    func testDecodesMailTrash() async throws {
        let directory = try TempDirectory()
        let report = try await RustBackend.mailTrash(includeJunk: false, binary: try fixtureScript("mail-trash.json", in: directory))
        XCTAssertEqual(report.totalBytes, report.mailboxes.reduce(0) { $0 + $1.bytes })
    }

    func testDecodesDeepReport() throws {
        let file = try XCTUnwrap(Bundle.module.url(forResource: "deep", withExtension: "json", subdirectory: "Fixtures"))
        let report = try RustBackend.makeDecoder().decode(DeepReport.self, from: Data(contentsOf: file))
        XCTAssertFalse(report.photos.libraries.isEmpty)
        XCTAssertEqual(report.protectedStores.systemCaches.count, 2)
    }

    func testMapsDetailedLeftovers() async throws {
        let directory = try TempDirectory()
        let groups = try await RustBackend.leftoverGroups(binary: try fixtureScript("leftovers-detail.json", in: directory))
        XCTAssertFalse(groups.isEmpty)
        XCTAssertTrue(groups.allSatisfy { !$0.displayName.isEmpty && !$0.items.isEmpty })
        XCTAssertTrue(groups.contains { $0.vendorInstalled || $0.trashedApp != nil })
    }

    func testDecodesUninstallPlan() async throws {
        let directory = try TempDirectory()
        let artifacts = try await RustBackend.uninstallPlan(
            path: "/Applications/Example.app",
            binary: try fixtureScript("uninstall-plan.json", in: directory)
        )
        XCTAssertFalse(artifacts.isEmpty)
        XCTAssertTrue(artifacts.contains { $0.group == "Application" })
    }

    // MARK: - Failure paths

    func testSurfacesStderrOnFailure() async throws {
        let directory = try TempDirectory()
        let binary = try directory.script("#!/bin/sh\necho 'backend exploded' >&2\nexit 7\n")
        do {
            _ = try await RustBackend.data([], binary: binary)
            XCTFail("expected the backend to fail")
        } catch let error as RustBackendError {
            guard case .failed(let code, let message) = error else {
                return XCTFail("unexpected error \(error)")
            }
            XCTAssertEqual(code, 7)
            XCTAssertTrue(message.contains("backend exploded"))
        }
    }

    func testMissingBinaryIsReported() async throws {
        let missing = URL(fileURLWithPath: "/nonexistent/maclean-\(UUID().uuidString)")
        do {
            _ = try await RustBackend.data([], binary: missing)
            XCTFail("expected the backend to fail")
        } catch let error as RustBackendError {
            guard case .launch = error else {
                return XCTFail("unexpected error \(error)")
            }
        }
    }

    func testTimeoutTerminatesTheChild() async throws {
        let directory = try TempDirectory()
        let binary = try directory.script("#!/bin/sh\nexec sleep 30\n")
        let started = Date()
        do {
            _ = try await RustBackend.data([], timeout: 0.3, binary: binary)
            XCTFail("expected a timeout")
        } catch let error as RustBackendError {
            guard case .timedOut = error else {
                return XCTFail("unexpected error \(error)")
            }
        }
        XCTAssertLessThan(Date().timeIntervalSince(started), 5)
    }

    func testCancellationTerminatesTheChild() async throws {
        let directory = try TempDirectory()
        let binary = try directory.script("#!/bin/sh\nexec sleep 30\n")
        let task = Task {
            try await RustBackend.data([], timeout: 60, binary: binary)
        }
        try await Task.sleep(for: .milliseconds(250))
        task.cancel()
        do {
            _ = try await task.value
            XCTFail("expected cancellation")
        } catch let error as RustBackendError {
            guard case .cancelled = error else {
                return XCTFail("unexpected error \(error)")
            }
        }
    }

    // MARK: - Removal request shape

    func testRemoveArtifactsSendsTheExactSelection() async throws {
        let directory = try TempDirectory()
        let capture = directory.url.appendingPathComponent("input.json")
        let result = directory.url.appendingPathComponent("result.json")
        try #"{"apply":true,"removed":1,"bytes":3,"failures":[]}"#
            .write(to: result, atomically: true, encoding: .utf8)
        let binary = try directory.script(
            "#!/bin/sh\ncat > '\(capture.path)'\ncat '\(result.path)'\n"
        )
        let artifact = Artifact(
            path: directory.url.appendingPathComponent("Library/Caches/demo").path,
            bytes: 3,
            files: 1,
            group: "Demo",
            detail: "demo",
            risk: .safe,
            autoselect: true,
            allowedRoot: directory.url.appendingPathComponent("Library/Caches").path,
            isDirectory: true,
            modified: nil
        )

        let summary = try await RustBackend.removeArtifacts([artifact], permanent: true, binary: binary)
        XCTAssertEqual(summary.removed, 1)
        XCTAssertEqual(summary.bytes, 3)

        let request = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(contentsOf: capture)) as? [String: Any]
        )
        XCTAssertEqual(request["kind"] as? String, "artifact")
        XCTAssertEqual(request["permanent"] as? Bool, true)
        let items = try XCTUnwrap(request["items"] as? [[String: Any]])
        XCTAssertEqual(items.count, 1)
        XCTAssertEqual(items.first?["path"] as? String, artifact.path)
    }

    func testRemoveKeepsPartialFailures() async throws {
        let directory = try TempDirectory()
        let result = directory.url.appendingPathComponent("result.json")
        try #"{"apply":true,"removed":1,"bytes":3,"failures":[{"path":"/tmp/refused","reason":"forbidden path"}]}"#
            .write(to: result, atomically: true, encoding: .utf8)
        let binary = try directory.script("#!/bin/sh\ncat >/dev/null\ncat '\(result.path)'\n")
        let artifact = Artifact(
            path: "/tmp/refused",
            bytes: 3,
            files: 1,
            group: "Demo",
            detail: "demo",
            risk: .safe,
            autoselect: true,
            allowedRoot: "/tmp",
            isDirectory: false,
            modified: nil
        )

        let summary = try await RustBackend.removeArtifacts([artifact], permanent: false, binary: binary)
        XCTAssertEqual(summary.removed, 1)
        XCTAssertEqual(summary.failures.count, 1)
        XCTAssertEqual(summary.failures.first?.path, "/tmp/refused")
    }

    func testRemoveJunkSendsTheExactSelection() async throws {
        let directory = try TempDirectory()
        let capture = directory.url.appendingPathComponent("input.json")
        let result = directory.url.appendingPathComponent("result.json")
        try #"{"apply":true,"removed":1,"bytes":9,"failures":[]}"#
            .write(to: result, atomically: true, encoding: .utf8)
        let binary = try directory.script(
            "#!/bin/sh\ncat > '\(capture.path)'\ncat '\(result.path)'\n"
        )
        let item = JunkItem(
            path: directory.url.appendingPathComponent("Library/Caches/demo/file").path,
            bytes: 9,
            files: 1,
            ruleID: "user-caches",
            ruleTitle: "User caches",
            category: .system,
            risk: .safe,
            autoselect: true,
            requiresRoot: false,
            isDirectory: false,
            modified: nil
        )

        let summary = try await RustBackend.removeJunk([item], permanent: false, binary: binary)
        XCTAssertEqual(summary.removed, 1)

        let request = try XCTUnwrap(
            JSONSerialization.jsonObject(with: Data(contentsOf: capture)) as? [String: Any]
        )
        XCTAssertEqual(request["kind"] as? String, "junk")
        XCTAssertEqual(request["permanent"] as? Bool, false)
        let items = try XCTUnwrap(request["items"] as? [[String: Any]])
        XCTAssertEqual(items.first?["ruleID"] as? String, "user-caches")
    }

    // MARK: - Equivalence with the in-process scanner

    func testDuplicateGroupsMatchTheSwiftScannerOnATempTree() async throws {
        try XCTSkipUnless(RustBackend.isAvailable(), "Rust backend is not built")

        let directory = try TempDirectory()
        let first = directory.url.appendingPathComponent("a")
        let second = directory.url.appendingPathComponent("b")
        try FileManager.default.createDirectory(at: first, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: second, withIntermediateDirectories: true)
        let payload = Data(repeating: 0x5a, count: 1_200_000)
        try payload.write(to: first.appendingPathComponent("one.bin"))
        try payload.write(to: second.appendingPathComponent("two.bin"))

        let swift = DuplicateScanner.scan(directories: [directory.url], minBytes: 1)
        let rust = try await RustBackend.duplicates(paths: [directory.url.path], minBytes: 1)

        let rustShape: [String] = rust
            .map { group in ([group.hash, String(group.size)] + group.paths).joined(separator: "|") }
            .sorted()
        let swiftShape: [String] = swift
            .map { group in ([group.hash, String(group.size)] + group.paths).joined(separator: "|") }
            .sorted()
        XCTAssertEqual(rustShape, swiftShape)
    }
}

private final class TempDirectory {
    let url: URL

    init() throws {
        url = FileManager.default.temporaryDirectory
            .appendingPathComponent("maclean-bridge-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    }

    deinit {
        try? FileManager.default.removeItem(at: url)
    }

    func script(_ body: String) throws -> URL {
        let script = url.appendingPathComponent("fake-maclean-\(UUID().uuidString)")
        try body.write(to: script, atomically: true, encoding: .utf8)
        try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: script.path)
        return script
    }
}
