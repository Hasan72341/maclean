import SwiftUI
import XCTest

@testable import MacLeanApp

/// What the live slots draw, the few facts the SwiftUI side keeps, and the
/// pace of sampling.
final class LiveDrawingTests: XCTestCase {
    private let slot = CGRect(x: 10, y: 20, width: 200, height: 6)

    /// A source whose numbers are all at rest: a monitor that never ran.
    @MainActor
    private var source: LiveSource { LiveSource(monitor: SystemMonitor(), store: .shared) }

    private func texts(_ ops: [LiveOp]) -> [(text: String, rect: CGRect)] {
        ops.compactMap { op in
            if case .text(let text, _, _, let rect, _, _) = op { return (text, rect) }
            return nil
        }
    }

    // MARK: Slots

    @MainActor
    func testMeterFillsItsShareAndNeverVanishes() {
        func bar(_ value: Double) -> CGRect? {
            let ops = LiveCanvas.paint(.meter(tint: .red, value: { _ in value }), in: slot, from: source)
            guard case .fill(let rect, let radius, _)? = ops.first else { return nil }
            XCTAssertEqual(radius, slot.height / 2, "a capsule")
            return rect
        }
        XCTAssertEqual(bar(0.25), CGRect(x: 10, y: 20, width: 50, height: 6))
        XCTAssertEqual(bar(1.7)?.width, 200, "never past the end of the track")
        XCTAssertEqual(bar(0)?.width, 2, "an empty meter still shows where it starts")
        XCTAssertEqual(bar(-3)?.width, 2)
    }

    @MainActor
    func testRingIsClampedAndAnEmptyRingDrawsNothing() {
        func share(_ value: Double) -> Double? {
            let ops = LiveCanvas.paint(.ring(lineWidth: 10, tint: { _ in .green }, value: { _ in value }), in: slot, from: source)
            guard case .arc(_, _, let fraction, _)? = ops.first else { return nil }
            return fraction
        }
        XCTAssertEqual(share(0.4), 0.4)
        XCTAssertEqual(share(2), 1)
        XCTAssertNil(share(0))
        XCTAssertNil(share(-1))
    }

    @MainActor
    func testGraphNeedsTwoValues() {
        func ops(_ values: [Double]) -> [LiveOp] {
            LiveCanvas.paint(.spark(tint: { _ in .blue }, values: { _ in values }), in: slot, from: source)
        }
        XCTAssertTrue(ops([]).isEmpty)
        XCTAssertTrue(ops([0.5]).isEmpty, "one value is not a line")
        guard case .plot(let values, _, let slots, let peak, _, _, _, _, _)? = ops([1, 4, 2]).first else {
            return XCTFail("no graph")
        }
        XCTAssertEqual(values, [1, 4, 2])
        XCTAssertEqual(slots, 3, "a tile's graph spans its full width")
        XCTAssertEqual(peak, 4, "and is scaled to its own largest value")
    }

    @MainActor
    func testChartSeriesShareOneScaleAndShowOnlyTheLatestValues() {
        var spec = LiveChartSpec(series: [
            .init(label: "In", color: { _ in .green }, values: { _ in [1, 2, 3, 4, 5, 6] }),
            .init(label: "Out", color: { _ in .red }, fill: false, values: { _ in [10, 20] }),
        ])
        spec.capacity = 4
        let ops = LiveCanvas.paint(.plot(spec), in: slot, from: source)
        XCTAssertEqual(ops.count, 2)
        guard case .plot(let first, _, let slots, let peak, _, _, let fillTop, _, _) = ops[0],
              case .plot(let second, _, _, let otherPeak, _, _, let otherFill, _, _) = ops[1] else {
            return XCTFail("not graphs")
        }
        XCTAssertEqual(first, [3, 4, 5, 6], "only as many values as the graph holds")
        XCTAssertEqual(second, [10, 20])
        XCTAssertEqual(slots, 4, "a short series sits against the right edge of a full-width scale")
        XCTAssertEqual(peak, 23, accuracy: 0.0001, "headroom above the largest value of any series")
        XCTAssertEqual(peak, otherPeak)
        XCTAssertGreaterThan(fillTop, 0)
        XCTAssertEqual(otherFill, 0, "a series can be a bare line")

        spec.maxValue = 100
        guard case .plot(_, _, _, let fixed, _, _, _, _, _)? = LiveCanvas.paint(.plot(spec), in: slot, from: source).first else {
            return XCTFail("no graph")
        }
        XCTAssertEqual(fixed, 100, "a fixed scale wins")
    }

