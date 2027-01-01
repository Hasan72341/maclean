import XCTest

@testable import MacLeanApp

/// What the screens outside the Monitor draw live: the readings behind them
/// and what decides when a view is rebuilt.
final class SectionLiveTests: XCTestCase {
    private func process(_ pid: Int32, _ name: String, cpu: Double = 0, memory: Int64 = 0, user: String = "me") -> ProcessSample {
        ProcessSample(pid: pid, cpu: cpu, memory: memory, user: user, name: name)
    }

    private func app(_ pid: Int32, _ name: String, memory: Int64 = 0, cpu: Double = 0, regular: Bool = true, active: Bool = false, arch: String = "arm64") -> AppsRunning {
        AppsRunning(
            pid: pid, name: name, bundleID: "test.\(name)", path: "/Applications/\(name).app",
            isActive: active, isHidden: false, isRegular: regular, launched: nil, arch: arch, memory: memory, cpu: cpu
        )
    }

    // MARK: Running apps

    @MainActor
    func testWhatAnAppUsesDoesNotCountAsAChange() {
        let before = [app(1, "Notes", memory: 100, cpu: 1), app(2, "Mail", memory: 50)]
        let after = [app(1, "Notes", memory: 140, cpu: 9), app(2, "Mail", memory: 60, cpu: 3)]
        XCTAssertEqual(AppsStore.change(from: before, to: after), .none)
    }

    @MainActor
    func testAListOnlyOutOfOrderIsToldApartFromOneWithOtherApps() {
        let before = [app(1, "Notes", memory: 100), app(2, "Mail", memory: 50)]
        XCTAssertEqual(AppsStore.change(from: before, to: [app(2, "Mail", memory: 120), app(1, "Notes", memory: 100)]), .order)
        XCTAssertEqual(AppsStore.change(from: before, to: [app(1, "Notes", memory: 100)]), .apps, "one quit")
        XCTAssertEqual(AppsStore.change(from: before, to: before + [app(3, "Maps")]), .apps, "one started")
        XCTAssertEqual(
            AppsStore.change(from: before, to: [app(1, "Notes", memory: 100, active: true), app(2, "Mail", memory: 50)]), .apps,
            "one came to the front"
        )
        XCTAssertEqual(AppsStore.change(from: [], to: []), .none)
    }

    func testTotalsCountTheAppsWithADockIconApartFromTheRest() {
        let totals = AppsRunningTotals([
            app(1, "Notes", memory: 300, cpu: 2),
            app(2, "Mail", memory: 500, cpu: 1.5, arch: "x86_64"),
            app(3, "Agent", memory: 900, cpu: 40, regular: false),
            app(4, "Helper", memory: 10, regular: false, arch: "x86_64"),
        ])
        XCTAssertEqual(totals.regular, 2)
        XCTAssertEqual(totals.background, 2)
        XCTAssertEqual(totals.memory, 800)
        XCTAssertEqual(totals.cpu, 3.5, accuracy: 0.0001)
        XCTAssertEqual(totals.intel, 2)
        XCTAssertEqual(totals.peakMemory, 500, "a background agent does not set the length of the bars")
        XCTAssertEqual(AppsRunningTotals([]), AppsRunningTotals())
    }

    func testProcessorShareBetweenTwoReadings() {
        XCTAssertEqual(AppsProbe.percent(cpu: 1_500, since: 1_000, at: 3_000, from: 2_000), 50, accuracy: 0.0001)
        XCTAssertEqual(AppsProbe.percent(cpu: 5_000, since: 1_000, at: 3_000, from: 2_000), 400, accuracy: 0.0001, "four cores busy")
        XCTAssertEqual(AppsProbe.percent(cpu: 1_500, since: 1_000, at: 2_000, from: 2_000), 0, "no time has passed")
        XCTAssertEqual(AppsProbe.percent(cpu: 900, since: 1_000, at: 3_000, from: 2_000), 0, "a pid that was reused starts again")
    }

    func testTheKernelAnswersForAProcessOfOurOwn() throws {
        let first = try XCTUnwrap(AppsProbe.usage(getpid()))
        XCTAssertGreaterThan(first.resident, 1_000_000)
        // Burn a little processor time: the count only ever goes up.
        var sum = 0.0
        for index in 0..<2_000_000 { sum += Double(index).squareRoot() }
        XCTAssertGreaterThan(sum, 0)
        let second = try XCTUnwrap(AppsProbe.usage(getpid()))
        XCTAssertGreaterThan(second.cpu, first.cpu)
        XCTAssertNil(AppsProbe.usage(Int32.max), "no such process")
    }

    @MainActor
    func testReadingsAreTakenOnlyWhileTheirSectionIsOnScreen() {
        XCTAssertTrue(AppsStore.isWatched(section: .apps, demand: .window))
        XCTAssertTrue(AppsStore.isWatched(section: .apps, demand: .backgroundWindow))
        XCTAssertFalse(AppsStore.isWatched(section: .apps, demand: .menuBar))
        XCTAssertFalse(AppsStore.isWatched(section: .apps, demand: .none))
        XCTAssertFalse(AppsStore.isWatched(section: .dashboard, demand: .window))

        XCTAssertTrue(PrivacyStore.isWatched(section: .privacy, demand: .window))
        XCTAssertTrue(PrivacyStore.isWatched(section: .privacy, demand: .backgroundWindow))
        XCTAssertFalse(PrivacyStore.isWatched(section: .privacy, demand: .menuBar))
        XCTAssertFalse(PrivacyStore.isWatched(section: .privacy, demand: .none))
        XCTAssertFalse(PrivacyStore.isWatched(section: .apps, demand: .window))
    }

