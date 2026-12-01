import XCTest

@testable import MacLeanApp

final class HomebrewIssueTests: XCTestCase {
    func testMissingHomebrewOffersTheInstallSite() {
        let issue = HomebrewIssue.from("zsh: command not found: brew")
        XCTAssertEqual(issue.action, .openHomebrewSite)
        XCTAssertTrue(issue.solution.contains("brew.sh"))
    }

    func testBrokenFormulaLoaderOffersBrewUpdate() {
        let raw = "Error: undefined method `stop_timeout' for an instance of Homebrew::Service"
        let issue = HomebrewIssue.from(raw)
        XCTAssertEqual(issue.action, .updateHomebrew)
        XCTAssertEqual(issue.details, raw, "the original output stays available for the details disclosure")
    }

    func testEngineJSONErrorIsUnwrapped() {
        let issue = HomebrewIssue.from(#"{"error":"No space left on device","code":1}"#)
        XCTAssertEqual(issue.message, "The disk is full.")
    }

    func testUnknownFormulaIsReportedAsGone() {
        let issue = HomebrewIssue.from(#"Error: No available formula with the name "wgett"."#)
        XCTAssertEqual(issue.message, "The package is no longer available.")
        XCTAssertEqual(issue.action, .retry)
    }

    func testPermissionAndNetworkFailures() {
        XCTAssertEqual(HomebrewIssue.from("Permission denied @ rb_sysopen").message, "macOS denied the operation.")
        XCTAssertEqual(HomebrewIssue.from("curl: (6) Could not resolve host; network is unreachable").message,
                       "The network request failed.")
    }

    func testCancelAndContextPrefix() {
        let issue = HomebrewIssue.from("Administrator authorization was cancelled.", context: "Install wget")
        XCTAssertEqual(issue.message, "Install wget: The command was cancelled.")
    }

    func testUnknownErrorKeepsItsFirstLineAndPointsToDoctor() {
        let issue = HomebrewIssue.from("Error: Something odd happened\nbacktrace line")
        XCTAssertEqual(issue.message, "Something odd happened")
        XCTAssertEqual(issue.action, .openMaintenance)
    }

    func testTerminalColorCodesAreStripped() {
        let issue = HomebrewIssue.from("{\"code\":1,\"error\":\"\\u001b[31mError:\\u001b[0m Something odd\"}")
        XCTAssertEqual(issue.message, "Something odd")
        XCTAssertFalse(issue.details.contains("\u{1B}"))
    }

    func testEmptyOutputStillGivesAMessage() {
        XCTAssertEqual(HomebrewIssue.from("").message, "The command failed.")
    }

    func testEngineFailuresGetMacLeanAdviceNotHomebrewAdvice() {
        for error in [RustBackendError.binaryNotFound, .decode("bad"), .timedOut(30), .launch("nope")] {
            let issue = HomebrewIssue.from(error, context: "PKG receipts")
            XCTAssertTrue(issue.message.hasPrefix("PKG receipts: MacLean"), issue.message)
            XCTAssertFalse(issue.solution.contains("brew"), issue.solution)
            XCTAssertNotEqual(issue.action, .updateHomebrew)
            XCTAssertNotEqual(issue.action, .openMaintenance)
        }
        // Only the text survived, as in a load state's message.
        let decoded = HomebrewIssue.from(RustBackendError.decode("x").localizedDescription)
        XCTAssertEqual(decoded.action, .retry)
        XCTAssertFalse(decoded.solution.contains("brew"))
    }

    func testOutsideHomebrewNoBrewAdvice() {
        let issue = HomebrewIssue.from("Error: Something odd happened", brew: false)
        XCTAssertEqual(issue.message, "Something odd happened")
        XCTAssertEqual(issue.action, .retry)
        XCTAssertFalse(issue.solution.contains("brew"))
        XCTAssertNotEqual(HomebrewIssue.from("unexpected token", brew: false).action, .updateHomebrew)
        // The command's own failure still reads as before in Homebrew screens.
        XCTAssertEqual(HomebrewIssue.from(RustBackendError.failed(code: 1, message: "Error: Something odd happened")).action, .openMaintenance)
    }

    @MainActor
    func testActionButtonTitles() {
        XCTAssertEqual(HomebrewIssueActionRunner.title(HomebrewIssue.from("command not found: brew")), "Open brew.sh")
        XCTAssertNil(HomebrewIssueActionRunner.title(HomebrewIssue.from("operation timed out")))
        XCTAssertNil(HomebrewIssueActionRunner.title(nil))
    }
}
