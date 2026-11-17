import Combine
import Foundation
import XCTest

@testable import MacLeanApp

/// The live monitor must do work only for what is actually on screen.
final class LiveVisibilityTests: XCTestCase {
    private typealias Window = LiveVisibility.WindowState

    private let window = Window(isMenuBarItem: false, isVisible: true, isMiniaturized: false, isOnScreen: true)
    private let menuBarItem = Window(isMenuBarItem: true, isVisible: true, isMiniaturized: false, isOnScreen: true)

    private func demand(
        hidden: Bool = false,
        active: Bool = true,
        _ windows: [LiveVisibility.WindowState],
        number: Bool = true
    ) -> LiveDemand {
        LiveVisibility.demand(appHidden: hidden, appActive: active, windows: windows, menuBarShowsNumber: number)
    }

    override func tearDown() async throws {
        await MainActor.run { LiveVisibility.shared.forced = nil }
    }

    // MARK: Who is looking

    func testWindowInFrontGetsEverySample() {
        XCTAssertEqual(demand([window, menuBarItem]), .window)
    }

    func testWindowBehindAnotherAppIsBackground() {
        XCTAssertEqual(demand(active: false, [window, menuBarItem]), .backgroundWindow)
    }

    func testHiddenAppLeavesOnlyTheMenuBarNumber() {
        var ordered = window
        ordered.isVisible = false
        XCTAssertEqual(demand(hidden: true, active: false, [ordered, menuBarItem]), .menuBar)
        // Even a window that still claims to be visible does not count while the app is hidden.
        XCTAssertEqual(demand(hidden: true, active: false, [window, menuBarItem]), .menuBar)
    }

    func testCoveredMinimisedOrClosedWindowDoesNotCount() {
        var covered = window
        covered.isOnScreen = false
        var minimised = window
        minimised.isMiniaturized = true
        var closed = window
        closed.isVisible = false
        for state in [covered, minimised, closed] {
            XCTAssertEqual(demand([state, menuBarItem]), .menuBar)
            XCTAssertEqual(demand([state, menuBarItem], number: false), LiveDemand.none)
        }
    }

    func testIconOnlyMenuBarItemNeedsNoWork() {
        XCTAssertEqual(demand(active: false, [menuBarItem], number: false), LiveDemand.none)
    }

    func testMenuBarHiddenByAFullScreenAppNeedsNoWork() {
        var offScreen = menuBarItem
        offScreen.isOnScreen = false
        XCTAssertEqual(demand(active: false, [offScreen, offScreen]), LiveDemand.none)
    }

    func testNoWindowsAtAllNeedsNoWork() {
        XCTAssertEqual(demand(active: false, []), LiveDemand.none)
    }

    // MARK: The number in the menu bar

    func testMenuBarNumberSlowsDownWithEveryCopyMacOSKeeps() {
        XCTAssertEqual(MenuBarReadout.refreshSeconds(copies: 1), 3)
        XCTAssertEqual(MenuBarReadout.refreshSeconds(copies: 2), 3)
        XCTAssertEqual(MenuBarReadout.refreshSeconds(copies: 5), 5)
        XCTAssertEqual(MenuBarReadout.refreshSeconds(copies: 9), 9)
        XCTAssertEqual(MenuBarReadout.refreshSeconds(copies: 40), 10)
    }

    func testMenuBarText() {
        var snapshot = MetricsSnapshot()
        snapshot.cpu.user = 0.123
        snapshot.cpu.system = 0.05
        snapshot.memory.total = 16_000_000_000
        snapshot.memory.appMemory = 8_000_000_000
        XCTAssertEqual(MenuBarReadout.text(.cpu, snapshot), "17%")
        XCTAssertEqual(MenuBarReadout.text(.memory, snapshot), "50%")
        XCTAssertEqual(MenuBarReadout.text(.icon, snapshot), "")
    }

    // MARK: The monitor obeys

    /// Counts change notices without capturing a mutable local in a closure.
    private final class Counter: @unchecked Sendable {
        var value = 0
    }

    @MainActor
    private func wait(upTo seconds: Double, until condition: () -> Bool) async {
        let deadline = Date().addingTimeInterval(seconds)
        while !condition(), Date() < deadline {
            try? await Task.sleep(nanoseconds: 50_000_000)
        }
    }

    @MainActor
    func testNothingOnScreenMeansNoSamplingAndNoNotices() async {
        LiveVisibility.shared.forced = LiveDemand.none
        let monitor = SystemMonitor()
        monitor.intervalSeconds = 0.25
        let notices = Counter()
        let watch = monitor.objectWillChange.sink { notices.value += 1 }
        defer { watch.cancel() }
        monitor.start()
        try? await Task.sleep(nanoseconds: 1_200_000_000)
        XCTAssertEqual(notices.value, 0)
        XCTAssertTrue(monitor.cpuHistory.isEmpty)
        XCTAssertEqual(monitor.latest.processCount, 0, "no sample may be taken while nothing shows the numbers")

        // A window appears: the loop wakes at once, without waiting out a timer.
        LiveVisibility.shared.forced = .window
        await wait(upTo: 3) { monitor.cpuHistory.count >= 2 }
        XCTAssertGreaterThanOrEqual(monitor.cpuHistory.count, 2)
        XCTAssertGreaterThan(notices.value, 0)
        XCTAssertGreaterThan(monitor.latest.processCount, 0)
        monitor.stop()
    }

