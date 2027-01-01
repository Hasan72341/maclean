import AppKit
import SwiftUI
import XCTest
@testable import MacLeanApp

/// The live numbers as they are drawn without Metal, which is what people get.
final class LiveFallbackTests: XCTestCase {
    @MainActor private final class Reading { var filled = false }

    /// The sidebar and the status strip once kept showing their first reading:
    /// nothing but the numbers changes there from one sample to the next.
    @MainActor
    func testANewReadingIsDrawnWhenNothingElseChanges() throws {
        LiveRendering.shared.forced = false
        defer { LiveRendering.shared.forced = nil }
        let reading = Reading()
        let view = LiveSurface {
            LiveSlot(content: .meter(tint: { _ in .black }, value: { _ in reading.filled ? 1 : 0 }))
                .frame(width: 100, height: 20)
        }
        .frame(width: 120, height: 40)
        .background(Color.white)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 120, height: 40), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: view)
        window.contentView = host
        window.orderFrontRegardless()
        defer { window.close() }

        func darkness() throws -> Double {
            RunLoop.main.run(until: Date().addingTimeInterval(0.06))
            let image = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: image)
            let middle = try XCTUnwrap(image.colorAt(x: image.pixelsWide / 2, y: image.pixelsHigh / 2)?.usingColorSpace(.sRGB))
            return 1 - Double(middle.redComponent)
        }
        XCTAssertLessThan(try darkness(), 0.2, "an empty meter")
        // Many in a row: SwiftUI did not skip every one of them.
        var missed = 0
        for turn in 1...20 {
            reading.filled = turn % 2 == 1
            LiveHub.shared.redraw()
            if try (darkness() > 0.5) != reading.filled { missed += 1 }
        }
        XCTAssertEqual(missed, 0, "readings of 20 that were not drawn")
    }
}
