import Combine
import MacLeanCore
import XCTest

@testable import MacLeanApp

/// What keeps MacLean cheap while it sits in the menu bar: an item that is
/// redrawn only for a change that shows, a panel whose rows are settled from
/// a list, and surfaces that draw nothing in a window nobody can see.
final class MenuBarTests: XCTestCase {
    private func sample(cpu: Double = 0.10, memory: Double = 0.50, free: Int64 = 20_000_000_000) -> MetricsSnapshot {
        var s = MetricsSnapshot()
        s.cpu.user = cpu
        s.memory.total = 16_000_000_000
        s.memory.appMemory = Int64(16_000_000_000 * memory)
        s.disk.total = 500_000_000_000
        s.disk.available = free
        s.processCount = 400
        return s
    }

    private final class Counter: @unchecked Sendable {
        var count = 0
    }

    // MARK: The number

    func testTheNumberIsTakenFromTheReadingItStandsFor() {
        let s = sample(cpu: 0.123, memory: 0.5, free: 21_000_000_000)
        XCTAssertEqual(MenuBarReadout.value(.cpu, s), 12.3, accuracy: 0.0001)
        XCTAssertEqual(MenuBarReadout.value(.memory, s), 50, accuracy: 0.0001)
        XCTAssertEqual(MenuBarReadout.value(.free, s), 21_000_000_000)
        XCTAssertEqual(MenuBarReadout.value(.icon, s), 0)
        var purgeable = s
        purgeable.disk.availableImportant = 30_000_000_000
        XCTAssertEqual(MenuBarReadout.value(.free, purgeable), 30_000_000_000, "what the Finder would call free, when macOS says")
    }

    func testAChangeShowsAtFivePointsOrAFiftiethOfTheFreeSpace() {
        XCTAssertFalse(MenuBarReadout.isNoticeable(.cpu, from: 10, to: 14.9))
        XCTAssertTrue(MenuBarReadout.isNoticeable(.cpu, from: 10, to: 15))
        XCTAssertTrue(MenuBarReadout.isNoticeable(.cpu, from: 30, to: 24), "down as well as up")
        XCTAssertFalse(MenuBarReadout.isNoticeable(.memory, from: 64, to: 66))
        XCTAssertTrue(MenuBarReadout.isNoticeable(.memory, from: 64, to: 70))
        XCTAssertFalse(MenuBarReadout.isNoticeable(.free, from: 20e9, to: 19.7e9))
        XCTAssertTrue(MenuBarReadout.isNoticeable(.free, from: 20e9, to: 19.5e9))
        XCTAssertTrue(MenuBarReadout.isNoticeable(.free, from: 20e9, to: 20.5e9))
        XCTAssertFalse(MenuBarReadout.isNoticeable(.icon, from: 0, to: 100), "an icon has no number to move")
    }

    func testARedrawKeepsItsPaceAndASmallChangeWaitsFarLonger() {
        XCTAssertFalse(MenuBarReadout.redraws(noticeable: true, after: 2, pace: 3))
        XCTAssertTrue(MenuBarReadout.redraws(noticeable: true, after: 2.95, pace: 3), "samples never land on the second")
        XCTAssertFalse(MenuBarReadout.redraws(noticeable: true, after: 8, pace: 9), "a Mac with many Spaces")
        XCTAssertFalse(MenuBarReadout.redraws(noticeable: false, after: 3, pace: 3))
        XCTAssertFalse(MenuBarReadout.redraws(noticeable: false, after: MenuBarReadout.settleSeconds - 1, pace: 3))
        XCTAssertTrue(MenuBarReadout.redraws(noticeable: false, after: MenuBarReadout.settleSeconds, pace: 3))
        XCTAssertGreaterThanOrEqual(MenuBarReadout.settleSeconds, 60, "a small change that showed at once would be a redraw with every sample")
    }

