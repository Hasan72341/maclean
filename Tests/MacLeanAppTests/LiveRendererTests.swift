import AppKit
import SwiftUI
import XCTest

@testable import MacLeanApp

/// The Metal renderer behind the live parts of the interface, drawn off screen.
final class LiveRendererTests: XCTestCase {
    /// One pixel of a rendered picture: premultiplied, 0...255.
    private struct Pixel {
        var r, g, b, a: Int
    }

    private struct Picture {
        let width: Int, height: Int, scale: CGFloat
        let bytes: [UInt8]

        /// The pixel under a point given in points.
        func at(_ x: CGFloat, _ y: CGFloat) -> Pixel {
            let px = min(width - 1, max(0, Int(x * scale))), py = min(height - 1, max(0, Int(y * scale)))
            let i = (py * width + px) * 4
            return Pixel(r: Int(bytes[i + 2]), g: Int(bytes[i + 1]), b: Int(bytes[i]), a: Int(bytes[i + 3]))
        }

        /// Sum of coverage inside a rectangle given in points.
        func ink(in rect: CGRect) -> Int {
            var total = 0
            for py in max(0, Int(rect.minY * scale))..<min(height, Int(rect.maxY * scale)) {
                for px in max(0, Int(rect.minX * scale))..<min(width, Int(rect.maxX * scale)) {
                    total += Int(bytes[(py * width + px) * 4 + 3])
                }
            }
            return total
        }
    }

    @MainActor
    private func renderer() async throws -> LiveRenderer {
        guard let renderer = LiveRenderer.shared else { throw XCTSkip("no Metal device here") }
        let deadline = Date().addingTimeInterval(20)
        while !renderer.isReady, !renderer.failed, Date() < deadline {
            try await Task.sleep(nanoseconds: 20_000_000)
        }
        XCTAssertTrue(renderer.isReady, "the shaders must compile")
        return renderer
    }

    @MainActor
    private static func rgba(_ color: Color) -> SIMD4<Float> {
        let c = NSColor(color).usingColorSpace(.sRGB) ?? .black
        return SIMD4(Float(c.redComponent), Float(c.greenComponent), Float(c.blueComponent), Float(c.alphaComponent))
    }

    @MainActor
    private func draw(_ ops: [LiveOp], origin: CGPoint = .zero, size: CGSize, scale: CGFloat = 2, name: String? = nil) async throws -> Picture {
        let renderer = try await renderer()
        let image = try XCTUnwrap(renderer.image(of: ops, origin: origin, size: size, scale: scale, color: Self.rgba))
        if let name, let directory = ProcessInfo.processInfo.environment["MACLEAN_LIVE_DUMP"] {
            // Over white, to be looked at.
            let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: image.width, pixelsHigh: image.height, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
            let context = NSGraphicsContext(bitmapImageRep: rep)!.cgContext
            context.setFillColor(CGColor(red: 0.98, green: 0.97, blue: 0.95, alpha: 1))
            context.fill(CGRect(x: 0, y: 0, width: image.width, height: image.height))
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            try rep.representation(using: .png, properties: [:])?.write(to: URL(fileURLWithPath: directory).appendingPathComponent("\(name).png"))
        }
        let data = try XCTUnwrap(image.dataProvider?.data as Data?)
        return Picture(width: image.width, height: image.height, scale: scale, bytes: [UInt8](data))
    }

    @MainActor
    func testBoxIsFilledInsideAndRoundedAtTheCorners() async throws {
        let red = Color(.sRGB, red: 1, green: 0, blue: 0, opacity: 1)
        let picture = try await draw([.fill(CGRect(x: 10, y: 10, width: 40, height: 20), radius: 10, color: red)], size: CGSize(width: 60, height: 40))
        let middle = picture.at(30, 20)
        XCTAssertEqual(middle.a, 255)
        XCTAssertEqual(middle.r, 255)
        XCTAssertEqual(middle.g, 0)
        XCTAssertEqual(picture.at(5, 5).a, 0, "nothing outside the box")
        XCTAssertEqual(picture.at(10.5, 10.5).a, 0, "the corner is rounded away")
        XCTAssertEqual(picture.at(10.5, 20).a, 255, "the middle of the rounded end is solid")
    }

