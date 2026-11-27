import SwiftUI

/// Top-level sidebar sections. Each section owns its own back stack, so
/// switching sections and coming back restores where you were.
enum AppSection: String, CaseIterable, Identifiable, Hashable {
    case dashboard
    case cleanup
    case apps
    case homebrew
    case privacy
    case performance
    case space
    case protection
    case settings

    var id: String { rawValue }

    var title: String {
        switch self {
        case .dashboard: return "Dashboard"
        case .cleanup: return "Cleanup"
        case .apps: return "Applications"
        case .homebrew: return "Homebrew"
        case .privacy: return "Privacy"
        case .performance: return "Performance"
        case .space: return "Space & Files"
        case .protection: return "Protection"
        case .settings: return "Settings"
        }
    }

    var icon: String {
        switch self {
        case .dashboard: return "gauge.with.dots.needle.67percent"
        case .cleanup: return "archivebox"
        case .apps: return "square.stack.3d.up"
        case .homebrew: return "shippingbox"
        case .privacy: return "hand.raised"
        case .performance: return "speedometer"
        case .space: return "internaldrive"
        case .protection: return "shield.lefthalf.filled"
        case .settings: return "gearshape"
        }
    }

    var group: String {
        switch self {
        case .dashboard: return "Overview"
        case .cleanup, .apps, .homebrew, .privacy: return "Clean"
        case .performance, .space: return "Speed & Space"
        case .protection: return "Security"
        case .settings: return "App"
        }
    }
}

/// Every pushable screen in the app. Each module defines its own route enum in
/// `Modules/<Module>/` and the `<Module>Module` namespace that renders it.
enum Route: Hashable {
    case monitor(MonitorRoute)
    case cleanup(CleanupRoute)
    case apps(AppsRoute)
    case homebrew(HomebrewRoute)
    case privacy(PrivacyRoute)
    case performance(PerformanceRoute)
    case space(SpaceRoute)
    case protection(ProtectionRoute)
    case settings(SettingsRoute)

    var title: String {
        switch self {
        case .monitor(let route): return MonitorModule.title(route)
        case .cleanup(let route): return CleanupModule.title(route)
        case .apps(let route): return AppsModule.title(route)
        case .homebrew(let route): return HomebrewModule.title(route)
        case .privacy(let route): return PrivacyModule.title(route)
        case .performance(let route): return PerformanceModule.title(route)
        case .space(let route): return SpaceModule.title(route)
        case .protection(let route): return ProtectionModule.title(route)
        case .settings(let route): return SettingsModule.title(route)
        }
    }
}

/// Where the window is and where it has been.
///
/// Two ways back, as in a file browser: `pop` goes up to the screen this one
/// was opened from, and `back` returns to wherever the window was before,
/// which may be another section (a tile on the dashboard that opens Space,
/// a search result, a page picked in the sidebar).
@MainActor
final class Navigator: ObservableObject {
    static let shared = Navigator()

    /// A place in the app: a section and the screens pushed on it.
    struct Location: Hashable {
        var section: AppSection
        var path: [Route] = []

        /// The name of the screen on top.
        var title: String { path.last?.title ?? section.title }
    }

    @Published var section: AppSection = .dashboard {
        didSet { if section != oldValue { record() } }
    }
    @Published private(set) var stacks: [AppSection: [Route]] = [:]

    /// The places visited, oldest first, and which of them is showing.
    private(set) var history: [Location] = [Location(section: .dashboard)]
    private(set) var cursor = 0
    static let historyLimit = 100
    /// Set while several changes make one move, or while travelling in the history.
    private var recordingHeld = false

    var path: [Route] { stacks[section] ?? [] }
    var location: Location { Location(section: section, path: path) }
    /// There is a screen this one was opened from.
    var canGoUp: Bool { !path.isEmpty }
    var canGoBack: Bool { cursor > 0 }
    var canGoForward: Bool { cursor < history.count - 1 }
    /// Where `back` and `forward` lead, for their tooltips.
    var backTarget: Location? { canGoBack ? history[cursor - 1] : nil }
    var forwardTarget: Location? { canGoForward ? history[cursor + 1] : nil }

