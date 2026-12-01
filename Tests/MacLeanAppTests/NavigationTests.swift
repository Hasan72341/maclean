import AppKit
import Combine
import XCTest

@testable import MacLeanApp

/// Getting around: every screen can be found by name, the sidebar lists a
/// section's main pages, and Back returns to wherever the window was.
final class NavigationTests: XCTestCase {
    // MARK: The catalog

    func testEveryScreenIsListedOnceUnderItsOwnTitle() {
        let all = NavCatalog.all
        XCTAssertEqual(Set(all.map(\.id)).count, all.count, "a screen listed twice")
        XCTAssertGreaterThan(all.count, 120)
        for destination in all {
            XCTAssertFalse(destination.title.isEmpty, destination.id)
            if let route = destination.route {
                XCTAssertEqual(destination.title, route.title, "the name searched for is the name the screen shows")
                XCTAssertEqual(NavCatalog.destination(for: route), destination)
            } else {
                XCTAssertEqual(destination.title, destination.section.title)
                XCTAssertFalse(destination.pinned, "a section is in the sidebar already")
            }
        }
        for section in AppSection.allCases {
            XCTAssertEqual(all.filter { $0.section == section && $0.route == nil }.count, 1, section.title)
            let titles = all.filter { $0.section == section }.map(\.title)
            XCTAssertEqual(Set(titles).count, titles.count, "two screens of \(section.title) with one name")
        }
    }

    func testEveryIconIsASymbolTheSystemHas() {
        for destination in NavCatalog.all {
            XCTAssertNotNil(
                NSImage(systemSymbolName: destination.icon, accessibilityDescription: nil),
                "\(destination.title): no symbol named \(destination.icon)"
            )
        }
    }

    func testEverySectionListsAHandfulOfPagesInTheSidebar() {
        for section in AppSection.allCases {
            let pinned = NavCatalog.pinned(in: section)
            XCTAssertGreaterThanOrEqual(pinned.count, 5, section.title)
            XCTAssertLessThanOrEqual(pinned.count, 8, "\(section.title): a list to read at a glance, not another menu")
            XCTAssertTrue(pinned.allSatisfy { $0.section == section && $0.route != nil })
        }
    }

    // MARK: Search

    private func found(_ query: String) -> [String] {
        NavCatalog.search(query).map { "\($0.section.title)/\($0.title)" }
    }

    func testAFewLettersFindAScreenWhereverItLives() {
        XCTAssertEqual(found("dns").first, "Performance/Flush DNS Cache")
        XCTAssertEqual(found("flush").first, "Performance/Flush DNS Cache")
        XCTAssertEqual(found("wifi").first, "Privacy/Wi-Fi Networks", "typed without its hyphen")
        XCTAssertEqual(found("wi-fi").first, "Privacy/Wi-Fi Networks")
        XCTAssertEqual(found("fda").first, "Settings/Full Disk Access", "by its initials")
        XCTAssertEqual(found("space lens").first, "Space & Files/Space Lens")
        XCTAssertEqual(found("lens").first, "Space & Files/Space Lens")
        XCTAssertEqual(found("uninstall").first, "Applications/Applications", "by what it is for")
        XCTAssertEqual(found("SHORTCUTS").first, "Settings/Keyboard Shortcuts", "whatever the case")
        XCTAssertEqual(found("  duplicates ").first, "Space & Files/Duplicates")
        XCTAssertEqual(found("virus").first, "Protection/Protection")
        XCTAssertEqual(found("malware").first, "Protection/Malware Corpus", "a name comes before another word for a screen")
    }

    func testAScreenThatExistsInSeveralSectionsIsOfferedInEach() {
        // "tra" also starts Unused Translations; both Trash screens still lead.
        XCTAssertEqual(Array(found("tra").prefix(2)), ["Cleanup/Trash Bins", "Space & Files/Trash"])
        XCTAssertTrue(found("tra").prefix(4).contains("Protection/Mail Trash"))
        XCTAssertEqual(Array(found("trash").prefix(3)), ["Space & Files/Trash", "Cleanup/Trash Bins", "Protection/Mail Trash"], "the very name typed comes first")
        let login = found("login")
        XCTAssertEqual(login.first, "Performance/Login Items")
        XCTAssertTrue(login.contains("Applications/Launch Items"), "found by another name for it")
    }

