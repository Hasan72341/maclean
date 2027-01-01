import XCTest
@testable import MacLeanApp

@MainActor
final class RemovalButtonTests: XCTestCase {
    /// A button that deletes says how much, and says that it is permanent.
    func testADeleteButtonCarriesTheAmount() {
        let bytes: Int64 = 4_340_000_000
        let amount = Format.bytes(bytes)
        for permanent in [true, false] {
            let title = RemovalWording(permanent: permanent).actionTitle
            XCTAssertTrue(SelectionDockView.label(title, bytes: bytes).contains(amount))
            XCTAssertEqual(SelectionDockView.label(title, bytes: 0), title)
            XCTAssertTrue(SelectionDockView.deletes(title))
            XCTAssertEqual(SelectionDockView.consequence(title), permanent ? "Deleted permanently" : "Can be put back from the Trash")
        }
    }

    func testOnlyWhatDeletesIsRed() {
        for title in ["Quit Selected", "Force Quit Selected", "Quarantine Selected", "Remove from Login Items"] {
            XCTAssertFalse(SelectionDockView.deletes(title), title)
            XCTAssertNil(SelectionDockView.consequence(title), title)
        }
        for title in ["Remove Leftovers", "Uninstall Selected", "Reset App", "Delete Permanently", "Delete Snapshots"] {
            XCTAssertTrue(SelectionDockView.deletes(title), title)
        }
    }

    func testEveryDrawnIconHasAPicture() {
        for glyph in Glyph.allCases {
            let image = glyph.image(size: 16)
            XCTAssertGreaterThan(image.size.width, 8, glyph.rawValue)
            XCTAssertLessThanOrEqual(image.size.height, 19, glyph.rawValue)
            XCTAssertTrue(image.isTemplate, glyph.rawValue)
        }
        XCTAssertFalse(Glyph.exists("maclean.nothing"))
    }
}