    // MARK: Browsers

    func testABrowserRunsWhenAProcessWasStartedFromItsBundle() {
        let paths = [
            "/sbin/launchd",
            "/Applications/Safari.app/Contents/MacOS/Safari",
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Arc.app/Contents/Frameworks/ArcCore.framework/Helpers/Arc Helper.app/Contents/MacOS/Arc Helper",
        ]
        XCTAssertEqual(PrivacyBrowsers.runningNames(among: paths), ["Safari", "Google Chrome", "Arc"])
        XCTAssertEqual(PrivacyBrowsers.runningNames(among: ["/APPLICATIONS/FIREFOX.APP/CONTENTS/MACOS/firefox"]), ["Firefox"], "whatever the case")
        XCTAssertEqual(PrivacyBrowsers.runningNames(among: ["/usr/bin/safaridriver", "/Applications/Safari Technology.app/Contents/MacOS/x"]), [])
        XCTAssertEqual(PrivacyBrowsers.runningNames(among: []), [])
    }

    @MainActor
    func testEveryRunningProcessIsAskedWhereItWasStartedFrom() throws {
        let paths = PrivacyBrowsers.executablePaths()
        XCTAssertGreaterThan(paths.count, 20)
        XCTAssertTrue(paths.allSatisfy { $0.hasPrefix("/") })
        // This test is one of them.
        let own = try XCTUnwrap(MonitorProbe.executablePath(getpid()))
        XCTAssertTrue(paths.contains(own), own)
    }

    // MARK: A filtered list of processes

    @MainActor
    func testAProcessListIsFilteredOrderedAndCut() {
        let all = [
            process(10, "Safari", cpu: 5, memory: 900),
            process(11, "mds", cpu: 40, memory: 100, user: "root"),
            process(12, "mdworker_shared", cpu: 12, memory: 50),
            process(13, "Notes", cpu: 0.5, memory: 300),
        ]
        func slice(_ query: String = "", mine: Bool = false, order: MonitorRankedProcessBar.Order = .cpu, limit: Int = 150, keep: (@Sendable (ProcessSample) -> Bool)? = nil) -> PerformanceProcessModel.Slice {
            PerformanceProcessModel.slice(of: all, query: query, onlyMine: mine, me: "me", order: order, limit: limit, keep: keep)
        }

        let everything = slice()
        XCTAssertEqual(everything.rows.map(\.pid), [11, 12, 10, 13], "busiest first")
        XCTAssertEqual(everything.matching, 4)
        XCTAssertEqual(everything.cpu, 57.5, accuracy: 0.0001)
        XCTAssertEqual(everything.memory, 1_350)
        XCTAssertEqual(everything.users, 2)

        XCTAssertEqual(slice(order: .memory).rows.map(\.pid), [10, 13, 11, 12])
        XCTAssertEqual(slice(mine: true).rows.map(\.pid), [12, 10, 13])
        XCTAssertEqual(slice("NOTE").rows.map(\.pid), [13], "by name, whatever the case")
        XCTAssertEqual(slice("11").rows.map(\.pid), [11], "by pid, exactly")
        XCTAssertEqual(slice("1").rows, [], "part of a pid matches nothing")

        let cut = slice(limit: 2)
        XCTAssertEqual(cut.rows.map(\.pid), [11, 12])
        XCTAssertEqual(cut.matching, 4, "the totals are of all that match, not of the rows shown")
        XCTAssertEqual(cut.memory, 1_350)

        let indexers = slice(limit: 8) { $0.name.hasPrefix("mds") || $0.name.hasPrefix("mdworker") }
        XCTAssertEqual(indexers.rows.map(\.pid), [11, 12])
        XCTAssertEqual(indexers.matching, 2)
        XCTAssertEqual(slice("zzz"), PerformanceProcessModel.Slice())
    }

    // MARK: The harness

    @MainActor
    func testTheHarnessOpensAScreenOfTheSectionItWasGiven() {
        XCTAssertEqual(SmokeTest.screen(named: "cpu", in: .dashboard), .monitor(.cpuOverview))
        XCTAssertEqual(SmokeTest.screen(named: "snapshots", in: .performance), .performance(.snapshots))
        XCTAssertEqual(SmokeTest.screen(named: "process", in: .dashboard), .monitor(.processDetail(Int(getpid()))))
        XCTAssertEqual(SmokeTest.screen(named: "duplicates", in: .space), .space(.duplicates))
        XCTAssertEqual(SmokeTest.screen(named: "clipboard", in: .privacy), .privacy(.clipboard))
        XCTAssertEqual(SmokeTest.screen(named: "running", in: .apps), .apps(.runningApps))
        XCTAssertNil(SmokeTest.screen(named: "processes", in: .performance), "a Monitor screen is not opened in another section")
        XCTAssertNil(SmokeTest.screen(named: "cpu", in: .settings))
        XCTAssertNil(SmokeTest.screen(named: "nothing", in: .dashboard))
    }
}