    func testTheNameComesBeforeAKeywordAndASectionBeforeItsPages() {
        let memory = found("memory")
        XCTAssertEqual(Array(memory.prefix(2)), ["Dashboard/Memory", "Performance/Memory"])
        XCTAssertLessThan(memory.firstIndex(of: "Dashboard/Memory Pressure")!, memory.firstIndex(of: "Performance/Free Up RAM")!)
        let protection = found("protection")
        XCTAssertEqual(protection.first, "Protection/Protection")
        XCTAssertTrue(protection.contains("Protection/Findings"), "a section's name lists what is in it")
        XCTAssertFalse(protection.contains("Cleanup/Scan Results"))
    }

    func testEveryWordTypedMustMatch() {
        XCTAssertEqual(found("large files").first, "Cleanup/Large Files")
        XCTAssertTrue(found("large").contains("Applications/Large Apps"))
        XCTAssertFalse(found("large files").contains("Applications/Large Apps"))
        XCTAssertEqual(found("zzzz"), [])
        XCTAssertEqual(found(""), [])
        XCTAssertEqual(found(" - "), [])
        XCTAssertLessThanOrEqual(NavCatalog.search("a", limit: 5).count, 5)
    }

    func testWordsAreComparedWithoutCaseAccentsOrPunctuation() {
        XCTAssertEqual(NavCatalog.words("Wi-Fi & Co."), ["wi", "fi", "co"])
        XCTAssertEqual(NavCatalog.words("Large & Old Files"), ["large", "old", "files"])
        XCTAssertEqual(NavCatalog.words("Café"), ["cafe"])
        XCTAssertEqual(NavCatalog.words("  "), [])
    }

    @MainActor
    func testBeforeAnythingIsTypedTheListIsWhereYouWereAndThenTheSections() {
        let cpu = NavCatalog.destination(for: .monitor(.cpuOverview))!
        let space = NavCatalog.all.first { $0.section == .space && $0.route == nil }!
        let empty = QuickOpen.rows(for: "", recents: [])
        XCTAssertEqual(empty.recentCount, 0)
        XCTAssertEqual(empty.rows.map(\.title), AppSection.allCases.map(\.title))

        let listed = QuickOpen.rows(for: "  ", recents: [cpu, space])
        XCTAssertEqual(listed.recentCount, 2)
        XCTAssertEqual(Array(listed.rows.prefix(2)), [cpu, space])
        XCTAssertEqual(listed.rows.count, 2 + AppSection.allCases.count - 1, "a section among the recent ones is not listed again")

        let typed = QuickOpen.rows(for: "dns", recents: [cpu])
        XCTAssertEqual(typed.recentCount, 0)
        XCTAssertEqual(typed.rows.first?.title, "Flush DNS Cache")
    }

    // MARK: Back, forward and up

    @MainActor
    func testCrossSectionMovesPublishOnceAndIgnoreRepeatedDestination() {
        let nav = Navigator()
        var updates = 0
        let observation = nav.objectWillChange.sink { updates += 1 }
        defer { observation.cancel() }

        nav.go(.protection, .protection(.profiles))
        XCTAssertEqual(updates, 1)
        nav.go(.protection, .protection(.profiles))
        XCTAssertEqual(updates, 1)
        nav.back()
        XCTAssertEqual(updates, 2)
        nav.forward()
        XCTAssertEqual(updates, 3)
        XCTAssertEqual(nav.location, .init(section: .protection, path: [.protection(.profiles)]))
    }

    @MainActor
    func testBackReturnsToWhereTheWindowWasEvenInAnotherSection() {
        let nav = Navigator()
        XCTAssertFalse(nav.canGoBack)
        XCTAssertFalse(nav.canGoForward)
        nav.back()
        XCTAssertEqual(nav.location, .init(section: .dashboard))

        nav.push(.monitor(.cpuOverview))
        nav.go(.space, .space(.duplicates))
        XCTAssertEqual(nav.backTarget?.title, "CPU")
        XCTAssertEqual(nav.history.count, 3)

        nav.back()
        XCTAssertEqual(nav.location, .init(section: .dashboard, path: [.monitor(.cpuOverview)]))
        XCTAssertEqual(nav.forwardTarget?.title, "Duplicates")
        nav.back()
        XCTAssertEqual(nav.location, .init(section: .dashboard))
        XCTAssertFalse(nav.canGoBack)

        nav.forward()
        nav.forward()
        XCTAssertEqual(nav.location, .init(section: .space, path: [.space(.duplicates)]))
        XCTAssertFalse(nav.canGoForward)
        nav.forward()
        XCTAssertEqual(nav.history.count, 3, "travelling adds nothing")
    }