    @MainActor
    func testLegendNamesEachSeriesWithItsLatestValue() {
        var spec = LiveChartSpec(series: [
            .init(label: "CPU", color: { _ in .orange }, values: { _ in [10, 42] }),
            .init(label: "Memory", color: { _ in .blue }, values: { _ in [] }),
        ])
        spec.maxValue = 100
        spec.format = { String(format: "%.0f%%", $0) }
        let wide = CGRect(x: 0, y: 0, width: 600, height: 16)
        let ops = LiveCanvas.paint(.legend(spec), in: wide, from: source)
        XCTAssertEqual(texts(ops).map(\.text), ["CPU", "42%", "Memory", "0%", "max 100%"])
        XCTAssertEqual(ops.filter { if case .fill = $0 { return true } else { return false } }.count, 2, "a dot per series")
        // Left to right without overlapping, the scale against the right edge.
        let rects = texts(ops).map(\.rect)
        for (a, b) in zip(rects, rects.dropFirst().dropLast()) {
            XCTAssertLessThanOrEqual(a.maxX, b.minX + 0.001)
        }
        XCTAssertEqual(rects.last?.maxX, wide.maxX)

        // No room for the scale: the series are still there.
        let narrow = CGRect(x: 0, y: 0, width: (rects.dropLast().last?.maxX ?? 0) + 10, height: 16)
        XCTAssertEqual(texts(LiveCanvas.paint(.legend(spec), in: narrow, from: source)).map(\.text), ["CPU", "42%", "Memory", "0%"])
    }

    @MainActor
    func testEmptyTextDrawsNothing() {
        let spec = LiveTextSpec(font: .mono(10), text: { _ in "" })
        XCTAssertTrue(LiveCanvas.paint(.text(spec), in: slot, from: source).isEmpty)
        let shown = LiveTextSpec(font: .mono(10), align: .trailing, fit: .shrink(0.6), text: { _ in "12%" })
        guard case .text(let text, _, _, let rect, let align, let fit)? = LiveCanvas.paint(.text(shown), in: slot, from: source).first else {
            return XCTFail("no text")
        }
        XCTAssertEqual(text, "12%")
        XCTAssertEqual(rect, slot)
        XCTAssertEqual(align, .trailing)
        XCTAssertEqual(fit, .shrink(0.6))
    }

    // MARK: Status strip

    @MainActor
    func testStripReadingsByLevelOfDetail() {
        var s = MetricsSnapshot()
        s.cpu.user = 0.42
        s.battery = BatterySample(percent: 80, isCharging: true, onAC: true)
        XCTAssertEqual(LiveContent.stripStats(s, level: 0).map(\.label), ["CPU", "MEM", "FREE"])
        XCTAssertEqual(LiveContent.stripStats(s, level: 1).map(\.label), ["CPU", "MEM", "FREE", "↓", "↑"])
        XCTAssertEqual(LiveContent.stripStats(s, level: 2).map(\.label), ["CPU", "MEM", "FREE", "↓", "↑", "BAT"])
        XCTAssertEqual(LiveContent.stripStats(s, level: 3), LiveContent.stripStats(s, level: 2))
        XCTAssertEqual(LiveContent.stripStats(s, level: 0)[0].value, "42%")
        XCTAssertFalse(LiveContent.stripStats(s, level: 1)[1].value.contains("/"), "memory in use only")
        XCTAssertTrue(LiveContent.stripStats(s, level: 2)[1].value.contains("/"), "memory in use and in all")
        XCTAssertTrue(LiveContent.stripStats(s, level: 2)[5].value.hasPrefix("80%"))

        s.battery = nil
        XCTAssertEqual(LiveContent.stripStats(s, level: 3).map(\.label), ["CPU", "MEM", "FREE", "↓", "↑"], "a Mac without a battery")
    }

    @MainActor
    func testStripDropsTheLeastImportantReadingsAsItNarrows() {
        let spec = LiveStripSpec(last: "LAST: Cleanup", freedLong: "FREED TOTAL 12 GB", freedShort: "12 GB")
        func strip(_ width: CGFloat) -> [(text: String, rect: CGRect)] {
            texts(LiveCanvas.paint(.strip(spec), in: CGRect(x: 0, y: 0, width: width, height: 26), from: source))
        }

        let full = strip(2_000).map(\.text)
        XCTAssertTrue(full.contains("LAST: Cleanup"))
        XCTAssertTrue(full.contains("FREED TOTAL 12 GB"))
        XCTAssertTrue(full.contains("↓"))

        let least = strip(40).map(\.text)
        XCTAssertEqual(least.filter { ["CPU", "MEM", "FREE"].contains($0) }.count, 3, "these three are always shown")
        XCTAssertFalse(least.contains("↓"))
        XCTAssertFalse(least.contains("LAST: Cleanup"))
        XCTAssertTrue(least.contains("12 GB"), "the short form of the total")

        var widest = Int.max
        for width in stride(from: CGFloat(2_000), through: 40, by: -20) {
            let shown = strip(width)
            XCTAssertLessThanOrEqual(shown.count, widest, "narrowing never brings a reading back (at \(width))")
            widest = shown.count
            // Whatever is shown fits, except when even the least does not.
            guard shown.map(\.text).contains("↓") else { continue }
            let freed = shown.first { $0.text == "FREED TOTAL 12 GB" }
            let readings = shown.filter { $0.rect.minX < (freed?.rect.minX ?? 0) && $0.text != "LAST: Cleanup" }
            XCTAssertNotNil(freed, "at \(width)")
            XCTAssertLessThanOrEqual((readings.map(\.rect.maxX).max() ?? 0) + 12, freed?.rect.minX ?? 0, "at \(width)")
            XCTAssertLessThanOrEqual(freed?.rect.maxX ?? 0, width)
        }
        XCTAssertLessThan(strip(40).count, strip(2_000).count)
    }

