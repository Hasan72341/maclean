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
        if next != demandChanges.value { demandChanges.send(next) }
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

/// The number next to the menu bar icon.
///
/// macOS keeps a copy of every menu bar item for each Space and display, and
/// redraws all of them whenever the item changes: measured at 20 to 60 ms of
/// CPU per change with nine copies, for a plain AppKit item as much as for
/// this SwiftUI one. A number that moved every second therefore cost more
/// than the rest of the app put together. So the item observes this object
/// instead of the whole monitor, is redrawn only when its own text changes,
/// and no more often than `refreshSeconds`.
@MainActor
final class MenuBarReadout: ObservableObject {
    static let shared = MenuBarReadout()

    /// One second per copy macOS keeps, within 3 to 10 seconds: the usual one
    /// or two menu bars get a brisk number, a Mac with many Spaces a calmer
    /// one, and the cost stays about the same on both.
    nonisolated static func refreshSeconds(copies: Int) -> TimeInterval {
        min(10, max(3, TimeInterval(copies)))
    }

    var refreshSeconds: TimeInterval {
        Self.refreshSeconds(copies: LiveVisibility.shared.menuBarCopies)
    }

    /// The sample the menu bar item is drawn from.
    @Published private(set) var snapshot = MetricsSnapshot()

    private var shown: String?
    private var shownAt: TimeInterval = -.infinity

    nonisolated static func text(_ style: MenuBarSettings.LabelStyle, _ s: MetricsSnapshot) -> String {
        switch style {
        case .icon: return ""
        case .cpu: return "\(Int((s.cpu.total * 100).rounded()))%"
        case .memory: return "\(Int((s.memory.usedFraction * 100).rounded()))%"
        case .free: return Format.bytes(s.disk.availableImportant > 0 ? s.disk.availableImportant : s.disk.available)
        }
    }

    func offer(_ s: MetricsSnapshot) {
        let text = Self.text(MenuBarSettings.shared.labelStyle, s)
        guard text != shown else { return }
        let now = ProcessInfo.processInfo.systemUptime
        // A tenth of slack: samples never land exactly on the second.
        if now - shownAt < refreshSeconds - 0.1 { return }
        shown = text
        shownAt = now
        snapshot = s
    }
}