    @MainActor
    func testOutlineIsALineJustInsideItsBox() async throws {
        let red = Color(.sRGB, red: 1, green: 0, blue: 0, opacity: 1)
        let picture = try await draw([.outline(CGRect(x: 10, y: 10, width: 40, height: 20), radius: 4, lineWidth: 2, color: red)], size: CGSize(width: 60, height: 40), name: "outline")
        XCTAssertEqual(picture.at(11, 20).a, 255, "the left side")
        XCTAssertEqual(picture.at(30, 11).a, 255, "the top")
        XCTAssertEqual(picture.at(49, 20).a, 255, "the right side")
        XCTAssertEqual(picture.at(30, 20).a, 0, "hollow")
        XCTAssertEqual(picture.at(14, 20).a, 0, "two points wide and no more")
        XCTAssertEqual(picture.at(8, 20).a, 0, "nothing outside")
        XCTAssertEqual(picture.at(10.5, 10.5).a, 0, "the corner is rounded away")
    }

    @MainActor
    func testSegmentIsCutToTheRoundEndsOfItsBar() async throws {
        let red = Color(.sRGB, red: 1, green: 0, blue: 0, opacity: 1)
        let bar = CGRect(x: 10, y: 10, width: 100, height: 14)
        let picture = try await draw(
            [
                .segment(CGRect(x: 10, y: 10, width: 30, height: 14), color: red, within: bar, radius: 7),
                .segment(CGRect(x: 80, y: 10, width: 30, height: 14), color: red, within: bar, radius: 7),
            ],
            size: CGSize(width: 120, height: 34), name: "segment"
        )
        XCTAssertEqual(picture.at(25, 17).a, 255)
        XCTAssertEqual(picture.at(10.5, 10.5).a, 0, "the bar's round end cuts the first stretch")
        XCTAssertEqual(picture.at(38, 11).a, 255, "its other end is square")
        XCTAssertEqual(picture.at(42, 17).a, 0, "and stops where it was told")
        XCTAssertEqual(picture.at(82, 11).a, 255, "the last stretch starts square")
        XCTAssertEqual(picture.at(109.5, 10.5).a, 0, "and ends round")
        XCTAssertEqual(picture.at(60, 17).a, 0, "nothing between them")
    }

    @MainActor
    func testAFrameShowsItsPartOfALongScreen() async throws {
        let red = Color(.sRGB, red: 1, green: 0, blue: 0, opacity: 1)
        let ops: [LiveOp] = [
            .fill(CGRect(x: 10, y: 10, width: 20, height: 20), radius: 0, color: red),
            .fill(CGRect(x: 10, y: 1_000, width: 20, height: 20), radius: 0, color: red),
            .fill(CGRect(x: 10, y: 1_045, width: 20, height: 40), radius: 0, color: red),
            .fill(CGRect(x: 10, y: 30_000, width: 20, height: 20), radius: 0, color: red),
        ]
        // Sixty points of the screen, starting 990 points down.
        let picture = try await draw(ops, origin: CGPoint(x: 0, y: 990), size: CGSize(width: 60, height: 60))
        XCTAssertEqual(picture.at(20, 20).a, 255, "what lies in the frame is drawn where it lies in it")
        XCTAssertEqual(picture.at(20, 5).a, 0)
        XCTAssertEqual(picture.at(20, 40).a, 0)
        XCTAssertEqual(picture.at(20, 58).a, 255, "what straddles the edge is drawn up to it")
        XCTAssertEqual(picture.ink(in: CGRect(x: 0, y: 0, width: 60, height: 60)), (20 * 20 + 20 * 5) * 4 * 255, "and nothing from elsewhere")
    }

