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
            let ops = LiveCanvas.paint(.meter(tint: { _ in .red }, value: { _ in value }), in: slot, from: source)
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

    // MARK: A layer the size of what is in sight

    @MainActor
    func testLayerCoversWhatIsInSightAndAMarginAroundIt() {
        let content = CGRect(x: 0, y: 0, width: 800, height: 43_000)
        func window(_ y: CGFloat) -> CGRect {
            LiveSurfaceView.window(for: CGRect(x: 0, y: y, width: 800, height: 700), in: content, margin: 160)
        }
        XCTAssertEqual(window(10_000), CGRect(x: 0, y: 9_840, width: 800, height: 1_020))
        XCTAssertEqual(window(0), CGRect(x: 0, y: 0, width: 800, height: 1_020), "never above the content")
        XCTAssertEqual(window(42_300), CGRect(x: 0, y: 41_980, width: 800, height: 1_020), "nor below it")
        // A screen shorter than the window: the layer is the screen.
        let short = CGRect(x: 0, y: 0, width: 800, height: 500)
        XCTAssertEqual(LiveSurfaceView.window(for: short, in: short, margin: 160), short)
    }

    @MainActor
    func testLayerIsMovedOnlyWhenScrollingNearsItsEdge() {
        let content = CGRect(x: 0, y: 0, width: 800, height: 43_000)
        let layer = CGRect(x: 0, y: 9_840, width: 800, height: 1_020)
        func covers(_ y: CGFloat) -> Bool {
            LiveSurfaceView.covers(layer, visible: CGRect(x: 0, y: y, width: 800, height: 700), in: content, slack: 32)
        }
        XCTAssertTrue(covers(10_000))
        XCTAssertTrue(covers(10_100), "a short scroll stays inside the margin")
        XCTAssertFalse(covers(10_140))
        XCTAssertTrue(covers(9_880))
        XCTAssertFalse(covers(9_860))
        // At the end of the content there is nothing beyond to keep in hand.
        let last = CGRect(x: 0, y: 41_980, width: 800, height: 1_020)
        XCTAssertTrue(LiveSurfaceView.covers(last, visible: CGRect(x: 0, y: 42_300, width: 800, height: 700), in: content, slack: 32))
    }

    func testOperationsKnowWhatTheyCoverAndCanBeMoved() {
        let rect = CGRect(x: 10, y: 20, width: 40, height: 12)
        XCTAssertEqual(LiveOp.fill(rect, radius: 3, color: .red).reach, rect)
        XCTAssertEqual(LiveOp.arc(in: rect, lineWidth: 6, fraction: 1, color: .red).reach, rect.insetBy(dx: -4, dy: -4), "half the line and a point")
        XCTAssertTrue(LiveOp.text("g", font: .text(12), color: .red, in: rect, align: .leading, fit: .truncate).reach.contains(rect.insetBy(dx: 0, dy: -4)), "tails hang below the line")

        let moved = LiveOp.segment(rect, color: .red, within: CGRect(x: 0, y: 20, width: 100, height: 12), radius: 4).moved(by: CGSize(width: -5, height: -20))
        guard case .segment(let own, _, let within, let radius) = moved else { return XCTFail("still a segment") }
        XCTAssertEqual(own, CGRect(x: 5, y: 0, width: 40, height: 12))
        XCTAssertEqual(within, CGRect(x: -5, y: 0, width: 100, height: 12), "what it is cut to moves with it")
        XCTAssertEqual(radius, 4)
    }

    func testFallbackDrawsInBandsOfSlots() {
        func slot(_ y: CGFloat, height: CGFloat = 20) -> LivePlaced {
            LivePlaced(rect: CGRect(x: 10, y: y, width: 100, height: height), content: .draw { _, _, _ in })
        }
        let bands = LiveBand.split([slot(10), slot(470, height: 30), slot(480), slot(5_000), slot(40, height: 0), slot(.infinity), slot(.greatestFiniteMagnitude)])
        XCTAssertEqual(bands.map(\.id), [0, 1, 10])
        XCTAssertEqual(bands.map(\.items.count), [2, 1, 1], "an empty slot is left out")
        XCTAssertEqual(bands[0].frame, CGRect(x: 10, y: 10, width: 100, height: 490), "a band is as tall as its slots")
        XCTAssertTrue(LiveBand.split([]).isEmpty)
        let viewport = CGRect(x: 0, y: 450, width: 200, height: 60)
        let visibleBands = LiveBand.split([slot(10), slot(470), slot(480), slot(5_000)], visible: viewport)
        XCTAssertEqual(visibleBands.map(\.id), [0, 1])
        XCTAssertEqual(visibleBands.map(\.items.count), [1, 1])
    }

    // MARK: Painters

    @MainActor
    func testPiecesOfALineShareOneBaseline() {
        let big = LiveFont.numeral(26), small = LiveFont.text(11)
        var canvas = LiveCanvas()
        let line = CGRect(x: 10, y: 100, width: 300, height: 40)
        let end = canvas.run([LivePiece("12", big, .red, gap: 4), LivePiece("GB", small, .red)], in: line, onBaselineOf: big)
        let drawn = texts(canvas.ops)
        XCTAssertEqual(drawn.map(\.text), ["12", "GB"])
        let layout = LiveTextLayout.shared
        let (up, down) = layout.metrics(big)
        let baseline = line.midY - (up + down) / 2 + up
        XCTAssertEqual(drawn[1].rect.minY + layout.metrics(small).ascent, baseline, accuracy: 0.01)
        XCTAssertEqual(drawn[1].rect.minX, drawn[0].rect.maxX - 1 + 4, accuracy: 0.01, "the gap follows the first piece")
        XCTAssertEqual(end, drawn[1].rect.maxX - 1, accuracy: 0.01)
        XCTAssertEqual(canvas.width(of: [LivePiece("12", big, .red, gap: 4), LivePiece("GB", small, .red, gap: 9)]), canvas.width(of: "12", font: big) + 4 + canvas.width(of: "GB", font: small), accuracy: 0.01, "the last gap is not counted")

        // Out of room: what does not fit is not begun.
        var narrow = LiveCanvas()
        narrow.run([LivePiece("12", big, .red), LivePiece("GB", small, .red)], in: CGRect(x: 0, y: 0, width: 8, height: 40), onBaselineOf: big)
        XCTAssertEqual(texts(narrow.ops).map(\.text), ["12"])
    }

    @MainActor
    func testStackedBarSharesItsWidthByValue() {
        let bar = CGRect(x: 0, y: 0, width: 100, height: 14)
        func stretches(_ values: [Double], total: Double? = nil) -> [CGRect] {
            var canvas = LiveCanvas()
            let segments = values.map { value in LiveStackedBar.Segment("part", color: .red, value: { _ in value }, text: { _ in "" }) }
            var whole: LiveValue<Double>?
            if let total { whole = { _ in total } }
            LiveStackedBar.paint(segments, total: whole, in: bar, from: source, on: &canvas)
            return canvas.ops.compactMap { op in
                if case .segment(let rect, _, let within, _) = op {
                    XCTAssertEqual(within, bar)
                    return rect
                }
                return nil
            }
        }
        let two = stretches([1, 3])
        XCTAssertEqual(two.count, 2)
        XCTAssertEqual(two[0], CGRect(x: 0, y: 0, width: 25, height: 14))
        XCTAssertEqual(two[1].minX, 26, "a point apart")
        XCTAssertEqual(two[1].maxX, 100, "and never past the end of the bar")
        // Against a whole larger than the parts, the rest of the bar stays empty.
        XCTAssertEqual(stretches([10, 20], total: 100).map(\.width), [10, 20])
        XCTAssertEqual(stretches([0, -4, 5]).count, 1, "nothing is drawn for nothing")
        XCTAssertTrue(stretches([0, 0]).isEmpty)
    }

    @MainActor
    func testStatisticsOfAHistory() {
        let stats = LiveStatsLine.stats([2, 4, 9])
        XCTAssertEqual(stats.map(\.label), ["NOW", "AVG", "MIN", "PEAK"])
        XCTAssertEqual(stats.map(\.value), [9, 5, 2, 9])
        XCTAssertEqual(LiveStatsLine.stats([]).map(\.value), [0, 0, 0, 0])
    }

    @MainActor
    func testChartScaleCanFollowTheReadings() {
        let values: [[Double]] = [[1, 2], [4]]
        XCTAssertEqual(LiveChartSpec(series: []).peak(values, from: source), 4.6, accuracy: 0.0001, "the largest value and some air")
        XCTAssertEqual(LiveChartSpec(series: [], maxValue: 100).peak(values, from: source), 100)
        XCTAssertEqual(LiveChartSpec(series: [], maxValue: 100, liveMax: { _ in 50 }).peak(values, from: source), 50, "the live scale goes first")
        XCTAssertGreaterThan(LiveChartSpec(series: [], liveMax: { _ in 0 }).peak(values, from: source), 0, "never a scale of nothing")
    }

    func testFactsCarryWhatTheSubScreensAreLaidOutFrom() {
        var s = MetricsSnapshot()
        s.memory.total = 16_000
        s.disk.total = 1_000
        s.disk.available = 900
        s.network.interfaces = [NetworkInterfaceSample(name: "en0", rxBytes: 1, txBytes: 2)]
        let facts = LiveShape.Facts(s)
        XCTAssertEqual(facts.memoryTotal, 16_000)
        XCTAssertEqual(facts.diskTotal, 1_000)
        XCTAssertEqual(facts.interfaces, ["en0"])
        XCTAssertEqual(facts.healthLevel, 0)

        // Traffic changes every sample; the list of interfaces does not.
        var busy = s
        busy.network.interfaces[0].rxBytes = 9_000_000
        XCTAssertEqual(LiveShape.Facts(busy), facts)
        busy.network.interfaces.append(NetworkInterfaceSample(name: "utun3", rxBytes: 0, txBytes: 0))
        XCTAssertNotEqual(LiveShape.Facts(busy), facts)

        // A disk filling up takes the score through both of its thresholds.
        var full = s
        full.disk.available = 0
        XCTAssertEqual(LiveShape.Facts(full).healthLevel, 1, "76 of 100")
        full.thermalState = .critical
        full.memory.pressureLevel = 4
        XCTAssertEqual(LiveShape.Facts(full).healthLevel, 2)
    }

    // MARK: Processes

    private func process(_ pid: Int32, _ name: String, cpu: Double = 0, memory: Int64 = 0, user: String = "me") -> ProcessSample {
        ProcessSample(pid: pid, cpu: cpu, memory: memory, user: user, name: name)
    }

    func testProcessListingIsReadWithItsPaddingAndSpacedNames() {
        let output = """
          420  18.3 148684    88 WindowServer
        59628  10.0 2516992   501 Google Chrome He
            1   0.0  22128     0 launchd
        not a process line
        """
        let rows = MetricsSampler.parse(processes: output)
        XCTAssertEqual(rows.map(\.pid), [420, 59628, 1])
        XCTAssertEqual(rows.map(\.short), ["WindowServer", "Google Chrome He", "launchd"], "spaces inside a name are kept")
        XCTAssertEqual(rows.map(\.uid), [88, 501, 0])
        XCTAssertEqual(rows[0].cpu, 18.3)
        XCTAssertEqual(rows[0].memory, 148_684 * 1_024)
    }

    func testProcessIsAskedForItsNameOnceAndAgainWhenItChanges() {
        var asked: [Int32] = []
        var names: [Int32: String] = [10: "Google Chrome Helper (Renderer)", 20: "launchd"]
        let book = ProcessNames(own: 501, name: { pid, _ in
            asked.append(pid)
            return names[pid]
        }, user: { $0 == 501 ? "me" : ($0 == 0 ? "root" : nil) })
        func row(_ pid: Int32, _ short: String, uid: UInt32 = 0) -> ProcessRow {
            ProcessRow(pid: pid, cpu: 1, memory: 2, uid: uid, short: short)
        }

        // 9 and 20 are never due for asking again: they are not ours.
        var list = book.samples(for: [row(20, "launchd"), row(9, "mystery", uid: 77)])
        XCTAssertEqual(list.map(\.name), ["launchd", "mystery"], "with no name to be had, the short one")
        XCTAssertEqual(list.map(\.user), ["root", "77"], "an owner without a name is its number")
        XCTAssertEqual(asked, [20, 9])
        for _ in 0..<20 { list = book.samples(for: [row(20, "launchd"), row(9, "mystery", uid: 77)]) }
        XCTAssertEqual(asked, [20, 9], "asked once")
        XCTAssertEqual(list.map(\.name), ["launchd", "mystery"])

        // It became another program: the kernel's name for it changed.
        names[20] = "sshd"
        XCTAssertEqual(book.samples(for: [row(20, "sshd")]).map(\.name), ["sshd"])
        XCTAssertEqual(asked, [20, 9, 20])
        XCTAssertEqual(book.count, 1, "what has exited is forgotten")

        // Its number is used again by something else with the same short name.
        names[9] = "other"
        XCTAssertEqual(book.samples(for: [row(20, "sshd"), row(9, "mystery", uid: 77)]).map(\.name), ["sshd", "other"])
    }

    func testOurOwnProcessesAreAskedAgainEveryFewListings() {
        var asked = 0
        var title = "node"
        let book = ProcessNames(own: 501, name: { _, readable in
            XCTAssertTrue(readable)
            asked += 1
            return title
        }, user: { _ in "me" })
        let rows = [ProcessRow(pid: 10, cpu: 0, memory: 0, uid: 501, short: "node")]
        XCTAssertEqual(book.samples(for: rows).first?.name, "node")
        // It renames itself without becoming another program.
        title = "claude bg-spare"
        var seen: [String] = []
        for _ in 0..<Int(ProcessNames.askAgainEvery) { seen.append(book.samples(for: rows)[0].name) }
        XCTAssertEqual(seen.last, "claude bg-spare", "noticed within a round of listings")
        XCTAssertLessThanOrEqual(asked, 3, "and not by asking every time")

        // Asked while exiting, it has nothing to say: the name it had stays.
        let quiet = ProcessNames(own: 501, name: { _, _ in asked > 100 ? nil : { asked = 101; return "first" }() }, user: { _ in "me" })
        var last = ""
        for _ in 0..<(2 * Int(ProcessNames.askAgainEvery)) { last = quiet.samples(for: rows)[0].name }
        XCTAssertEqual(last, "first")
    }

    func testTheNameIsTheLastPartOfTheFirstArgument() {
        func first(_ bytes: [UInt8]) -> String? {
            bytes.withUnsafeBufferPointer { ProcessNames.firstArgument(in: $0) }
        }
        func area(padding: Int, _ arguments: [String]) -> [UInt8] {
            var bytes: [UInt8] = [2, 0, 0, 0]
            bytes.append(contentsOf: Array("/Applications/Thing.app/Contents/MacOS/Thing".utf8))
            bytes.append(contentsOf: [UInt8](repeating: 0, count: padding))
            for argument in arguments {
                bytes.append(contentsOf: Array(argument.utf8))
                bytes.append(0)
            }
            return bytes
        }
        XCTAssertEqual(first(area(padding: 4, ["claude bg-spare", "--flag"])), "claude bg-spare")
        XCTAssertEqual(first(area(padding: 1, ["/usr/bin/thing"])), "/usr/bin/thing")
        XCTAssertNil(first(area(padding: 2, [])), "no arguments kept")
        XCTAssertNil(first([1, 0]))
        XCTAssertNil(first([]))

        XCTAssertEqual(ProcessNames.lastPart("/usr/bin/thing"), "thing")
        XCTAssertEqual(ProcessNames.lastPart("-zsh"), "-zsh")
        XCTAssertEqual(ProcessNames.lastPart("Google Chrome Helper (Renderer)"), "Google Chrome Helper (Renderer)")
        XCTAssertEqual(ProcessNames.lastPart("/ends/with/"), "")
    }

    func testEveryRunningProcessGetsANameAndAnOwner() {
        // The real thing: this process is ours, launchd is not.
        let book = ProcessNames()
        let me = ProcessRow(pid: getpid(), cpu: 0, memory: 0, uid: getuid(), short: "xctest")
        let first = ProcessRow(pid: 1, cpu: 0, memory: 0, uid: 0, short: "launchd")
        let list = book.samples(for: [me, first])
        XCTAssertFalse(list[0].name.isEmpty)
        XCTAssertFalse(list[0].name.contains("/"))
        XCTAssertEqual(list[0].user, NSUserName())
        XCTAssertEqual(list[1].name, "launchd")
        XCTAssertEqual(list[1].user, "root")
    }

    func testProcessTableFiltersSortsAndCounts() {
        let list = [
            process(10, "Safari", cpu: 5, memory: 300), process(11, "safaridriver", cpu: 40, memory: 100),
            process(12, "kernel_task", cpu: 9, memory: 900, user: "root"), process(13, "Notes", cpu: 1, memory: 50),
        ]
        func arrange(user: String? = nil, query: String = "", sort: MonitorProcessSort = .cpu, limit: Int? = nil) -> ([Int32], MonitorProcessTable.Totals) {
            let (rows, totals) = MonitorProcessTable.arrange(list, userFilter: user, query: query, sort: sort, limit: limit)
            return (rows.map(\.pid), totals)
        }
        XCTAssertEqual(arrange().0, [11, 12, 10, 13])
        XCTAssertEqual(arrange(sort: .memory).0, [12, 10, 11, 13])
        XCTAssertEqual(arrange(sort: .name).0, [12, 13, 10, 11])
        XCTAssertEqual(arrange(sort: .pid).0, [10, 11, 12, 13])

        let (found, totals) = arrange(query: "SAFARI")
        XCTAssertEqual(found, [11, 10], "the search ignores case")
        XCTAssertEqual(totals.shown, 2)
        XCTAssertEqual(totals.base, 4)
        XCTAssertEqual(totals.cpu, 45)
        XCTAssertEqual(totals.memory, 400)
        XCTAssertEqual(totals.users, 1)
        XCTAssertEqual(arrange(query: "12").0, [12], "a pid is matched whole")
        XCTAssertEqual(arrange(query: "root").0, [12])
        XCTAssertTrue(arrange(query: "nothing like it").0.isEmpty)

        let (mine, own) = arrange(user: "me", limit: 2)
        XCTAssertEqual(mine, [11, 10])
        XCTAssertEqual(own.base, 3, "of this account's processes")
        XCTAssertEqual(own.running, 4, "of everything running")
    }

    func testAccountsAreOrderedByTheMemoryTheyHold() {
        let groups = LiveProcesses.groups(of: [
            process(1, "launchd", cpu: 1, memory: 10, user: "root"), process(2, "a", cpu: 2, memory: 500),
            process(3, "b", cpu: 3, memory: 400), process(4, "c", memory: 10, user: "_www"),
        ])
        XCTAssertEqual(groups.map(\.user), ["me", "_www", "root"], "equal holdings fall back to the name")
        XCTAssertEqual(groups[0].count, 2)
        XCTAssertEqual(groups[0].cpu, 5)
        XCTAssertEqual(groups[0].memory, 900)
        XCTAssertTrue(LiveProcesses.groups(of: []).isEmpty)
    }

    @MainActor
    func testProcessRowSaysWhoOwnsItAndWhetherItIsPicked() {
        let row = CGRect(x: 0, y: 0, width: 600, height: 30)
        func paint(_ process: ProcessSample, picked: Bool = false, highlightCPU: Bool = true) -> [LiveOp] {
            var canvas = LiveCanvas()
            MonitorProcessRow.paint(process, picked: picked, highlightCPU: highlightCPU, in: row, on: &canvas)
            return canvas.ops
        }
        func outlined(_ ops: [LiveOp]) -> Bool {
            ops.contains { if case .outline = $0 { true } else { false } }
        }
        let plain = paint(process(500, "Notes", cpu: 12.5, memory: 2_000_000))
        XCTAssertTrue(outlined(plain), "an empty box to tick")
        XCTAssertEqual(texts(plain).map(\.text).filter { $0 == "Notes" }.count, 1)
        XCTAssertFalse(texts(plain).contains { $0.text == "ROOT" || $0.text == "PROTECTED" })
        XCTAssertTrue(texts(plain).contains { $0.text.hasPrefix("pid 500 · me · ") })

        let picked = paint(process(500, "Notes"), picked: true)
        XCTAssertFalse(outlined(picked))
        XCTAssertTrue(texts(picked).contains { $0.text == "✓" })

        XCTAssertTrue(texts(paint(process(77, "cron", user: "root"))).contains { $0.text == "ROOT" })
        XCTAssertTrue(texts(paint(process(1, "launchd", user: "root"))).contains { $0.text == "PROTECTED" }, "what cannot be quit says so")

        // The figures: CPU and memory, or memory alone.
        XCTAssertNotEqual(
            MonitorProcessRow.figures(process(5, "a", cpu: 3, memory: 4_000), highlightCPU: true),
            MonitorProcessRow.figures(process(5, "a", cpu: 3, memory: 4_000), highlightCPU: false)
        )
        // Every piece of text stays inside the row, however narrow it gets.
        for width in [40.0, 120, 300] {
            var canvas = LiveCanvas()
            let narrow = CGRect(x: 0, y: 0, width: width, height: 30)
            MonitorProcessRow.paint(process(77, "a process with a very long name indeed", user: "root"), picked: false, highlightCPU: true, in: narrow, on: &canvas)
            for text in texts(canvas.ops) {
                XCTAssertGreaterThanOrEqual(text.rect.minX, 0, "at \(width)")
                XCTAssertLessThanOrEqual(text.rect.maxX, width + 0.01, "at \(width)")
            }
        }
    }
}
