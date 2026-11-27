import SwiftUI

enum HomebrewRoute: Hashable {
    case installed
    case search
    case outdated
    case services
    case taps
    case maintenance
}

enum HomebrewModule {
    @MainActor @ViewBuilder
    static func root() -> some View {
        HomebrewOverviewScreen()
    }

    @MainActor @ViewBuilder
    static func destination(_ route: HomebrewRoute) -> some View {
        switch route {
        case .installed: HomebrewInstalledScreen()
        case .search: HomebrewSearchScreen()
        case .outdated: HomebrewOutdatedScreen()
        case .services: HomebrewServicesScreen()
        case .taps: HomebrewTapsScreen()
        case .maintenance: HomebrewMaintenanceScreen()
        }
    }

    static func title(_ route: HomebrewRoute) -> String {
        switch route {
        case .installed: return "Installed Packages"
        case .search: return "Search Packages"
        case .outdated: return "Outdated Packages"
        case .services: return "Services"
        case .taps: return "Taps"
        case .maintenance: return "Maintenance"
        }
    }
}
