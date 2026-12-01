import SwiftUI

enum HomebrewRoute: Hashable {
    case overview
    case installed
    case search
    case outdated
    case services
    case taps
    case maintenance
    case pkgReceipts
    case appUpdates
    case packageDetail(String)
}

enum HomebrewModule {
    @MainActor @ViewBuilder
    static func destination(_ route: HomebrewRoute) -> some View {
        switch route {
        case .overview: HomebrewOverviewScreen()
        case .installed: HomebrewInstalledScreen()
        case .search: HomebrewSearchScreen()
        case .outdated: HomebrewOutdatedScreen()
        case .services: HomebrewServicesScreen()
        case .taps: HomebrewTapsScreen()
        case .maintenance: HomebrewMaintenanceScreen()
        case .pkgReceipts: HomebrewPkgScreen()
        case .appUpdates: HomebrewAppUpdatesScreen()
        case .packageDetail(let name): HomebrewPackageDetailScreen(name: name)
        }
    }

    static func title(_ route: HomebrewRoute) -> String {
        switch route {
        case .overview: return "Homebrew"
        case .installed: return "Installed Packages"
        case .search: return "Search Packages"
        case .outdated: return "Outdated Packages"
        case .services: return "Services"
        case .taps: return "Taps"
        case .maintenance: return "Maintenance"
        case .pkgReceipts: return "PKG Receipts"
        case .appUpdates: return "App Updates"
        case .packageDetail(let name): return name
        }
    }
}