    @MainActor
    func testColourIsPremultipliedByItsOpacity() async throws {
        let half = Color(.sRGB, red: 0, green: 0, blue: 1, opacity: 0.5)
        let picture = try await draw([.fill(CGRect(x: 0, y: 0, width: 20, height: 20), radius: 0, color: half)], size: CGSize(width: 20, height: 20))
        let pixel = picture.at(10, 10)
        XCTAssertEqual(Double(pixel.a), 127.5, accuracy: 1.5)
        XCTAssertEqual(Double(pixel.b), 127.5, accuracy: 1.5)
        XCTAssertEqual(pixel.r, 0)
    }

    @MainActor
    func testRingCoversOnlyItsShareOfTheTurn() async throws {
        let ink = Color(.sRGB, red: 0, green: 0, blue: 0, opacity: 1)
        let frame = CGRect(x: 20, y: 20, width: 100, height: 100)
        let quarter = try await draw([.arc(in: frame, lineWidth: 10, fraction: 0.25, color: ink)], size: CGSize(width: 140, height: 140), name: "ring-quarter")
        // A quarter turn from twelve o'clock ends at three o'clock.
        XCTAssertEqual(quarter.at(70 + 35.4, 70 - 35.4).a, 255, "half way along the quarter")
        XCTAssertEqual(quarter.at(70, 120).a, 0, "six o'clock is not reached")
        XCTAssertEqual(quarter.at(20, 70).a, 0, "nor nine o'clock")
        XCTAssertEqual(quarter.at(70, 70).a, 0, "the middle is empty")
        XCTAssertGreaterThan(quarter.at(70 - 3, 20).a, 200, "the round end reaches back past the start")

        let whole = try await draw([.arc(in: frame, lineWidth: 10, fraction: 1, color: ink)], size: CGSize(width: 140, height: 140))
        for point in [CGPoint(x: 70, y: 20), CGPoint(x: 120, y: 70), CGPoint(x: 70, y: 120), CGPoint(x: 20, y: 70)] {
            XCTAssertEqual(whole.at(point.x, point.y).a, 255)
        }
    }

    @MainActor
    func testGraphFollowsItsValuesAndTintsTheAreaBeneath() async throws {
        let ink = Color(.sRGB, red: 0, green: 0, blue: 0, opacity: 1)
        // Flat at half height across the whole width.
        let rect = CGRect(x: 0, y: 0, width: 100, height: 40)
        let op = LiveOp.plot([0.5, 0.5, 0.5, 0.5, 0.5], in: rect, slots: 5, peak: 1, color: ink, lineWidth: 2, fillTop: 0.4, fillBottom: 0.4, cornerRadius: 0)
        let picture = try await draw([op], size: rect.size, name: "graph-flat")
        XCTAssertEqual(picture.at(50, 20).a, 255, "the line runs through the middle")
        XCTAssertEqual(picture.at(50, 8).a, 0, "nothing above the line")
        XCTAssertEqual(Double(picture.at(50, 32).a), 0.4 * 255, accuracy: 3, "the area beneath is tinted")

        // Two values in a graph with room for five sit against the right edge.
        let late = LiveOp.plot([1, 1], in: rect, slots: 5, peak: 1, color: ink, lineWidth: 2, fillTop: 0, fillBottom: 0, cornerRadius: 0)
        let partial = try await draw([late], size: rect.size)
        XCTAssertEqual(partial.at(90, 0.5).a, 255)
        XCTAssertEqual(partial.at(40, 0.5).a, 0, "no line where there are no values yet")
    }

