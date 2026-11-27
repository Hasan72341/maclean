import Foundation
import XCTest

@testable import MacLeanApp

final class HomebrewTests: XCTestCase {
    func testBrewListDecodesFormulaeCasksAndOutdatedVersions() throws {
        let json = """
        {
          "brewVersion": "Homebrew 4.6.0",
          "prefix": "/opt/homebrew",
          "formulae": [
            {
              "name": "wget",
              "displayName": "wget",
              "description": "Internet file retriever",
              "version": "1.21.3",
              "installedVersions": ["1.21.3"],
              "kind": "formula",
              "tap": "homebrew/core",
              "pinned": false,
              "outdated": true,
              "latestVersion": "1.21.4"
            }
          ],
          "casks": [
            {
              "name": "firefox",
              "displayName": "Mozilla Firefox",
              "description": "Web browser",
              "version": "139.0",
              "installedVersions": ["139.0"],
              "kind": "cask",
              "tap": "homebrew/cask",
              "pinned": false,
              "outdated": true,
              "latestVersion": "140.0"
            }
          ]
        }
        """
        let list = try RustBackend.makeDecoder().decode(BrewList.self, from: Data(json.utf8))
        XCTAssertEqual(list.brewVersion, "Homebrew 4.6.0")
        XCTAssertEqual(list.prefix, "/opt/homebrew")
        XCTAssertEqual(list.formulae.count, 1)
        XCTAssertEqual(list.formulae[0].title, "wget")
        XCTAssertTrue(list.formulae[0].outdated)
        XCTAssertEqual(list.formulae[0].latestVersion, "1.21.4")
        XCTAssertEqual(list.casks.count, 1)
        XCTAssertTrue(list.casks[0].isCask)
        XCTAssertEqual(list.casks[0].title, "Mozilla Firefox")
        XCTAssertEqual(list.casks[0].version, "139.0")
    }

    func testBrewActionDecodesADryRun() throws {
        let json = """
        {"apply": false, "command": "brew install --formula wget", "ok": true, "output": ""}
        """
        let action = try RustBackend.makeDecoder().decode(BrewAction.self, from: Data(json.utf8))
        XCTAssertFalse(action.apply)
        XCTAssertEqual(action.command, "brew install --formula wget")
        XCTAssertTrue(action.ok)
    }

    func testServicesAndTapsUseTheirWrappers() throws {
        let services = """
        {"services":[{"name":"redis","status":"started","user":"me","file":"~/Library/LaunchAgents/homebrew.mxcl.redis.plist"}]}
        """
        let serviceList = try RustBackend.makeDecoder().decode(BrewServicesPayload.self, from: Data(services.utf8))
        XCTAssertEqual(serviceList.services.count, 1)
        XCTAssertTrue(serviceList.services[0].isRunning)
        XCTAssertEqual(serviceList.services[0].user, "me")

        let taps = """
        {"taps":[{"name":"homebrew/core","path":"/opt/homebrew/Library/Taps/homebrew/homebrew-core","formulaCount":null,"caskCount":null}]}
        """
        let tapList = try RustBackend.makeDecoder().decode(BrewTapsPayload.self, from: Data(taps.utf8))
        XCTAssertEqual(tapList.taps.map(\.name), ["homebrew/core"])
    }
}
