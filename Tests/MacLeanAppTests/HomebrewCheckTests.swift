import XCTest
@testable import MacLeanApp

final class HomebrewCheckTests: XCTestCase {
    func testEachProblemIsOnePlainLine() {
        let output = """
        Please note that these warnings are just used to help the Homebrew maintainers.

        Warning: Some installed formulae are deprecated or disabled.
        You should find replacements for the following formulae:
          python@3.8

        Warning: You have unlinked kegs in your Cellar.
        """
        XCTAssertEqual(HomebrewStore.findings(in: output), [
            "Some installed formulae are deprecated or disabled.", "You have unlinked kegs in your Cellar.",
        ])
    }

    func testNothingFoundWhenHomebrewIsWell() {
        XCTAssertEqual(HomebrewStore.findings(in: "Your system is ready to brew.\n"), [])
    }
}
