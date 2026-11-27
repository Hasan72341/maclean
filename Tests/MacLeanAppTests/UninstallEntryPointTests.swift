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
}
