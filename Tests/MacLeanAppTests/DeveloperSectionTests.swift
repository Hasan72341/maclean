import XCTest

@testable import MacLeanApp

@MainActor
final class DeveloperSectionTests: XCTestCase {
    func testDeveloperLeadsWithPurgeAndToolchains() {
        let pinned = NavCatalog.pinned(in: .developer).compactMap(\.route)
        XCTAssertEqual(pinned.first, .space(.projectArtifacts), "purge comes first")
        for route: Route in [
            .space(.projectArtifacts), .developer(.tool("xcode")), .developer(.tool("android")),
            .developer(.tool("packages")), .developer(.tool("editors")), .homebrew(.overview), .settings(.cliInstall),
        ] {
            XCTAssertTrue(pinned.contains(route), "\(route) is in the Developer sidebar")
            XCTAssertEqual(NavCatalog.all.filter { $0.route == route }.count, 1, "\(route) is listed once")
            XCTAssertEqual(NavCatalog.destination(for: route)?.section, .developer)
        }
        XCTAssertFalse(pinned.contains(.homebrew(.installed)), "Homebrew is one entry, not six")
        XCTAssertLessThanOrEqual(pinned.count, 8)
        XCTAssertFalse(AppSection.allCases.map(\.rawValue).contains("homebrew"), "Homebrew lives inside Developer")
    }

    func testDevReportDecodes() throws {
        let report = try RustBackend.makeDecoder().decode(DevReport.self, from: Data("""
        {"tools":[{"id":"xcode","name":"Xcode","installed":true,"version":"16.2","app":"/Applications/Xcode.app","running":false,"bytes":300,
          "groups":[{"id":"derived-data","title":"DerivedData","detail":"d","action":"trash","bytes":200,
                     "items":[{"path":"/u/DerivedData/App-abc","name":"App","bytes":200,"modified":"2026-11-01T10:00:00Z","risk":"safe","autoselect":true,"note":null,"id":null}]},
                    {"id":"simulators","title":"Simulators","detail":"s","action":"simulator","bytes":100,
                     "items":[{"path":"/u/Devices/U1","name":"iPhone · iOS 17.2","bytes":100,"modified":null,"risk":"caution","autoselect":false,"note":"runtime no longer installed","id":"U1"}]}]}],
         "bytes":300,"reclaimable":200}
        """.utf8))
        let tool = try XCTUnwrap(report.tools.first)
        XCTAssertEqual(tool.reclaimable, 200)
        XCTAssertEqual(tool.groups[1].items[0].key, "U1", "simulators are removed by UDID")
        XCTAssertEqual(DeveloperStore.preselected(report), ["/u/DerivedData/App-abc"])
    }

    func testSearchFindsDeveloperTools() {
        let first = { (text: String) in NavCatalog.search(text).first?.route }
        XCTAssertEqual(first("purge"), .space(.projectArtifacts))
        XCTAssertEqual(first("node_modules"), .space(.projectArtifacts))
        XCTAssertEqual(first("homebrew"), .homebrew(.overview))
        XCTAssertEqual(first("completion"), .settings(.cliInstall))
        XCTAssertEqual(first("xcode"), .developer(.tool("xcode")))
        XCTAssertEqual(first("emulators"), .developer(.tool("android")))
        XCTAssertEqual(first("gradle"), .developer(.tool("android")))
        XCTAssertEqual(first("slim"), .apps(.slimApps))
    }

    func testEngineArguments() {
        XCTAssertEqual(RustBackend.completionArguments(on: true, shell: "zsh"),
                       ["shell", "--completion", "zsh", "--apply", "--yes", "--json"])
        XCTAssertEqual(RustBackend.completionArguments(on: false, shell: "fish"),
                       ["shell", "--remove-completion", "fish", "--apply", "--yes", "--json"])
        XCTAssertEqual(RustBackend.linkArguments(dir: "/usr/local/bin"),
                       ["shell", "--link", "--dir", "/usr/local/bin", "--apply", "--yes", "--json"])
        XCTAssertEqual(RustBackend.purgeFolderArguments(add: ["/a"], remove: ["/b", "/c"], reset: true),
                       ["purge", "--paths", "--reset-paths", "--add-path", "/a", "--remove-path", "/b", "--remove-path", "/c", "--json"])
    }

    func testShellStatusAndHistoryDecode() throws {
        let status = try RustBackend.makeDecoder().decode(ShellStatus.self, from: Data("""
        {"binary":"/Applications/MacLean.app/Contents/Resources/bin/maclean","shell":"zsh",
         "links":[{"path":"/usr/local/bin/maclean","target":"/Applications/MacLean.app/Contents/Resources/bin/maclean","ours":true,"current":true}],
         "onPath":"/usr/local/bin/maclean","onPathIsCurrent":true,"recommendedDir":"/usr/local/bin",
         "recommendedNeedsAdmin":true,"completionFile":"/Users/me/.zshrc","completionInstalled":false}
        """.utf8))
        XCTAssertTrue(status.onPathIsCurrent)
        XCTAssertEqual(status.links.first?.current, true)

        let history = try RustBackend.makeDecoder().decode(CLIHistory.self, from: Data("""
        {"deletions":[],"limit":2,"logs":{"operations":"/x/operations.log","deletions":"/x/deletions.log"},
         "sessions":[{"actions":{"failed":0,"other":0,"rebuilt":0,"removed":0,"skipped":0,"trashed":92},
           "attribution":"run","command":"clean","ended_at":"2026-11-28 02:53:55","failed_tasks":0,"items":92,
           "operation_count":92,"run_id":"1-2-3","size":"1.3GB","started_at":"2026-11-28 02:53:40"}]}
        """.utf8))
        XCTAssertEqual(history.sessions.first?.command, "clean")
        XCTAssertEqual(history.sessions.first?.actions?.trashed, 92)
    }

    func testJSONErrorsReadAsPlainMessages() {
        let error = RustBackendError.failed(code: 1, message: #"{"code":1,"error":"/nope is not a folder"}"#)
        XCTAssertEqual(error.errorDescription, "/nope is not a folder")
    }
}