    @MainActor
    func testTheItemIsRedrawnForAChangeThatShowsAndForNothingElse() {
        let settings = MenuBarSettings.shared
        let chosen = settings.labelStyle
        settings.labelStyle = .cpu
        defer { settings.labelStyle = chosen }

        let readout = MenuBarReadout()
        let redraws = Counter()
        let watch = readout.objectWillChange.sink { redraws.count += 1 }
        defer { watch.cancel() }
        let pace = readout.refreshSeconds
        let settle = MenuBarReadout.settleSeconds

        readout.offer(sample(cpu: 0.10), at: 1_000)
        XCTAssertEqual(readout.shown.text, "10%")
        XCTAssertEqual(readout.shown.style, .cpu)
        XCTAssertEqual(redraws.count, 1)

        readout.offer(sample(cpu: 0.10), at: 1_000 + pace)
        readout.offer(sample(cpu: 0.12), at: 1_000 + 2 * pace)
        XCTAssertEqual(redraws.count, 1, "the same number, and one too close to tell apart")
        XCTAssertEqual(readout.shown.text, "10%")

        readout.offer(sample(cpu: 0.30), at: 1_000 + 2 * pace + 1)
        XCTAssertEqual(readout.shown.text, "30%", "a change that shows is shown at the next sample")
        XCTAssertEqual(redraws.count, 2)

        readout.offer(sample(cpu: 0.60), at: 1_000 + 2 * pace + 2)
        XCTAssertEqual(readout.shown.text, "30%", "but never sooner than the pace allows")
        let shownAt = 1_000 + 2 * pace + 1
        readout.offer(sample(cpu: 0.60), at: shownAt + pace)
        XCTAssertEqual(readout.shown.text, "60%")
        XCTAssertEqual(redraws.count, 3)

        readout.offer(sample(cpu: 0.62), at: shownAt + pace + settle - 1)
        XCTAssertEqual(readout.shown.text, "60%")
        readout.offer(sample(cpu: 0.62), at: shownAt + pace + settle)
        XCTAssertEqual(readout.shown.text, "62%", "a small change is shown in the end")
        XCTAssertEqual(redraws.count, 4)

        // Another number is chosen: shown at once, whatever the pace.
        settings.labelStyle = .memory
        readout.offer(sample(cpu: 0.62, memory: 0.5), at: shownAt + pace + settle + 0.5)
        XCTAssertEqual(readout.shown.style, .memory)
        XCTAssertEqual(readout.shown.text, "50%")
        XCTAssertEqual(redraws.count, 5)

        settings.labelStyle = .icon
        readout.offer(sample(), at: shownAt + pace + settle + 1)
        XCTAssertEqual(readout.shown.text, "")
        for step in 1...20 { readout.offer(sample(cpu: Double(step) / 20), at: shownAt + pace + settle + 1 + Double(step) * 10) }
        XCTAssertEqual(redraws.count, 6, "an item that is only an icon is never redrawn for a sample")
    }

    @MainActor
    func testTheFirstReadingIsShownWithoutWaiting() {
        let settings = MenuBarSettings.shared
        let chosen = settings.labelStyle
        settings.labelStyle = .cpu
        defer { settings.labelStyle = chosen }

        let readout = MenuBarReadout()
        readout.offer(MetricsSnapshot(), at: 50)
        XCTAssertEqual(readout.shown.text, "0%", "nothing has been read yet")
        readout.offer(sample(cpu: 0.02), at: 50.5)
        XCTAssertEqual(readout.shown.text, "2%", "the first reading replaces the placeholder at once")
    }

    // MARK: The protection agent

    func testAnAnswerLikeTheLastOneIsNoNews() {
        let scanned = Date(timeIntervalSince1970: 1_700_000_000)
        func status(alerts: Int = 0, scanned: Date? = scanned) -> MonitorStatus {
            MonitorStatus(running: true, watchedPaths: ["/Users/me/Downloads"], alertCount: alerts, corpusVersion: "7", lastScan: scanned, error: nil)
        }
        XCTAssertEqual(status(), status())
        XCTAssertNotEqual(status(), status(alerts: 1))
        XCTAssertNotEqual(status(), status(scanned: scanned.addingTimeInterval(60)))
    }

    // MARK: The panel

