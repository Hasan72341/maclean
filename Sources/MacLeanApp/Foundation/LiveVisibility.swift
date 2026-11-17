import AppKit
import Combine
import SwiftUI

/// Who can see MacLean's live numbers right now.
enum LiveDemand: Equatable, Sendable {
    /// A MacLean window or its menu bar panel is on screen and MacLean is the
    /// app being used.
    case window
    /// A MacLean window is on screen while another app is in front.
    case backgroundWindow
    /// Only the number next to the menu bar icon is showing.
    case menuBar
    /// Nothing on screen shows a live number.
    case none

    var showsWindow: Bool { self == .window || self == .backgroundWindow }
}

/// The one place that knows whether live numbers are being looked at.
///
/// SwiftUI keeps updating a window's views while the window is hidden,
/// minimised, on another Space or completely covered, so a monitor that
/// publishes regardless burns CPU around the clock. Every loop that feeds the
/// interface asks here first.
@MainActor
final class LiveVisibility {
    static let shared = LiveVisibility()

    struct WindowState: Equatable, Sendable {
        /// The menu bar item itself is a small window that is always open.
        var isMenuBarItem: Bool
        var isVisible: Bool
        var isMiniaturized: Bool
        /// Some part of it is really on screen (not covered, not on another Space, display on).
        var isOnScreen: Bool
    }

    /// Holds the current answer and sends each change.
    let demandChanges = CurrentValueSubject<LiveDemand, Never>(.none)
    var demand: LiveDemand { demandChanges.value }

    /// Pins the answer. For the smoke and idle harnesses, whose windows are
    /// not ordinary on-screen windows, and for tests.
    var forced: LiveDemand? {
        didSet { refresh() }
    }

    /// How many copies of the menu bar item macOS is keeping (one per Space
    /// and display that has a menu bar).
    private(set) var menuBarCopies = 1

    private var started = false

    nonisolated static func demand(
        appHidden: Bool,
        appActive: Bool,
        windows: [WindowState],
        menuBarShowsNumber: Bool
    ) -> LiveDemand {
        let showing = windows.filter { $0.isVisible && $0.isOnScreen && !$0.isMiniaturized }
        if !appHidden, showing.contains(where: { !$0.isMenuBarItem }) {
            return appActive ? .window : .backgroundWindow
        }
        if menuBarShowsNumber, showing.contains(where: \.isMenuBarItem) { return .menuBar }
        return .none
    }

    func start() {
        guard !started else { return }
        started = true
        let names: [Notification.Name] = [
            NSWindow.didChangeOcclusionStateNotification,
            NSWindow.didMiniaturizeNotification,
            NSWindow.didDeminiaturizeNotification,
            NSWindow.didBecomeKeyNotification,
            NSWindow.didResignKeyNotification,
            NSWindow.willCloseNotification,
            NSApplication.didHideNotification,
            NSApplication.didUnhideNotification,
            NSApplication.didBecomeActiveNotification,
            NSApplication.didResignActiveNotification,
            NSApplication.didChangeOcclusionStateNotification,
        ]
        for name in names {
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in
                // A closing window still reports itself visible while its notice
                // is being delivered, so look on the next turn of the run loop.
                DispatchQueue.main.async {
                    MainActor.assumeIsolated { LiveVisibility.shared.refresh() }
                }
            }
        }
        refresh()
    }

    /// Looks at the windows again. Cheap; the sampling loop also calls it, so
    /// a missed notice corrects itself within one sample.
    func refresh() {
        // Looked at even when the answer is pinned: it also counts the menu
        // bar copies, which set the pace of the number shown there.
        let seen = observed()
        let next = forced ?? seen
        let before = demandChanges.value
        if next != before { demandChanges.send(next) }
        if before.showsWindow, !next.showsWindow { trimMemorySoon() }
    }

    private var trim: DispatchWorkItem?

    /// The last window has gone. Much of what it used is free again but still
    /// held by the allocator (some 15 MB after a look at the dashboard), and
    /// MacLean may now sit in the menu bar for days: hand it back, once the
    /// window has had time to finish closing.
    private func trimMemorySoon() {
        trim?.cancel()
        let work = DispatchWorkItem {
            MainActor.assumeIsolated {
                guard !LiveVisibility.shared.demand.showsWindow else { return }
                malloc_zone_pressure_relief(nil, 0)
            }
        }
        trim = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 3, execute: work)
    }

    /// What the windows say, ignoring `forced`.
    func observed() -> LiveDemand {
        guard let app = NSApp else { return .none }
        let settings = MenuBarSettings.shared
        let windows = app.windows.map(Self.state(of:))
        menuBarCopies = max(1, windows.filter(\.isMenuBarItem).count)
        return Self.demand(
            appHidden: app.isHidden,
            // The menu bar panel takes the keyboard without making MacLean the active app.
            appActive: app.isActive || app.keyWindow != nil,
            windows: windows,
            menuBarShowsNumber: settings.showInMenuBar && settings.labelStyle != .icon
        )
    }

    static func state(of window: NSWindow) -> WindowState {
        WindowState(
            isMenuBarItem: window.className.contains("StatusBar"),
            isVisible: window.isVisible,
            isMiniaturized: window.isMiniaturized,
            isOnScreen: window.occlusionState.contains(.visible)
        )
    }
}

