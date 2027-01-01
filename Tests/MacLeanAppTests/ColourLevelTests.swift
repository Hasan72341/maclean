import SwiftUI
import XCTest
@testable import MacLeanApp

/// Red is an alarm: it starts where something is really wrong, not before.
final class ColourLevelTests: XCTestCase {
    func testLoadGoesFromGreenOverBlueToRed() {
        XCTAssertEqual(Theme.load(0.2), Theme.success)
        XCTAssertEqual(Theme.load(0.6), Theme.accent)
        XCTAssertEqual(Theme.load(0.84), Theme.accent)
        XCTAssertEqual(Theme.load(0.85), Theme.danger)
        XCTAssertEqual(Theme.load(1), Theme.danger)
    }

    func testHealthAndPressure() {
        XCTAssertEqual([100, 80, 79, 55, 54].map(Theme.health), [Theme.success, Theme.success, Theme.accent, Theme.accent, Theme.danger])
        XCTAssertEqual([1, 2, 4].map(Theme.pressure), [Theme.success, Theme.warning, Theme.danger])
    }

    func testNoPartOfAChartLooksLikeAnAlarm() {
        for name in [NSAppearance.Name.aqua, .darkAqua] {
            NSAppearance(named: name)?.performAsCurrentDrawingAppearance {
                for color in Theme.ramp + [Theme.accent, Theme.second] {
                    let c = NSColor(color).usingColorSpace(.sRGB)!
                    XCTAssertLessThan(c.redComponent, max(c.greenComponent, c.blueComponent))
                }
            }
        }
    }
}
