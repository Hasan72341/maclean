import SwiftUI

/// The nine parts of the app, in the order of the sidebar and of ⌘1 to ⌘9.
/// Each owns its own back stack, so switching and coming back restores where
/// you were.
enum AppSection: String, CaseIterable, Identifiable, Hashable {
    case cleanup
    case space
    case apps
    case developer
    case dashboard
    case performance
    case protection
    case privacy
    case settings

    /// Where the window opens.
    static let home = AppSection.cleanup

    var id: String { rawValue }

    var title: String {
        switch self {
        case .cleanup: return "Cleanup"
        case .space: return "Storage"
        case .apps: return "Applications"
        case .developer: return "Developer"
        case .dashboard: return "Monitor"
        case .performance: return "Performance"
        case .protection: return "Protection"
        case .privacy: return "Privacy"
        case .settings: return "Settings"
        }
    }

    var icon: String {
        switch self {
        case .cleanup: return Glyph.broom.rawValue
        case .space: return "internaldrive"
        case .apps: return "square.grid.2x2"
        case .developer: return Glyph.developer.rawValue
        case .dashboard: return "waveform.path.ecg.rectangle"
        case .performance: return "speedometer"
        case .protection: return "shield.lefthalf.filled"
        case .privacy: return "hand.raised"
        case .settings: return "gearshape"
        }
    }

    /// What it is for, which is how the sidebar groups it.
    var group: SectionGroup {
        switch self {
        case .cleanup, .space, .apps, .developer: return .room
        case .dashboard, .performance: return .mac
        case .protection, .privacy: return .safety
        case .settings: return .app
        }
    }
}

/// The groups of the sidebar: what somebody opens MacLean to do.
enum SectionGroup: String, CaseIterable, Identifiable {
    case room
    case mac
    case safety
    case app

    var id: String { rawValue }

    var title: String {
        switch self {
        case .room: return "Free up space"
        case .mac: return "This Mac"
        case .safety: return "Safety"
        case .app: return "MacLean"
        }
    }

    var sections: [AppSection] { AppSection.allCases.filter { $0.group == self } }
}

/// Every pushable screen in the app. Each module defines its own route enum in
/// `Modules/<Module>/` and the `<Module>Module` namespace that renders it.
enum Route: Hashable {
    case monitor(MonitorRoute)
    case cleanup(CleanupRoute)
    case apps(AppsRoute)
    case homebrew(HomebrewRoute)
    case developer(DeveloperRoute)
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
        case .developer(let route): return DeveloperModule.title(route)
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
/// which may be another section (a tile of Monitor that opens Storage,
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

    @Published private(set) var location = Location(section: .home)
    private var stacks: [AppSection: [Route]] = [:]

    /// The places visited, oldest first, and which of them is showing.
    private(set) var history: [Location] = [Location(section: .home)]
    private(set) var cursor = 0
    /// The window came back to this screen, so it shows where it was left.
    private(set) var returning = false
    static let historyLimit = 100

    var section: AppSection {
        get { location.section }
        set { go(newValue) }
    }
    var path: [Route] { location.path }
    /// There is a screen this one was opened from.
    var canGoUp: Bool { !path.isEmpty }
    var canGoBack: Bool { cursor > 0 }
    var canGoForward: Bool { cursor < history.count - 1 }
    /// Where `back` and `forward` lead, for their tooltips.
    var backTarget: Location? { canGoBack ? history[cursor - 1] : nil }
    var forwardTarget: Location? { canGoForward ? history[cursor + 1] : nil }

    /// Opens a screen from the one showing. A page that belongs to another
    /// section opens there, so the sidebar always says where the window is;
    /// Back returns here.
    func push(_ route: Route) {
        if let page = NavCatalog.destination(for: route), page.section != section {
            open(page)
        } else {
            move(to: Location(section: section, path: path + [route]))
        }
    }

    /// Up one screen.
    func pop() {
        move(to: Location(section: section, path: Array(path.dropLast())), up: true)
    }

    func popToRoot() {
        move(to: Location(section: section), up: true)
    }

    /// Pops so that `index` (0-based position in `path`) is the top screen.
    /// `-1` means the section root.
    func pop(toIndex index: Int) {
        let keep = max(0, min(path.count - 1, index) + 1)
        move(to: Location(section: section, path: Array(path.prefix(keep))), up: true)
    }

    /// Jump to another section, optionally pushing one screen onto its root.
    /// Without a screen the section is shown where it was left.
    func go(_ section: AppSection, _ route: Route? = nil) {
        move(to: Location(section: section, path: route.map { [$0] } ?? stacks[section] ?? []))
    }

    /// Opens a screen from the catalog: the section's first screen, or one page on it.
    func open(_ destination: NavDestination) {
        move(to: Location(section: destination.section, path: destination.route.map { [$0] } ?? []))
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

    /// Going up to the page we came from is a step back. Other moves
    /// replace forward history and publish the section and path together.
    private func move(to target: Location, up: Bool = false) {
        guard target != location else { return }
        returning = up
        if up, cursor > 0, history[cursor - 1] == target {
            cursor -= 1
        } else {
            history.removeSubrange((cursor + 1)...)
            history.append(target)
            if history.count > Self.historyLimit { history.removeFirst(history.count - Self.historyLimit) }
            cursor = history.count - 1
        }
        show(target)
    }

    private func travel(to index: Int) {
        guard history.indices.contains(index), index != cursor else { return }
        cursor = index
        returning = true
        show(history[index])
    }

    private func show(_ target: Location) {
        stacks[target.section] = target.path
        location = target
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
        case .developer: DeveloperHubScreen()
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
        case .developer(let route): DeveloperModule.destination(route)
        case .privacy(let route): PrivacyModule.destination(route)
        case .performance(let route): PerformanceModule.destination(route)
        case .space(let route): SpaceModule.destination(route)
        case .protection(let route): ProtectionModule.destination(route)
        case .settings(let route): SettingsModule.destination(route)
        }
    }
}
