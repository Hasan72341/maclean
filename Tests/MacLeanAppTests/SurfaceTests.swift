import SwiftUI
import XCTest
@testable import MacLeanApp

/// One rounded shape for everything: what is nested is never rounder than what holds it.
final class SurfaceTests: XCTestCase {
    func testCornersFollowTheSize() {
        XCTAssertEqual(Box.radius(CGSize(width: 300, height: 6)), 3, "a bar has round ends")
        XCTAssertEqual(Box.radius(CGSize(width: 16, height: 16)), 4.8, accuracy: 0.01)
        XCTAssertEqual(Box.radius(CGSize(width: 400, height: 300)), 16, "a card has the largest corners")
        XCTAssertEqual(Box.radius(CGSize(width: 400, height: 300), most: 22), 22)
        let sizes = stride(from: 11.0, through: 200, by: 1).map { Box.radius(CGSize(width: 400, height: $0)) }
        XCTAssertEqual(sizes, sizes.sorted())
    }

    func testAnInsetBoxStaysInside() {
        let rect = CGRect(x: 0, y: 0, width: 100, height: 60)
        XCTAssertTrue(rect.insetBy(dx: 1.9, dy: 1.9).contains(Box().inset(by: 2).path(in: rect).boundingRect))
        XCTAssertFalse(Box().path(in: rect).contains(CGPoint(x: 0.5, y: 0.5)))
    }
}