    @MainActor
    func testASectionPickedInTheSidebarIsAPlaceToComeBackFrom() {
        let nav = Navigator()
        nav.push(.monitor(.memoryOverview))
        nav.section = .apps
        XCTAssertEqual(nav.history.count, 3)
        nav.section = .apps
        XCTAssertEqual(nav.history.count, 3, "the same place again is no move")
        nav.section = .dashboard
        XCTAssertEqual(nav.path, [.monitor(.memoryOverview)], "a section is shown where it was left")
        XCTAssertEqual(nav.backTarget, .init(section: .apps))
    }

    @MainActor
    func testAMoveMadeAfterGoingBackDropsWhatLayAhead() {
        let nav = Navigator()
        nav.push(.monitor(.cpuOverview))
        nav.push(.monitor(.cores))
        nav.back()
        nav.back()
        nav.go(.settings)
        XCTAssertFalse(nav.canGoForward)
        XCTAssertEqual(nav.history, [.init(section: .dashboard), .init(section: .settings)])
    }

    @MainActor
    func testGoingUpToTheScreenThisOneWasOpenedFromIsAStepBack() {
        let nav = Navigator()
        nav.push(.apps(.allApps))
        nav.push(.apps(.unusedApps))
        XCTAssertTrue(nav.canGoUp)
        nav.pop()
        XCTAssertEqual(nav.path, [.apps(.allApps)])
        XCTAssertEqual(nav.history.count, 3)
        XCTAssertEqual(nav.backTarget, .init(section: .dashboard), "not back into the screen just left")
        XCTAssertEqual(nav.forwardTarget?.title, Route.apps(.unusedApps).title)
        nav.popToRoot()
        XCTAssertFalse(nav.canGoBack)
        XCTAssertFalse(nav.canGoUp)
        nav.pop()
        XCTAssertEqual(nav.location, .init(section: .dashboard))
    }

    @MainActor
    func testGoingUpFromAScreenOpenedByNameLeavesItAStepBehind() {
        let nav = Navigator()
        nav.section = .cleanup
        nav.open(NavCatalog.destination(for: .performance(.flushDNS))!)
        XCTAssertEqual(nav.location, .init(section: .performance, path: [.performance(.flushDNS)]))
        nav.pop()
        XCTAssertEqual(nav.location, .init(section: .performance))
        XCTAssertEqual(nav.backTarget?.title, "Flush DNS Cache")

        nav.push(.performance(.maintenance))
        nav.push(.performance(.flushDNS))
        nav.pop(toIndex: -1)
        XCTAssertEqual(nav.location, .init(section: .performance))
        XCTAssertEqual(nav.backTarget?.title, "Flush DNS Cache", "two screens up is a move of its own")
        nav.push(.performance(.maintenance))
        nav.push(.performance(.flushDNS))
        nav.pop(toIndex: 0)
        XCTAssertEqual(nav.path, [.performance(.maintenance)])
        XCTAssertEqual(nav.forwardTarget?.title, "Flush DNS Cache")
    }

    @MainActor
    func testOpeningAPageReplacesWhatWasOpenInItsSection() {
        let nav = Navigator()
        nav.go(.space, .space(.lensHome))
        nav.push(.space(.duplicates))
        nav.open(NavCatalog.destination(for: .space(.downloads))!)
        XCTAssertEqual(nav.path, [.space(.downloads)])
        nav.open(NavCatalog.all.first { $0.section == .space && $0.route == nil }!)
        XCTAssertEqual(nav.path, [])
        nav.back()
        XCTAssertEqual(nav.path, [.space(.downloads)])
        nav.back()
        XCTAssertEqual(nav.path, [.space(.lensHome), .space(.duplicates)], "back to the screens as they were")
    }

    @MainActor
    func testTheHistoryIsKeptToALength() {
        let nav = Navigator()
        for step in 0..<(Navigator.historyLimit * 2) {
            nav.section = step.isMultiple(of: 2) ? .apps : .space
        }
        XCTAssertEqual(nav.history.count, Navigator.historyLimit)
        XCTAssertEqual(nav.cursor, Navigator.historyLimit - 1)
        XCTAssertEqual(nav.history.last, nav.location)
    }

