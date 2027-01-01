import AppKit
import SwiftUI
import XCTest
@testable import MacLeanApp
@testable import MacLeanCore

final class ReclaimWallTests: XCTestCase {
    /// Whatever number of categories found something, the wall is a full square:
    /// every cell covered once, and no tile larger than the one before it.
    func testTheWallIsFilledForEveryNumberOfTiles() {
        XCTAssertEqual(ReclaimLayout.slots(0), [])
        for count in 1...JunkCategory.allCases.count {
            let slots = ReclaimLayout.slots(count)
            XCTAssertEqual(slots.count, count)
            var covered: [Int: Int] = [:]
            for slot in slots {
                for x in slot.x..<(slot.x + slot.width) {
                    for y in slot.y..<(slot.y + slot.height) {
                        XCTAssertTrue((0..<4).contains(x) && (0..<4).contains(y), "\(count) tiles")
                        covered[y * 4 + x, default: 0] += 1
                    }
                }
            }
            XCTAssertEqual(covered.count, 16, "\(count) tiles leave a hole")
            XCTAssertTrue(covered.values.allSatisfy { $0 == 1 }, "\(count) tiles overlap")
            let areas = slots.map { $0.width * $0.height }
            XCTAssertEqual(areas, areas.sorted(by: >), "\(count) tiles: more bytes, more room")
        }
    }

    func testEveryCategoryHasItsOwnArtworkInsideItsSpace() {
        let space = CGRect(x: 10, y: 20, width: 120, height: 80)
        var seen: [CGRect] = []
        for category in JunkCategory.allCases {
            for anchor in [UnitPoint.center, .bottomTrailing] {
                let bounds = CategoryArtwork(category: category, anchor: anchor).path(in: space).boundingRect
                XCTAssertGreaterThan(bounds.width, 20, "\(category)")
                XCTAssertTrue(space.insetBy(dx: -0.5, dy: -0.5).contains(bounds), "\(category) \(bounds)")
                if anchor == .center { seen.append(bounds) }
            }
        }
        XCTAssertEqual(seen.count, JunkCategory.allCases.count)
    }

    func testTilesShareRowsEvenly() {
        func columns(_ count: Int, _ width: CGFloat) -> Int {
            BalancedTiles.columns(for: count, width: width, minWidth: 170, spacing: 12)
        }
        XCTAssertEqual(columns(6, 960), 3, "not five and one")
        XCTAssertEqual(columns(5, 960), 5)
        XCTAssertEqual(columns(8, 960), 4)
        XCTAssertEqual(columns(2, 960), 3, "two tiles do not stretch over the whole width")
        XCTAssertEqual(columns(6, 170), 1)
        XCTAssertEqual(columns(3, 400), 2)
    }

    func testEverySectionIsUnderOneWordAndTheAppOpensOnReclaim() {
        XCTAssertEqual(SectionGroup.allCases.flatMap(\.sections).count, AppSection.allCases.count)
        XCTAssertEqual(Set(SectionGroup.allCases.flatMap(\.sections)), Set(AppSection.allCases))
        XCTAssertEqual(AppSection.home, .cleanup)
        XCTAssertEqual(AppSection.home.group, .room)
        XCTAssertEqual(SectionGroup.allCases.flatMap(\.sections), AppSection.allCases, "⌘1 to ⌘9 run down the sidebar")
    }

    @MainActor
    func testEveryIconInTheCatalogExists() {
        for destination in NavCatalog.all {
            XCTAssertTrue(Glyph.exists(destination.icon), "\(destination.title): \(destination.icon)")
        }
    }
}