    func testTheBusiestAppsComeFirst() {
        func process(_ pid: Int32, _ cpu: Double) -> ProcessSample {
            ProcessSample(pid: pid, cpu: cpu, memory: 1, user: "me", name: "p\(pid)")
        }
        let list = [process(40, 3), process(10, 50), process(30, 12), process(20, 12), process(50, 0)]
        XCTAssertEqual(MenuBarBusiestApps.busiest(list).map(\.pid), [10, 20, 30], "equally busy ones keep the order of their pids")
        XCTAssertEqual(MenuBarBusiestApps.busiest(list, count: 1).map(\.pid), [10])
        XCTAssertEqual(MenuBarBusiestApps.busiest(Array(list.prefix(2))).map(\.pid), [10, 40])
        XCTAssertEqual(MenuBarBusiestApps.busiest([]), [])
    }

    func testTheBatteryIconFollowsItsCharge() {
        func facts(_ percent: Int?, design: Int? = 5_000, full: Int? = 4_500) -> LiveShape.Facts {
            var s = MetricsSnapshot()
            s.battery = percent.map {
                BatterySample(percent: $0, isCharging: false, onAC: false, minutesRemaining: nil, cycleCount: nil, designCapacity: design, maxCapacity: full, temperatureC: nil, condition: nil)
            }
            return LiveShape.Facts(s)
        }
        XCTAssertEqual(facts(5).batteryBand, 0)
        XCTAssertEqual(facts(20).batteryBand, 0)
        XCTAssertEqual(facts(21).batteryBand, 1)
        XCTAssertEqual(facts(50).batteryBand, 1)
        XCTAssertEqual(facts(51).batteryBand, 2)
        XCTAssertEqual(facts(nil).batteryBand, 2)
        XCTAssertTrue(facts(80).batteryHasHealth)
        XCTAssertFalse(facts(80, design: nil).batteryHasHealth)
        XCTAssertFalse(facts(nil).batteryHasHealth)
        XCTAssertNotEqual(facts(20), facts(21), "the icon changes: the row is laid out again")
        XCTAssertEqual(facts(60), facts(90), "the charge alone is drawn live and lays nothing out")
    }

    // MARK: Windows nobody can see

    func testNothingIsDrawnInAWindowThatIsClosedOrMinimised() {
        XCTAssertTrue(LiveSurfaceView.shows(windowVisible: true, miniaturized: false))
        XCTAssertFalse(LiveSurfaceView.shows(windowVisible: false, miniaturized: false), "closed, or its app hidden")
        XCTAssertFalse(LiveSurfaceView.shows(windowVisible: true, miniaturized: true))
        XCTAssertFalse(LiveSurfaceView.shows(windowVisible: false, miniaturized: true))
    }

    func testOnlyAWindowThatIsClosedOrHiddenGivesItsPicturesBack() {
        XCTAssertFalse(LiveSurfaceView.keepsPictures(windowVisible: false, miniaturized: false), "closed, or its app hidden")
        XCTAssertTrue(LiveSurfaceView.keepsPictures(windowVisible: false, miniaturized: true), "it animates back with what it held")
        XCTAssertTrue(LiveSurfaceView.keepsPictures(windowVisible: true, miniaturized: false))
        XCTAssertGreaterThan(LiveSurfaceView.releaseSeconds, 0, "a window closed and opened again at once keeps its layer")
    }

    func testASurfaceBackInAShowingWindowOwesAFrameUntilItHasOne() {
        XCTAssertFalse(LiveSurfaceView.owesFrame(stale: false, layerHidden: false, holdsPictures: true), "drawn and up to date")
        XCTAssertTrue(LiveSurfaceView.owesFrame(stale: true, layerHidden: false, holdsPictures: true), "a sample came while it was away")
        XCTAssertTrue(LiveSurfaceView.owesFrame(stale: false, layerHidden: true, holdsPictures: true))
        XCTAssertTrue(LiveSurfaceView.owesFrame(stale: false, layerHidden: false, holdsPictures: false), "its pictures were given back, or a frame was refused")
        XCTAssertGreaterThan(LiveSurfaceView.secondLookSeconds, 0)
        XCTAssertLessThan(LiveSurfaceView.secondLookSeconds, LiveSurfaceView.releaseSeconds, "looked at again before it could be let go")
        XCTAssertGreaterThan(LiveSurfaceView.retries, 0)
    }
}