    @MainActor
    func testRecentScreensAreTheLatestOnesOnceEachWithoutTheOneShowing() {
        let nav = Navigator()
        XCTAssertEqual(nav.recents(), [])
        nav.push(.monitor(.cpuOverview))
        nav.go(.space, .space(.duplicates))
        nav.go(.dashboard, .monitor(.cpuOverview))
        nav.go(.space, .space(.lens("/")))
        nav.go(.settings)
        XCTAssertEqual(nav.recents().map(\.title), ["CPU", "Duplicates", "Dashboard"], "a folder in Space Lens has no name to list")
        XCTAssertEqual(nav.recents(limit: 1).map(\.title), ["CPU"])
    }

    // MARK: Mouse

    func testTheSideButtonsGoBackAndForward() {
        XCTAssertEqual(NavigationGestures.direction(button: 3), -1)
        XCTAssertEqual(NavigationGestures.direction(button: 4), 1)
        XCTAssertEqual(NavigationGestures.direction(button: 2), 0, "the middle button is nobody's")
    }

    // MARK: Trackpad

    func testASidewaysScrollBecomesASwipeBack() {
        var swipe = SwipeTracker()
        var asked: [Int] = []
        // The page pulled to the right: back, as in Safari.
        for _ in 0 ..< 3 { swipe.add(dx: 4, dy: 0.5) { asked.append($0); return true } }
        XCTAssertEqual(swipe.verdict, .undecided, "a few points are not yet a swipe")
        swipe.add(dx: 6, dy: 0) { asked.append($0); return true }
        XCTAssertEqual(swipe.verdict, .swiping(-1))
        XCTAssertEqual(asked, [-1], "asked once whether there is a way back")
        XCTAssertFalse(swipe.armed)
        XCTAssertLessThan(swipe.progress, 0.1)

        swipe.add(dx: 60, dy: 3) { _ in XCTFail("decided already"); return false }
        XCTAssertEqual(swipe.progress, 0.6, accuracy: 0.1)
        XCTAssertFalse(swipe.armed)
        swipe.add(dx: 60, dy: 0) { _ in true }
        XCTAssertTrue(swipe.armed, "far enough: letting go now goes back")
        XCTAssertEqual(swipe.progress, 1)

        // Going back the other way before letting go calls it off.
        swipe.add(dx: -90, dy: 0) { _ in true }
        XCTAssertFalse(swipe.armed)
        swipe.add(dx: -80, dy: 0) { _ in true }
        XCTAssertEqual(swipe.progress, 0)
        XCTAssertEqual(swipe.verdict, .swiping(-1), "and does not turn into a swipe forward")
    }

    func testTheOtherWayIsForward() {
        var swipe = SwipeTracker()
        swipe.add(dx: -20, dy: 1) { _ in true }
        XCTAssertEqual(swipe.verdict, .swiping(1))
        swipe.add(dx: -130, dy: 0) { _ in true }
        XCTAssertTrue(swipe.armed)
    }

    func testScrollingAPageIsNotASwipe() {
        var down = SwipeTracker()
        for _ in 0 ..< 40 { down.add(dx: 1, dy: -9) { _ in XCTFail("a scroll down asks nothing"); return true } }
        XCTAssertEqual(down.verdict, .scrolling)
        XCTAssertEqual(down.progress, 0)

        // Slanted: more sideways than down, but not clearly sideways.
        var slanted = SwipeTracker()
        slanted.add(dx: 15, dy: 10) { _ in XCTFail("a slanted scroll asks nothing"); return true }
        XCTAssertEqual(slanted.verdict, .scrolling)

        // A scroll that began as the page's stays the page's, wherever it goes next.
        down.add(dx: 300, dy: 0) { _ in true }
        XCTAssertEqual(down.verdict, .scrolling)
        XCTAssertFalse(down.armed)
    }

    func testVerticalTrackpadTravelDoesNotCancelOutBeforeSwipeClassification() {
        var tracker = SwipeTracker()
        tracker.add(dx: 8, dy: -6) { _ in XCTFail("still inside the gesture threshold"); return true }
        tracker.add(dx: 8, dy: 6) { _ in XCTFail("vertical travel keeps the gesture with the scroll view"); return true }
        XCTAssertEqual(tracker.verdict, .scrolling)
    }

    func testNoSwipeWhereThereIsNowhereToGoOrSomethingScrollsSideways() {
        var swipe = SwipeTracker()
        swipe.add(dx: 30, dy: 0) { _ in false }
        XCTAssertEqual(swipe.verdict, .scrolling)
        swipe.add(dx: 200, dy: 0) { _ in true }
        XCTAssertFalse(swipe.armed, "it is the wide table's scroll until the fingers lift")
    }
}