    @MainActor
    func testTextIsDrawnWhereItsAlignmentPutsIt() async throws {
        let ink = Color(.sRGB, red: 0, green: 0, blue: 0, opacity: 1)
        let font = LiveFont(size: 14, weight: .semibold)
        let size = CGSize(width: 200, height: 24)
        let rect = CGRect(origin: .zero, size: size)
        let leading = try await draw([.text("88%", font: font, color: ink, in: rect, align: .leading, fit: .truncate)], size: size, name: "text-leading")
        let trailing = try await draw([.text("88%", font: font, color: ink, in: rect, align: .trailing, fit: .truncate)], size: size)
        let width = LiveTextLayout.shared.line("88%", font: font).width
        XCTAssertGreaterThan(width, 15)
        XCTAssertGreaterThan(leading.ink(in: CGRect(x: 0, y: 0, width: width + 1, height: 24)), 20_000)
        XCTAssertEqual(leading.ink(in: CGRect(x: width + 3, y: 0, width: 200, height: 24)), 0)
        XCTAssertEqual(trailing.ink(in: CGRect(x: 0, y: 0, width: 200 - width - 3, height: 24)), 0)
        XCTAssertGreaterThan(trailing.ink(in: CGRect(x: 200 - width - 1, y: 0, width: width + 1, height: 24)), 20_000)
        // Same glyphs either way.
        XCTAssertEqual(Double(leading.ink(in: rect)), Double(trailing.ink(in: rect)), accuracy: Double(leading.ink(in: rect)) * 0.05)
    }

    @MainActor
    func testEveryKindOfOperationTogether() async throws {
        let size = CGSize(width: 360, height: 150)
        var canvas = LiveCanvas()
        canvas.text("42%", font: .numeral(24), color: Theme.accent, in: CGRect(x: 12, y: 8, width: 150, height: 30))
        canvas.text("user 30% · sys 12%  ↓ 1.2 MB/s", font: .text(11), color: Theme.muted, in: CGRect(x: 12, y: 40, width: 200, height: 14))
        canvas.text("a very long line that cannot possibly fit in here", font: .text(11), color: Theme.ink, in: CGRect(x: 12, y: 56, width: 120, height: 14))
        canvas.text("1,234.5 GB/s", font: .numeral(24), color: Theme.ink, in: CGRect(x: 12, y: 72, width: 90, height: 30), fit: .shrink(0.6))
        canvas.fill(CGRect(x: 12, y: 110, width: 120, height: 5), radius: 2.5, color: Theme.info)
        canvas.arc(in: CGRect(x: 250, y: 20, width: 90, height: 90), lineWidth: 9, fraction: 0.72, color: Theme.success)
        let wave = (0..<60).map { 0.5 + 0.4 * sin(Double($0) / 5) }
        canvas.plot(wave, in: CGRect(x: 140, y: 100, width: 200, height: 40), slots: 120, peak: 1, color: Theme.accent, lineWidth: 1.6, fillTop: 0.35, fillBottom: 0.02, cornerRadius: 6)
        let picture = try await draw(canvas.ops, size: size, name: "everything")
        XCTAssertGreaterThan(picture.ink(in: CGRect(x: 12, y: 8, width: 60, height: 30)), 50_000, "the big number")
        XCTAssertGreaterThan(picture.ink(in: CGRect(x: 250, y: 20, width: 90, height: 90)), 100_000, "the ring")
        XCTAssertGreaterThan(picture.ink(in: CGRect(x: 240, y: 100, width: 100, height: 40)), 50_000, "the graph")
        XCTAssertEqual(picture.ink(in: CGRect(x: 135, y: 56, width: 100, height: 14)), 0, "the long line is cut at its slot")
        XCTAssertEqual(picture.ink(in: CGRect(x: 104, y: 72, width: 30, height: 30)), 0, "the wide number is shrunk into its slot")
    }

    // MARK: Layout and packing (no GPU needed)