    func push(_ route: Route) {
        move { stacks[section, default: []].append(route) }
    }

    /// Up one screen.
    func pop() {
        move(up: true) {
            guard var stack = stacks[section], !stack.isEmpty else { return }
            stack.removeLast()
            stacks[section] = stack
        }
    }

    func popToRoot() {
        move(up: true) { stacks[section] = [] }
    }

    /// Pops so that `index` (0-based position in `path`) is the top screen.
    /// `-1` means the section root.
    func pop(toIndex index: Int) {
        move(up: true) {
            guard var stack = stacks[section] else { return }
            let keep = max(0, min(stack.count, index + 1))
            stack.removeLast(stack.count - keep)
            stacks[section] = stack
        }
    }

    /// Jump to another section, optionally pushing one screen onto its root.
    /// Without a screen the section is shown where it was left.
    func go(_ section: AppSection, _ route: Route? = nil) {
        move {
            self.section = section
            if let route { stacks[section] = [route] }
        }
    }

    /// Opens a screen from the catalog: the section's first screen, or one page on it.
    func open(_ destination: NavDestination) {
        move {
            section = destination.section
            stacks[destination.section] = destination.route.map { [$0] } ?? []
        }
    }

    /// To the place the window was at before this one.
    func back() { travel(to: cursor - 1) }

    /// To the place `back` was pressed on.
    func forward() { travel(to: cursor + 1) }

    /// The catalog screens visited most recently, latest first, without the one showing.
    func recents(limit: Int = 6) -> [NavDestination] {
        var seen: Set<String> = [NavCatalog.destination(at: location)?.id ?? ""]
        var result: [NavDestination] = []
        for place in history.reversed() {
            guard let destination = NavCatalog.destination(at: place), seen.insert(destination.id).inserted else { continue }
            result.append(destination)
            if result.count == limit { break }
        }
        return result
    }

    private func move(up: Bool = false, _ change: () -> Void) {
        let held = recordingHeld
        recordingHeld = true
        change()
        recordingHeld = held
        record(up: up)
    }

    /// Notes where the window is now, if that is somewhere new. What lay
    /// ahead in the history is dropped, as in a browser.
    ///
    /// Going up to the very screen this one was opened from is a step back
    /// instead: a screen that closes itself once its work is done (an app
    /// removed, a rule saved) must not leave a Back that leads into it again.
    private func record(up: Bool = false) {
        guard !recordingHeld else { return }
        let now = location
        guard history[cursor] != now else { return }
        if up, cursor > 0, history[cursor - 1] == now {
            cursor -= 1
            return
        }
        history.removeSubrange((cursor + 1)...)
        history.append(now)
        if history.count > Self.historyLimit { history.removeFirst(history.count - Self.historyLimit) }
        cursor = history.count - 1
    }

    private func travel(to index: Int) {
        guard history.indices.contains(index) else { return }
        let target = history[index]
        cursor = index
        recordingHeld = true
        stacks[target.section] = target.path
        section = target.section
        recordingHeld = false
    }
}

/// Renders the root of the active section.
struct SectionRootView: View {
    let section: AppSection

    var body: some View {
        switch section {
        case .dashboard: MonitorModule.root()
        case .cleanup: CleanupModule.root()
        case .apps: AppsModule.root()
        case .homebrew: HomebrewModule.root()
        case .privacy: PrivacyModule.root()
        case .performance: PerformanceModule.root()
        case .space: SpaceModule.root()
        case .protection: ProtectionModule.root()
        case .settings: SettingsModule.root()
        }
    }
}

/// Renders any pushed route.
struct RouteView: View {
    let route: Route

    var body: some View {
        switch route {
        case .monitor(let route): MonitorModule.destination(route)
        case .cleanup(let route): CleanupModule.destination(route)
        case .apps(let route): AppsModule.destination(route)
        case .homebrew(let route): HomebrewModule.destination(route)
        case .privacy(let route): PrivacyModule.destination(route)
        case .performance(let route): PerformanceModule.destination(route)
        case .space(let route): SpaceModule.destination(route)
        case .protection(let route): ProtectionModule.destination(route)
        case .settings(let route): SettingsModule.destination(route)
        }
    }
}
