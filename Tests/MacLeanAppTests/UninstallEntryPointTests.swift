import AppKit
import Foundation
import XCTest

@testable import MacLeanApp

final class UninstallEntryPointTests: XCTestCase {
    func testDeepLinkParsesAnUninstallPath() {
        let url = URL(string: "maclean://uninstall?path=/Applications/Safari.app")!
        XCTAssertEqual(MacLeanAppDelegate.uninstallPath(from: url), "/Applications/Safari.app")
    }

    func testDeepLinkDecodesASpaceInThePath() {
        let url = URL(string: "maclean://uninstall?path=/Applications/My%20App.app")!
        XCTAssertEqual(MacLeanAppDelegate.uninstallPath(from: url), "/Applications/My App.app")
    }

    func testDeepLinkRejectsOtherHostsSchemesAndMissingPaths() {
        XCTAssertNil(MacLeanAppDelegate.uninstallPath(from: URL(string: "https://uninstall?path=/Applications/A.app")!))
        XCTAssertNil(MacLeanAppDelegate.uninstallPath(from: URL(string: "maclean://other?path=/Applications/A.app")!))
        XCTAssertNil(MacLeanAppDelegate.uninstallPath(from: URL(string: "maclean://uninstall")!))
        XCTAssertNil(MacLeanAppDelegate.uninstallPath(from: URL(string: "maclean://uninstall?path=")!))
    }

    func testOnlyRealApplicationBundlesAreAccepted() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let bundle = root.appendingPathComponent("Sample.app")
        try FileManager.default.createDirectory(
            at: bundle.appendingPathComponent("Contents"),
            withIntermediateDirectories: true
        )
        FileManager.default.createFile(
            atPath: bundle.appendingPathComponent("Contents/Info.plist").path,
            contents: Data()
        )
        XCTAssertTrue(MacLeanAppDelegate.isApplication(bundle))
        XCTAssertFalse(MacLeanAppDelegate.isApplication(root))
    }

    // MARK: Dropped on the window

    private func sampleApp(in root: URL, named name: String = "Sample.app") throws -> URL {
        let bundle = root.appendingPathComponent(name)
        try FileManager.default.createDirectory(at: bundle.appendingPathComponent("Contents"), withIntermediateDirectories: true)
        FileManager.default.createFile(atPath: bundle.appendingPathComponent("Contents/Info.plist").path, contents: Data())
        return bundle
    }

    private func dragged(_ fill: (NSPasteboard) -> Void) -> URL? {
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("maclean.test.\(UUID().uuidString)"))
        defer { pasteboard.releaseGlobally() }
        pasteboard.clearContents()
        fill(pasteboard)
        return AppDropView.app(in: pasteboard)
    }

    func testADraggedAppIsFoundHoweverFinderNamesIt() throws {
        let root = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let app = try sampleApp(in: root, named: "My Sample.app")

        XCTAssertEqual(dragged { $0.writeObjects([app as NSURL]) }?.path, app.path)

        // Finder drags a file by its id on the volume, not by its path.
        // Asked for by name: Swift's URL turns a file reference back into a path.
        let reference = try XCTUnwrap(((app as NSURL).value(forKey: "fileReferenceURL") as? NSURL)?.absoluteString)
        XCTAssertTrue(reference.contains("/.file/id="), reference)
        let found = dragged {
            $0.declareTypes([.fileURL], owner: nil)
            $0.setString(reference, forType: .fileURL)
        }
        XCTAssertEqual(found?.path, app.path)
    }

    func testOnlyAnAppAmongTheDraggedFilesIsTaken() throws {
        let root = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let app = try sampleApp(in: root)
        let note = root.appendingPathComponent("note.txt")
        try Data("x".utf8).write(to: note)
        let hollow = root.appendingPathComponent("Hollow.app")
        try FileManager.default.createDirectory(at: hollow, withIntermediateDirectories: true)

        XCTAssertEqual(dragged { $0.writeObjects([note as NSURL, app as NSURL]) }?.path, app.path, "the app, though a file came first")
        XCTAssertNil(dragged { $0.writeObjects([note as NSURL]) }, "a file is not an app")
        XCTAssertNil(dragged { $0.writeObjects([hollow as NSURL]) }, "nor is a folder that is only named like one")
        XCTAssertNil(dragged { $0.setString("https://example.com/Some.app", forType: .URL) }, "nor a link")
        XCTAssertNil(dragged { _ in }, "nor nothing")
    }
}