    /// A view told about a sample may be worked out at once, in the middle
    /// of the notice (the notice goes out inside a transaction). So the
    /// sample must be in place by then, and so must whatever the stores fed
    /// from `snapshotUpdates` make of it: a view used to be able to read the
    /// sample before, and keep showing it.
    @MainActor
    func testASampleIsInPlaceBeforeTheViewsAreToldOfIt() async {
        LiveVisibility.shared.forced = .window
        let monitor = SystemMonitor()
        monitor.intervalSeconds = 0.25
        let updates = Counter()
        let notices = Counter()
        let stale = Counter()
        let fed = monitor.snapshotUpdates.sink { _ in updates.value += 1 }
        let watch = monitor.objectWillChange.sink {
            MainActor.assumeIsolated {
                notices.value += 1
                // The newest sample, its place in the history, and the stores' turn with it.
                if monitor.latest.processCount == 0 || monitor.cpuHistory.count < notices.value || updates.value < notices.value {
                    stale.value += 1
                }
            }
        }
        defer {
            fed.cancel()
            watch.cancel()
        }
        monitor.start()
        await wait(upTo: 4) { notices.value >= 3 }
        monitor.stop()
        XCTAssertGreaterThanOrEqual(notices.value, 3)
        XCTAssertEqual(stale.value, 0, "a notice went out before its sample was in place")
    }

    @MainActor
    func testWindowBehindAnotherAppIsRefreshedRarelyButSampledFully() async {
        LiveVisibility.shared.forced = .backgroundWindow
        let monitor = SystemMonitor()
        monitor.intervalSeconds = 0.25
        let notices = Counter()
        let watch = monitor.objectWillChange.sink { notices.value += 1 }
        defer { watch.cancel() }
        monitor.start()
        await wait(upTo: 4) { monitor.cpuHistory.count >= 5 }
        XCTAssertGreaterThanOrEqual(monitor.cpuHistory.count, 5, "sampling carries on at the full rate")
        // Five samples at 0.25 s take well under one background refresh period.
        XCTAssertLessThanOrEqual(notices.value, 2)

        // Coming to the front shows what was held back, straight away.
        let before = notices.value
        LiveVisibility.shared.forced = .window
        XCTAssertGreaterThan(notices.value, before)
        monitor.stop()
    }

    @MainActor
    func testMenuBarNumberAloneKeepsNoHistory() async {
        LiveVisibility.shared.forced = .menuBar
        let monitor = SystemMonitor()
        monitor.intervalSeconds = 0.25
        let notices = Counter()
        let watch = monitor.objectWillChange.sink { notices.value += 1 }
        defer { watch.cancel() }
        monitor.start()
        await wait(upTo: 3) { monitor.latest.processCount > 0 }
        XCTAssertGreaterThan(monitor.latest.processCount, 0, "the number in the menu bar still needs a sample")
        XCTAssertTrue(monitor.cpuHistory.isEmpty)
        XCTAssertEqual(notices.value, 0)
        monitor.stop()
    }

    @MainActor
    func testProcessListIsFetchedOnlyWhileSomethingReadsIt() async {
        LiveVisibility.shared.forced = .window
        let monitor = SystemMonitor()
        monitor.intervalSeconds = 0.25
        monitor.start()
        await wait(upTo: 3) { monitor.cpuHistory.count >= 5 }
        XCTAssertTrue(monitor.cachedProcesses.isEmpty, "nobody asked for the process list")

        _ = monitor.processes
        await wait(upTo: 5) { !monitor.cachedProcesses.isEmpty }
        let list = monitor.cachedProcesses
        XCTAssertFalse(list.isEmpty)
        XCTAssertTrue(list.contains { $0.pid == getpid() }, "this test process must be in the list")
        monitor.stop()
    }

    // MARK: Sampler

    func testDiskSpaceStaysSteadyBetweenCapacityReads() async {
        let sampler = MetricsSampler()
        let first = await sampler.sample()
        let second = await sampler.sample()
        XCTAssertGreaterThan(first.disk.total, 0)
        XCTAssertGreaterThan(first.disk.available, 0)
        XCTAssertLessThanOrEqual(second.disk.available, second.disk.total)
        // The second reading follows the free-block count from the first; two
        // readings a moment apart cannot differ by gigabytes.
        XCTAssertLessThan(abs(second.disk.available - first.disk.available), 2_000_000_000)
        XCTAssertLessThan(abs(second.disk.availableImportant - first.disk.availableImportant), 2_000_000_000)
    }
}
