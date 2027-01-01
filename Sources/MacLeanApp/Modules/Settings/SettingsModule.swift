import MacLeanCore
import SwiftUI

enum SettingsRoute: Hashable {
    case general
    case monitoring
    case menuBar
    case history
    case historyEntry(String)
    case statistics
    case statisticsModule(String)
    case fullDiskAccess
    case permissionsGuide
    case cliInstall
    case appData
    case caches
    case shortcuts
    case licenses
    case licenseDetail(String)
    case about
}

enum SettingsModule {
    @MainActor @ViewBuilder
    static func root() -> some View {
        SettingsHomeScreen()
    }

    @MainActor @ViewBuilder
    static func destination(_ route: SettingsRoute) -> some View {
        switch route {
        case .general: SettingsGeneralScreen()
        case .monitoring: SettingsMonitoringScreen()
        case .menuBar: SettingsMenuBarScreen()
        case .history: SettingsHistoryScreen()
        case .historyEntry(let id): SettingsHistoryEntryScreen(entryID: id)
        case .statistics: SettingsStatisticsScreen()
        case .statisticsModule(let module): SettingsStatisticsModuleScreen(module: module)
        case .fullDiskAccess: SettingsFullDiskAccessScreen()
        case .permissionsGuide: SettingsPermissionsGuideScreen()
        case .cliInstall: SettingsCLIInstallScreen()
        case .appData: SettingsAppDataScreen()
        case .caches: SettingsCachesScreen()
        case .shortcuts: SettingsShortcutsScreen()
        case .licenses: SettingsLicensesScreen()
        case .licenseDetail(let name): SettingsLicenseDetailScreen(name: name)
        case .about: SettingsAboutScreen()
        }
    }

    static func title(_ route: SettingsRoute) -> String {
        switch route {
        case .general: return "General"
        case .monitoring: return "Monitoring"
        case .menuBar: return "Menu Bar & Background"
        case .history: return "History"
        case .historyEntry: return "History Entry"
        case .statistics: return "Statistics"
        case .statisticsModule(let module): return module
        case .fullDiskAccess: return "Full Disk Access"
        case .permissionsGuide: return "Permissions Guide"
        case .cliInstall: return "Command-Line Tool"
        case .appData: return "App Data"
        case .caches: return "Caches"
        case .shortcuts: return "Keyboard Shortcuts"
        case .licenses: return "Licenses"
        case .licenseDetail(let name): return name
        case .about: return "About MacLean"
        }
    }
}

// MARK: - Root

struct SettingsHomeScreen: View {
    @ObservedObject private var store = SettingsStore.shared
    @ObservedObject private var log = ActivityLog.shared
    // For the sampling interval, announced when it is changed.
    @ObservedObject private var shape = LiveShape.shared

    var body: some View {
        ScreenScaffold("Settings", subtitle: "Preferences, permissions and history") {
            RefreshLine(state: store.engineState) { Task { await store.loadEngine() } }
        } content: {
            TileGrid {
                StatTile(label: "Total freed", value: Format.bytes(log.totalFreed), detail: "across all modules", icon: "internaldrive")
                StatTile(label: "History entries", value: Format.count(log.entries.count), detail: "\(Format.count(log.entries.reduce(0) { $0 + $1.items })) items cleaned", icon: "clock.arrow.circlepath")
            }

            SectionHeader(title: "General")
            VStack(spacing: 8) {
                NavRow(icon: "gearshape", title: "General", subtitle: "Appearance and default removal mode", value: "\(store.appearance.title) · \(store.permanentDelete ? "Delete" : "Trash")", route: .settings(.general))
                NavRow(icon: "waveform.path.ecg", title: "Monitoring", subtitle: "How often numbers update, pause and resume", value: store.monitorPaused ? "Paused" : SettingsMonitoringScreen.label(shape.intervalSeconds), route: .settings(.monitoring))
                NavRow(icon: "menubar.rectangle", title: "Menu Bar & Background", subtitle: "Run in background, Dock icon, open at login, panel", value: MenuBarSettings.shared.showInDock ? (MenuBarSettings.shared.runInBackground ? "Background" : "Window only") : "Menu bar app", route: .settings(.menuBar))
                NavRow(icon: "keyboard", title: "Keyboard Shortcuts", subtitle: "Navigation keys and section jumps", route: .settings(.shortcuts))
            }

            SectionHeader(title: "Permissions")
            VStack(spacing: 8) {
                NavRow(icon: "lock.shield", title: "Full Disk Access", subtitle: "Lets MacLean find everything it can clean", value: fdaText, tint: fdaTint, route: .settings(.fullDiskAccess))
                NavRow(icon: "questionmark.circle", title: "Permissions Guide", subtitle: "What each permission unlocks", route: .settings(.permissionsGuide))
            }

            SectionHeader(title: "Data")
            VStack(spacing: 8) {
                NavRow(icon: "clock.arrow.circlepath", title: "History", subtitle: "Every clean, removal and failure", value: Format.count(log.entries.count), route: .settings(.history))
                NavRow(icon: "chart.bar.xaxis", title: "Statistics", subtitle: "Freed space per module and per day", value: Format.bytes(log.totalFreed), route: .settings(.statistics))
                NavRow(icon: "folder", title: "App Data", subtitle: "What MacLean keeps on this Mac", value: Format.bytes(store.appDataEntries.reduce(0) { $0 + $1.bytes }), route: .settings(.appData))
                NavRow(icon: "tray.full", title: "Caches", subtitle: "Temporary files MacLean made", value: Format.bytes(store.cacheEntries.reduce(0) { $0 + $1.bytes }), route: .settings(.caches))
            }

            SectionHeader(title: "About")
            VStack(spacing: 8) {
                NavRow(icon: "doc.text", title: "Licenses", subtitle: "Open-source notices", value: store.licenses.isEmpty ? nil : Format.count(store.licenses.count), route: .settings(.licenses))
                NavRow(icon: "info.circle", title: "About & Updates", subtitle: "Version, software update, project information", value: Updater.shared.updateAvailable ? "Update to \(Updater.shared.release?.version ?? "")" : SettingsStore.appVersion, route: .settings(.about))
            }
        }
        .onAppear {
            store.applyAppearance()
            store.loadEngineIfNeeded()
            store.loadAccessIfNeeded()
            store.loadAppDataIfNeeded()
            store.loadCachesIfNeeded()
            store.loadLicensesIfNeeded()
        }
    }

    private var fdaText: String {
        switch store.fullDiskAccessGranted {
        case .some(true): return "Granted"
        case .some(false): return "Not granted"
        case .none: return store.accessState.isLoading ? "Checking…" : "Unknown"
        }
    }

    private var fdaTint: Color {
        switch store.fullDiskAccessGranted {
        case .some(true): return Theme.success
        case .some(false): return Theme.danger
        case .none: return Theme.accent
        }
    }
}