    @MainActor
    func testTextIsCutOrShrunkToItsSlot() {
        let layout = LiveTextLayout.shared
        let font = LiveFont(size: 12)
        let full = layout.line("a fairly long piece of text", font: font)
        XCTAssertGreaterThan(full.width, 100)
        let cut = layout.line("a fairly long piece of text", font: font, width: 60, fit: .truncate)
        XCTAssertLessThanOrEqual(cut.width, 60.5)
        XCTAssertGreaterThan(cut.width, 30)
        let roomy = layout.line("short", font: font, width: 200, fit: .truncate)
        XCTAssertEqual(roomy.width, layout.line("short", font: font).width)

        let big = LiveFont.numeral(24)
        let wide = layout.line("123.4 MB/s", font: big)
        let shrunk = layout.line("123.4 MB/s", font: big, width: wide.width * 0.8, fit: .shrink(0.6))
        XCTAssertLessThanOrEqual(shrunk.width, wide.width * 0.8 + 0.5)
        XCTAssertGreaterThan(shrunk.width, wide.width * 0.7, "shrunk no further than it has to be")
        let squeezed = layout.line("123.4 MB/s", font: big, width: wide.width * 0.3, fit: .shrink(0.6))
        XCTAssertLessThanOrEqual(squeezed.width, wide.width * 0.3 + 0.5, "past the limit it is cut as well")
    }

    func testDigitsOfANumeralFontAreAllOneWidth() async {
        await MainActor.run {
            let font = LiveFont.numeral(24)
            let ones = LiveTextLayout.shared.line("1111", font: font).width
            let eights = LiveTextLayout.shared.line("8888", font: font).width
            XCTAssertEqual(ones, eights, accuracy: 0.01)
        }
    }

    func testPackerNeverOverlapsAndRefusesWhenFull() {
        var packer = ShelfPacker(side: 64)
        var placed: [CGRect] = []
        var refused = false
        for index in 0..<200 {
            let width = 5 + index % 7, height = 6 + index % 5
            guard let spot = packer.place(width: width, height: height) else {
                refused = true
                break
            }
            let rect = CGRect(x: spot.x, y: spot.y, width: width, height: height)
            XCTAssertTrue(rect.maxX <= 64 && rect.maxY <= 64)
            for other in placed { XCTAssertFalse(rect.intersects(other)) }
            placed.append(rect)
        }
        XCTAssertTrue(refused, "a 64 pixel atlas cannot hold 200 glyphs")
        XCTAssertGreaterThan(placed.count, 30)
        XCTAssertNil(packer.place(width: 100, height: 4))
    }

    func testGlyphBitmapHoldsTheGlyph() async {
        await MainActor.run {
            let font = LiveTextLayout.shared.ctFont(LiveFont(size: 20, weight: .bold))
            let line = LiveTextLayout.shared.line("8", font: LiveFont(size: 20, weight: .bold))
            let glyph = line.runs[0].glyphs[0]
            let bitmap = GlyphAtlas.rasterise(glyph, font: font, scale: 2, offset: 0)
            XCTAssertNotNil(bitmap)
            guard let bitmap else { return }
            XCTAssertGreaterThan(bitmap.width, 15)
            XCTAssertGreaterThan(bitmap.height, 25)
            XCTAssertGreaterThan(bitmap.top, 20, "an 8 stands well above the baseline")
            let total = bitmap.pixels.reduce(0) { $0 + Int($1) }
            XCTAssertGreaterThan(total, 255 * 100)
            // Nothing is cut off: the outermost rows and columns are empty.
            XCTAssertEqual(bitmap.pixels[0..<bitmap.width].reduce(0) { $0 + Int($1) }, 0)
            XCTAssertEqual(bitmap.pixels[(bitmap.pixels.count - bitmap.width)...].reduce(0) { $0 + Int($1) }, 0)
            for row in 0..<bitmap.height {
                XCTAssertEqual(bitmap.pixels[row * bitmap.width], 0)
                XCTAssertEqual(bitmap.pixels[row * bitmap.width + bitmap.width - 1], 0)
            }
        }
    }
}