/// What the menu bar item shows: its icon, the number beside it, how many
/// threats were found and whether an update is waiting.
///
/// macOS keeps a copy of every menu bar item for each Space and display, and
/// redraws all of them whenever the item changes: measured at some 55 ms of
/// CPU per change with nine copies, half of it SwiftUI working the item out
/// again for each copy. With no window open that is all MacLean spends, so
/// the item is given as little reason to change as can be:
///
/// - it observes this object and nothing else, and this object announces
///   only what is seen to change. (It used to observe the protection client,
///   which announced every answer from its agent: the item was redrawn every
///   twenty seconds even as a bare icon.)
/// - the number moves when it has changed by enough to tell at a glance
///   (`isNoticeable`), no more often than `refreshSeconds`; a smaller change
///   waits for `settleSeconds`. A number that followed every sample cost
///   more than the rest of the app put together.
@MainActor
final class MenuBarReadout: ObservableObject {
    static let shared = MenuBarReadout()

    struct Shown: Equatable {
        var style = MenuBarSettings.LabelStyle.icon
        /// The number as it is written; empty when the item is only an icon.
        var text = ""
        var alerts = 0
        var updateAvailable = false
    }

    /// The item is redrawn when this changes, and at no other time.
    @Published private(set) var shown = Shown()

    /// One second per copy macOS keeps, within 3 to 10 seconds: the usual one
    /// or two menu bars get a brisk number, a Mac with many Spaces a calmer
    /// one, and the cost stays about the same on both.
    nonisolated static func refreshSeconds(copies: Int) -> TimeInterval {
        min(10, max(3, TimeInterval(copies)))
    }

    var refreshSeconds: TimeInterval {
        Self.refreshSeconds(copies: LiveVisibility.shared.menuBarCopies)
    }

    /// How long a change too small to tell at a glance waits to be shown.
    nonisolated static let settleSeconds: TimeInterval = 300

    /// The reading the number is taken from, and what the next one is
    /// compared with. Nil until there has been a reading to show.
    private var shownValue: Double?
    private var shownAt: TimeInterval = -.infinity
    private var watches: Set<AnyCancellable> = []

    nonisolated static func text(_ style: MenuBarSettings.LabelStyle, _ s: MetricsSnapshot) -> String {
        switch style {
        case .icon: return ""
        case .cpu: return "\(Int((s.cpu.total * 100).rounded()))%"
        case .memory: return "\(Int((s.memory.usedFraction * 100).rounded()))%"
        case .free: return Format.bytes(s.disk.availableImportant > 0 ? s.disk.availableImportant : s.disk.available)
        }
    }

