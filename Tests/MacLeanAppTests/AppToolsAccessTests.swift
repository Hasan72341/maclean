import MacLeanCore
import XCTest

@testable import MacLeanApp

@MainActor
final class AppToolsAccessTests: XCTestCase {
    func testAppToolsAreListedOnceUnderApplications() {
        let pinned = NavCatalog.pinned(in: .apps).compactMap(\.route)
        XCTAssertTrue(pinned.contains(.apps(.slimApps)))
        XCTAssertTrue(pinned.contains(.homebrew(.appUpdates)))
        for tool: Route in [.apps(.slimApps), .homebrew(.appUpdates), .protection(.translations), .protection(.universalBinaries), .homebrew(.pkgReceipts)] {
            XCTAssertEqual(NavCatalog.all.filter { $0.route == tool }.count, 1, "\(tool) is listed once")
            XCTAssertEqual(NavCatalog.destination(for: tool)?.section, .apps)
        }
    }

    func testSlimGroupsBinariesByAppAndLeavesStoreAppsAlone() {
        XCTAssertEqual(AppsSlim.bundle(of: "/Applications/A.app/Contents/Frameworks/X.framework/X"), "/Applications/A.app")
        XCTAssertNil(AppsSlim.bundle(of: "/usr/local/bin/tool"))
        let arch = ProtectionUI.nativeArch
        let other = arch == "arm64" ? "x86_64" : "arm64"
        func binary(_ path: String, _ saving: Int64) -> UniversalBinaryItem {
            UniversalBinaryItem(path: path, name: "n", archs: [other, arch], bytes: saving * 2, estimatedSavings: saving)
        }
        let report = ProtectedStoreReport(isRoot: false, deletedUsers: [], documentVersions: [], systemCaches: [], universalBinaries: [
            binary("/Applications/Free.app/Contents/MacOS/Free", 100),
            binary("/Applications/Free.app/Contents/Frameworks/F.framework/F", 50),
            binary("/Applications/Store.app/Contents/MacOS/Store", 70),
        ], errors: [])
        let apps = [
            AppsApp(name: "Free", path: "/Applications/Free.app", bundleID: "com.x.free", version: nil, bytes: 1, lastUsed: nil, added: nil, modified: nil, isAppStore: false, inUserFolder: false, executable: nil),
            AppsApp(name: "Store", path: "/Applications/Store.app", bundleID: "com.x.store", version: nil, bytes: 1, lastUsed: nil, added: nil, modified: nil, isAppStore: true, inUserFolder: false, executable: nil),
        ]
        let list = AppsSlim.candidates(stores: report, translations: nil, apps: apps, appsLoaded: true)
        XCTAssertEqual(list.first?.name, "Free")
        XCTAssertEqual(list.first?.intelBytes, 150)
        XCTAssertNil(list.first?.blocked)
        XCTAssertNotNil(list.first { $0.name == "Store" }?.blocked, "App Store apps are left alone")

        let waiting = AppsSlim.candidates(stores: report, translations: nil, apps: [], appsLoaded: false)
        XCTAssertFalse(waiting.isEmpty)
        XCTAssertTrue(waiting.allSatisfy { $0.blocked != nil && $0.checking }, "nothing is selectable before the app list says where apps came from")

        let unknown = AppsSlim.candidates(stores: report, translations: nil, apps: [apps[0]], appsLoaded: true)
        XCTAssertNil(unknown.first { $0.name == "Free" }?.blocked)
        let stranger = unknown.first { $0.path.hasSuffix("Store.app") }
        XCTAssertNotNil(stranger?.blocked, "an app the list doesn't hold is left alone")
        XCTAssertEqual(stranger?.checking, false)

        let one = AppsSlim.candidates(stores: report, translations: nil, apps: apps, appsLoaded: true, only: PathCanon.resolve("/Applications/Free.app"))
        XCTAssertEqual(one.map(\.name), ["Free"])
        XCTAssertEqual(one.first?.intelBytes, 150)
    }

    func testSlimNamesTheCodeItRemovesForThisMac() {
        XCTAssertEqual(ProtectionUI.foreignCode, ProtectionUI.nativeArch == "arm64" ? "Intel code" : "Apple silicon code")
    }

    func testSearchFindsTheToolsByWhatPeopleType() {
        XCTAssertEqual(NavCatalog.search("languages").first?.route, .protection(.translations))
        XCTAssertTrue(NavCatalog.search("app updates").prefix(3).contains { $0.route == .homebrew(.appUpdates) })
        XCTAssertTrue(NavCatalog.search("intel").contains { $0.route == .protection(.universalBinaries) })
    }

    func testFinderExtensionStateIsReadFromPluginkit() {
        let id = FinderExtension.identifier
        XCTAssertEqual(FinderExtension.parse("+    \(id)(0.3.7)\n"), .on)
        XCTAssertEqual(FinderExtension.parse("-    \(id)(0.3.7)\n"), .off)
        XCTAssertEqual(FinderExtension.parse("     \(id)(0.3.7)\n"), .off)
        XCTAssertEqual(FinderExtension.parse("  (no matches)\n"), .missing)
    }
}