    // MARK: What SwiftUI still draws

    func testFactsIgnoreTheNumbersAndFollowWhatChangesTheLook() {
        var a = MetricsSnapshot()
        a.disk.total = 1_000
        a.disk.available = 500
        var b = a
        b.cpu.user = 0.97
        b.network.rxPerSec = 5_000_000
        b.processCount = 900
        b.loadAverage = [9, 8, 7]
        b.disk.available = 450
        XCTAssertEqual(LiveShape.Facts(a), LiveShape.Facts(b), "numbers alone must not wake SwiftUI")

        b.thermalState = .serious
        XCTAssertNotEqual(LiveShape.Facts(a), LiveShape.Facts(b))
        XCTAssertEqual(LiveShape.Facts(b).thermalTitle, "Serious")

        var c = a
        c.battery = BatterySample(percent: 50, isCharging: false, onAC: false)
        XCTAssertNotEqual(LiveShape.Facts(a), LiveShape.Facts(c))
        XCTAssertTrue(LiveShape.Facts(c).hasBattery)
        var d = c
        d.battery?.percent = 49
        XCTAssertEqual(LiveShape.Facts(c), LiveShape.Facts(d))
        d.battery?.isCharging = true
        XCTAssertNotEqual(LiveShape.Facts(c), LiveShape.Facts(d))
        d.battery?.percent = 19
        XCTAssertTrue(LiveShape.Facts(d).batteryLow)
        d.battery?.percent = 20
        XCTAssertFalse(LiveShape.Facts(d).batteryLow)
    }

    func testDiskTintChangesAtItsTwoThresholds() {
        func level(used: Int64) -> Int {
            var s = MetricsSnapshot()
            s.disk.total = 1_000
            s.disk.available = 1_000 - used
            return LiveShape.Facts(s).diskLevel
        }
        XCTAssertEqual(level(used: 0), 0)
        XCTAssertEqual(level(used: 599), 0)
        XCTAssertEqual(level(used: 600), 1)
        XCTAssertEqual(level(used: 849), 1)
        XCTAssertEqual(level(used: 850), 2)
        XCTAssertEqual(level(used: 1_000), 2)
    }

    // MARK: Pace

    @MainActor
    func testSamplingStartsAtTwoSecondsUnlessTheUserChose() {
        XCTAssertEqual(SystemMonitor.defaultIntervalSeconds, 2)
        XCTAssertEqual(SystemMonitor().intervalSeconds, 2)
        XCTAssertEqual(SystemMonitor(savedInterval: 0).intervalSeconds, 2, "nothing saved reads as zero")
        XCTAssertEqual(SystemMonitor(savedInterval: 1).intervalSeconds, 1)
        XCTAssertEqual(SystemMonitor(savedInterval: 0.5).intervalSeconds, 0.5)
        XCTAssertEqual(SystemMonitor(savedInterval: -4).intervalSeconds, 2)
    }

    func testProcessListKeepsItsPaceWhenSamplingSlows() {
        func due(_ since: Double, at interval: Double) -> Bool {
            SystemMonitor.processListDue(after: since, interval: interval)
        }
        // A second or less: every third sample, as before.
        XCTAssertFalse(due(2.0, at: 1))
        XCTAssertTrue(due(2.97, at: 1), "samples never land exactly on time")
        XCTAssertFalse(due(0.5, at: 0.25))
        XCTAssertTrue(due(0.74, at: 0.25))
        XCTAssertFalse(due(1.0, at: 0.5))
        XCTAssertTrue(due(1.5, at: 0.5))
        // Two seconds: the second sample (four seconds), not the third (six).
        XCTAssertFalse(due(2.0, at: 2))
        XCTAssertTrue(due(3.98, at: 2))
        // Slower than three seconds: every sample.
        XCTAssertTrue(due(4.9, at: 5))
        XCTAssertFalse(due(2.0, at: 5))
    }
}