    /// The reading behind the number: per cent for CPU and memory, bytes of free space.
    nonisolated static func value(_ style: MenuBarSettings.LabelStyle, _ s: MetricsSnapshot) -> Double {
        switch style {
        case .icon: return 0
        case .cpu: return s.cpu.total * 100
        case .memory: return s.memory.usedFraction * 100
        case .free: return Double(s.disk.availableImportant > 0 ? s.disk.availableImportant : s.disk.available)
        }
    }

    /// Whether a reading differs from the one shown by enough to tell at a
    /// glance: five points of CPU or memory, a fiftieth of the free space.
    nonisolated static func isNoticeable(_ style: MenuBarSettings.LabelStyle, from shown: Double, to value: Double) -> Bool {
        switch style {
        case .icon: return false
        case .cpu, .memory: return abs(value - shown) >= 5
        case .free: return abs(value - shown) >= max(abs(shown), abs(value)) * 0.02
        }
    }

    /// Whether a number that reads differently is redrawn `elapsed` seconds
    /// after it last was. A tenth of slack: samples never land on the second.
    nonisolated static func redraws(noticeable: Bool, after elapsed: TimeInterval, pace: TimeInterval) -> Bool {
        elapsed >= pace - 0.1 && (noticeable || elapsed >= settleSeconds - 0.1)
    }

    /// Follows the choice of number, the protection agent's alerts and the
    /// updater. Left to whoever shows the item, so that taking a sample does
    /// not bring those up.
    func attached() -> MenuBarReadout {
        guard watches.isEmpty else { return self }
        MenuBarSettings.shared.$labelStyle
            .sink { [weak self] style in MainActor.assumeIsolated { self?.restyle(style) } }
            .store(in: &watches)
        ProtectionStore.shared.monitor.$status
            .map { $0?.alertCount ?? 0 }
            .removeDuplicates()
            .sink { [weak self] count in MainActor.assumeIsolated { self?.change { $0.alerts = count } } }
            .store(in: &watches)
        Updater.shared.$release
            .map { $0.map { Updater.isNewer($0.version, than: Updater.currentVersion) } ?? false }
            .removeDuplicates()
            .sink { [weak self] waiting in MainActor.assumeIsolated { self?.change { $0.updateAvailable = waiting } } }
            .store(in: &watches)
        return self
    }

    /// A sample, taken at `now`: redraws the number if it should be.
    func offer(_ s: MetricsSnapshot, at now: TimeInterval = ProcessInfo.processInfo.systemUptime) {
        let style = MenuBarSettings.shared.labelStyle
        guard style == shown.style else { return show(style, s, at: now) }
        let text = Self.text(style, s)
        guard text != shown.text else { return }
        if let shownValue {
            let noticeable = Self.isNoticeable(style, from: shownValue, to: Self.value(style, s))
            guard Self.redraws(noticeable: noticeable, after: now - shownAt, pace: refreshSeconds) else { return }
        }
        show(style, s, at: now)
    }

    private func restyle(_ style: MenuBarSettings.LabelStyle) {
        show(style, SystemMonitor.shared.latest, at: ProcessInfo.processInfo.systemUptime)
    }

    private func show(_ style: MenuBarSettings.LabelStyle, _ s: MetricsSnapshot, at now: TimeInterval) {
        // Before the first sample there is nothing to compare the next one
        // with. Only a sample counts the processes.
        let read = s.processCount > 0
        shownValue = read ? Self.value(style, s) : nil
        shownAt = read ? now : -.infinity
        change {
            $0.style = style
            $0.text = Self.text(style, s)
        }
    }

    private func change(_ body: (inout Shown) -> Void) {
        var next = shown
        body(&next)
        if next != shown { shown = next }
    }
}
