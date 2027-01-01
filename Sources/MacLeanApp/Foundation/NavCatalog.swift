import Foundation

/// A screen that can be opened by name: a section's first screen, or a page
/// in it that needs nothing chosen first (not one file, one process, one app).
struct NavDestination: Identifiable, Hashable {
    let section: AppSection
    /// Nil for the section's own first screen.
    let route: Route?
    let title: String
    let icon: String
    /// Other words someone might type when looking for it.
    let keywords: String
    /// A tab of its section; the others have a row on the page they belong to.
    let pinned: Bool
    /// The tab it belongs to. Nil when that is the section's first screen.
    var under: Route? = nil

    var id: String { route.map { "\(section.rawValue)/\($0)" } ?? section.rawValue }
    /// Where it is, for a list that mixes sections.
    var place: String { route == nil ? section.group.title : section.title }
}

/// Every screen that can be opened by name, in the order of the sidebar.
///
/// MacLean has nine sections and some two hundred screens, most of them a
/// row on a section's first screen or on a page below it. The catalog is what
/// lets them be found without knowing where they live: search reads all of
/// it. A section's main pages are its tabs (`pinned`), and every other page
/// has a row on the page it belongs to (`under`).
///
/// A thing has one page, in the section where somebody would look for it.
enum NavCatalog {
    static let all: [NavDestination] = AppSection.allCases.flatMap { [root($0)] + pages($0) }

    private static let byRoute: [Route: NavDestination] = Dictionary(
        all.compactMap { destination in destination.route.map { ($0, destination) } },
        uniquingKeysWith: { first, _ in first }
    )

    /// The tabs of a section.
    static func pinned(in section: AppSection) -> [NavDestination] {
        all.filter { $0.section == section && $0.pinned }
    }

    /// The catalog's entry for the screen on top at `location`, if it has one.
    static func destination(at location: Navigator.Location) -> NavDestination? {
        guard let top = location.path.last else { return all.first { $0.section == location.section && $0.route == nil } }
        return byRoute[top]
    }

    static func destination(for route: Route) -> NavDestination? { byRoute[route] }

    // MARK: Search

    /// The destinations that match every word of `query`, best first.
    ///
    /// A word matches the start of the title best, then the start of any word
    /// in it, its initials ("fda"), a keyword, and last the section's name,
    /// so that typing a section lists what is in it.
    static func search(_ query: String, in destinations: [NavDestination] = all, limit: Int = 40) -> [NavDestination] {
        let tokens = words(query)
        guard !tokens.isEmpty else { return [] }
        var found: [(score: Int, order: Int, destination: NavDestination)] = []
        for (order, destination) in destinations.enumerated() {
            if let score = score(destination, tokens) { found.append((score, order, destination)) }
        }
        return found.sorted { ($0.score, $0.order) < ($1.score, $1.order) }.prefix(limit).map(\.destination)
    }

    /// Lower is better; nil when a word of the query matches nothing.
    static func score(_ destination: NavDestination, _ tokens: [String]) -> Int? {
        let title = words(destination.title)
        let spaced = title.joined(separator: " ")
        let compact = title.joined()
        let initials = String(title.compactMap(\.first))
        let keys = words(destination.keywords)
        let section = words(destination.section.title)
        var total = 0
        for (position, token) in tokens.enumerated() {
            let rank: Int
            if position == 0, spaced.hasPrefix(token) || compact.hasPrefix(token) {
                rank = 0
            } else if title.contains(where: { $0.hasPrefix(token) }) {
                rank = 1
            } else if token.count > 1, initials.count > 1, initials.hasPrefix(token) {
                rank = 2
            } else if keys.contains(where: { $0.hasPrefix(token) }) {
                rank = 3
            } else if compact.contains(token) {
                rank = 4
            } else if section.contains(where: { $0.hasPrefix(token) }) {
                rank = 5
            } else if token.count > 2, keys.contains(where: { $0.contains(token) }) {
                rank = 6
            } else {
                return nil
            }
            total += rank * 10
        }
        // The very thing that was typed, then a section's first screen, the
        // tabs, and the rest.
        if spaced == tokens.joined(separator: " ") { total -= 5 }
        total += destination.route == nil ? 0 : (destination.pinned ? 1 : 2)
        return total
    }

    /// Lower-case words without accents or punctuation: "Wi-Fi & Co" is wi, fi, co.
    static func words(_ text: String) -> [String] {
        text.folding(options: [.diacriticInsensitive, .caseInsensitive], locale: nil)
            .lowercased()
            .split { !$0.isLetter && !$0.isNumber }
            .map(String.init)
    }

    // MARK: The screens

    private static func root(_ section: AppSection) -> NavDestination {
        let keywords: String
        switch section {
        case .dashboard: keywords = "dashboard home overview live system status activity"
        case .cleanup: keywords = "smart scan junk caches logs clean free space"
        case .apps: keywords = "apps uninstall remove programs"
        case .developer: keywords = "developer dev code programming homebrew brew terminal xcode"
        case .privacy: keywords = "traces history tracks"
        case .performance: keywords = "speed startup optimize slow"
        case .space: keywords = "space files disk folders"
        case .protection: keywords = "malware virus threats security scan"
        case .settings: keywords = "preferences options configuration"
        }
        return NavDestination(section: section, route: nil, title: section.title, icon: section.icon, keywords: keywords, pinned: false)
    }

    private static func page(
        _ section: AppSection, _ route: Route, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil
    ) -> NavDestination {
        NavDestination(section: section, route: route, title: route.title, icon: icon, keywords: keywords, pinned: pinned, under: under)
    }

    private static func pages(_ section: AppSection) -> [NavDestination] {
        switch section {
        case .dashboard: return dashboard
        case .cleanup: return cleanup
        case .apps: return apps
        case .developer: return developer
        case .privacy: return privacy
        case .performance: return performance
        case .space: return space
        case .protection: return protection
        case .settings: return settings
        }
    }

    private static var dashboard: [NavDestination] {
        func p(_ route: MonitorRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.dashboard, .monitor(route), icon, keywords, pinned: pinned, under: under)
        }
        return [
            p(.cpuOverview, "cpu", "processor load usage", pinned: true),
            p(.memoryOverview, "memorychip", "ram swap used free", pinned: true),
            p(.processList, "list.bullet.rectangle", "tasks activity monitor quit kill running", pinned: true),
            p(.diskOverview, "internaldrive", "storage ssd drive free space", pinned: true),
            p(.networkOverview, "network", "wifi ethernet upload download traffic interfaces internet", pinned: true),
            p(.battery, "battery.75", "power charge cycles health charging", pinned: true),
            p(.healthScore, "heart.text.square", "system health score"),
            p(.systemInfo, "desktopcomputer", "model chip macos version serial about this mac hardware", pinned: true),
            p(.cores, "square.grid.3x3", "per-core load performance efficiency", under: .monitor(.cpuOverview)),
            p(.loadAverage, "chart.line.uptrend.xyaxis", "run queue", under: .monitor(.cpuOverview)),
            p(.topCPU, "list.number", "busiest processes hogs", under: .monitor(.cpuOverview)),
            p(.memoryPressure, "gauge.medium", "swap compression", under: .monitor(.memoryOverview)),
            p(.topMemory, "list.number", "biggest processes ram hogs", under: .monitor(.memoryOverview)),
            p(.processUsers, "person.2", "users accounts", under: .monitor(.processList)),
            p(.diskIO, "arrow.up.arrow.down", "activity read write throughput io free space history", under: .monitor(.diskOverview)),
            p(.volumes, "externaldrive", "mounted disks drives", under: .monitor(.diskOverview)),
            p(.thermal, "thermometer.medium", "temperature heat hot throttling", under: .monitor(.cpuOverview)),
            p(.powerAssertions, "moon.zzz", "prevent sleep power assertions awake caffeinate", under: .monitor(.battery)),
        ]
    }

    private static var cleanup: [NavDestination] {
        func p(_ route: CleanupRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.cleanup, .cleanup(route), icon, keywords, pinned: pinned, under: under)
        }
        /// What a normal scan leaves out.
        func deep(_ route: ProtectionRoute, _ icon: String, _ keywords: String) -> NavDestination {
            page(.cleanup, .protection(route), icon, keywords, under: .protection(.deepScan))
        }
        return [
            p(.scanResults, "list.bullet.rectangle", "junk found smart scan", pinned: true),
            p(.reviewSelection, "checklist", "selected items clean now", under: .cleanup(.scanResults)),
            p(.largeFiles, Glyph.largeFile.rawValue, "big files found by the scan"),
            page(.cleanup, .protection(.deepScan), "scope", "deep scan mail photos versions protected stores hidden", pinned: true),
            p(.trash, Glyph.bin.rawValue, "empty bin", pinned: true),
            p(.rulesCatalog, "list.bullet.rectangle.portrait", "rules edit enable disable", pinned: true),
            p(.scanOptions, "slider.horizontal.3", "settings minimum size categories", pinned: true),
            p(.cleanupHistory, "chart.bar.xaxis", "space freed by day past", pinned: true),
            p(.systemJunk, Glyph.system.rawValue, "caches logs temporary files"),
            p(.devJunk, Glyph.developer.rawValue, "xcode derived data simulators caches developer junk"),
            p(.browserCaches, Glyph.browser.rawValue, "safari chrome firefox edge cache"),
            p(.updateLeftovers, Glyph.update.rawValue, "installers updates old"),
            p(.cautionItems, "exclamationmark.triangle", "caution risky check", under: .cleanup(.scanResults)),
            p(.rootItems, "person.badge.key", "admin password system sudo", under: .protection(.deepScan)),
            p(.cleanResult, "checkmark.circle", "last result undo restore", under: .cleanup(.scanResults)),
            p(.newRule, "plus.circle", "custom rule add folder", under: .cleanup(.rulesCatalog)),
            deep(.mailTrash, "envelope", "deleted messages email"),
            deep(.photosDuplicates, "photo.on.rectangle", "identical originals"),
            deep(.photoLibraries, "photo.stack", "photos library"),
            deep(.documentVersions, "doc.on.doc", "autosave revisions"),
            deep(.deletedUsers, "person.crop.circle.badge.xmark", "old accounts"),
            deep(.systemCaches, "tray.full", "library caches var log diagnostics"),
        ]
    }

    private static var apps: [NavDestination] {
        func p(_ route: AppsRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.apps, .apps(route), icon, keywords, pinned: pinned, under: under)
        }
        return [
            p(.allApps, "list.bullet", "installed apps uninstall remove", pinned: true),
            p(.unusedApps, "calendar.badge.clock", "not used old forgotten", pinned: true),
            p(.largeApps, Glyph.largeApp.rawValue, "biggest apps", under: .apps(.allApps)),
            p(.orphans, "folder.badge.questionmark", "remnants orphaned data removed apps", pinned: true),
            // Tools that act on apps, wherever their screens were first built.
            page(.apps, .homebrew(.appUpdates), "arrow.down.app", "app updates sparkle app store third-party upgrades newer versions", pinned: true),
            p(.slimApps, "arrow.down.right.and.arrow.up.left", "slim apps smaller intel code universal translations thin lipo mo slim", pinned: true),
            page(.apps, .protection(.translations), "character.bubble", "languages lproj localizations unused translations smaller", under: .apps(.slimApps)),
            page(.apps, .protection(.universalBinaries), "cpu", "thin architecture slices intel universal binaries lipo", under: .apps(.slimApps)),
            page(.apps, .homebrew(.pkgReceipts), "shippingbox", "pkg package receipts installer forget pkgutil"),
            p(.extensions, "puzzlepiece.extension", "plug-ins preference panes importers savers"),
            p(.runningApps, "play.circle", "quit force open now"),
            p(.systemUpdates, "laptopcomputer.and.arrow.down", "macos software update pending", pinned: true),
            p(.recentApps, "clock", "new apps latest", under: .apps(.allApps)),
            p(.vendors, "building.2", "developer publisher company", under: .apps(.allApps)),
            p(.appStoreApps, "bag", "mac app store", under: .apps(.allApps)),
            p(.otherApps, "globe", "downloaded packages outside store", under: .apps(.allApps)),
            p(.architectures, "cpu", "intel apple silicon universal rosetta", under: .apps(.allApps)),
        ]
    }

    /// Code, packages and the terminal: Homebrew, project build folders,
    /// developer caches and the command-line tool, wherever their screens live.
    /// Code work: project build folders, each toolchain, Homebrew and the
    /// command-line tool, wherever their screens live.
    private static var developer: [NavDestination] {
        func brew(_ route: HomebrewRoute, _ icon: String, _ keywords: String = "") -> NavDestination {
            page(.developer, .homebrew(route), icon, keywords, under: .homebrew(.overview))
        }
        let tools = DeveloperModule.tools.map { tool in
            page(.developer, .developer(.tool(tool.id)), tool.icon, tool.keywords, pinned: tool.id != "docker")
        }
        return [
            page(.developer, .space(.projectArtifacts), "folder.badge.gearshape",
                 "purge project build files node_modules target build dist venv pods dependencies mo purge", pinned: true),
        ] + tools + [
            page(.developer, .cleanup(.aiData), Glyph.models.rawValue, "models llm assistants ollama hugging face"),
            page(.developer, .homebrew(.overview), "mug", "homebrew brew formulae casks packages", pinned: true),
            brew(.installed, "shippingbox", "installed packages formulae casks brew list uninstall remove"),
            brew(.outdated, "arrow.triangle.2.circlepath", "outdated updates upgrade newer versions brew"),
            brew(.services, "gearshape.2", "brew services start stop daemon"),
            brew(.search, "magnifyingglass", "search find install brew packages"),
            brew(.taps, "spigot", "brew tap repositories"),
            brew(.maintenance, "wrench.and.screwdriver", "brew update cleanup doctor maintenance"),
            page(.developer, .settings(.cliInstall), "terminal", "command line cli install path shell completion zsh bash fish terminal", pinned: true),
        ]
    }

    private static var privacy: [NavDestination] {
        func p(_ route: PrivacyRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.privacy, .privacy(route), icon, keywords, pinned: pinned, under: under)
        }
        return [
            p(.allItems, "list.bullet", "traces everything", pinned: true),
            p(.browsers, Glyph.browser.rawValue, "safari chrome firefox history cookies cache", pinned: true),
            p(.permissions, "lock.shield", "tcc camera microphone screen recording access", pinned: true),
            p(.recentItems, "clock", "recent documents apps servers", pinned: true),
            p(.quarantineEvents, "arrow.down.circle", "downloaded files quarantine", pinned: true),
            p(.shellHistory, "terminal", "zsh bash commands terminal", pinned: true),
            p(.clipboard, "doc.on.clipboard", "pasteboard copy paste"),
            p(.wifiNetworks, "wifi", "wifi known networks"),
            p(.savedState, "macwindow.on.rectangle", "window restore snapshots resume"),
            p(.quickLookCache, "eye", "thumbnails previews"),
            p(.result, "checkmark.seal", "last clean"),
        ]
    }

    private static var performance: [NavDestination] {
        func p(_ route: PerformanceRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.performance, .performance(route), icon, keywords, pinned: pinned, under: under)
        }
        var items: [NavDestination] = [
            p(.startupItems, "power", "launch agents daemons login boot background", pinned: true),
            p(.loginItems, "person.crop.square", "open at login", pinned: true),
            p(.maintenance, "wrench.and.screwdriver", "tasks scripts repair fix", pinned: true),
            p(.snapshots, "externaldrive.badge.timemachine", "time machine apfs", pinned: true),
            p(.freeRAM, "memorychip", "purge memory", pinned: true),
            p(.freeSwap, "arrow.left.arrow.right", "swap swapfile vm quit apps memory out of ram", pinned: true),
            page(.performance, .apps(.loginItems), "link", "launch items agents daemons owner app unmatched leftovers", under: .performance(.startupItems)),
            p(.userAgents, "person", "launchagents user", under: .performance(.startupItems)),
            p(.globalAgents, "person.3", "launchagents all users", under: .performance(.startupItems)),
            p(.launchDaemons, "gearshape.2", "launchdaemons system services", under: .performance(.startupItems)),
            p(.brokenItems, "exclamationmark.triangle", "missing binary dead", under: .performance(.startupItems)),
            p(.runningItems, "play.circle", "loaded active", under: .performance(.startupItems)),
            p(.maintenanceHistory, "clock.arrow.circlepath", "past tasks output", under: .performance(.maintenance)),
            p(.flushDNS, "network", "internet resolver fix websites", under: .performance(.maintenance)),
            p(.reindexLaunchServices, "arrow.triangle.2.circlepath", "open with menu duplicates default apps", under: .performance(.maintenance)),
            p(.rebuildSpotlight, "magnifyingglass", "search index mds", under: .performance(.maintenance)),
            p(.clearFontCaches, "textformat", "fonts garbled", under: .performance(.maintenance)),
        ]
        if PerformanceTask.runPeriodicScripts.isAvailable {
            items.append(p(.runPeriodicScripts, "calendar", "daily weekly monthly periodic", under: .performance(.maintenance)))
        }
        items.append(contentsOf: [
            p(.verifyDisk, "checkmark.shield", "first aid disk utility check", under: .performance(.maintenance)),
            p(.repairHomePermissions, "house", "home folder access", under: .performance(.maintenance)),
            p(.thinSnapshots, "scissors", "time machine reclaim space", under: .performance(.snapshots)),
        ])
        return items
    }

    private static var space: [NavDestination] {
        func p(_ route: SpaceRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.space, .space(route), icon, keywords, pinned: pinned, under: under)
        }
        return [
            p(.lensHome, "chart.pie", "disk map folders by size treemap what takes space", pinned: true),
            p(.largeOldFiles, Glyph.largeFile.rawValue, "big files", pinned: true),
            p(.duplicates, "doc.on.doc", "identical copies same", pinned: true),
            p(.similarImages, "photo.stack", "photos pictures alike", pinned: true),
            p(.downloads, "arrow.down.circle", "downloads folder", pinned: true),
            p(.fileTypes, "chart.bar.doc.horizontal", "video audio images documents kinds", pinned: true),
            p(.cloud, "icloud", "icloud dropbox google drive onedrive", pinned: true),
            p(.diskImages, Glyph.diskImage.rawValue, "dmg iso"),
            p(.archives, "doc.zipper", "zip pkg tar rar 7z"),
            p(.emptyFolders, "folder.badge.minus", "nothing inside"),
            p(.mailAttachments, "paperclip", "email"),
            p(.extensions, "textformat", "by extension suffix", under: .space(.fileTypes)),
            p(.cloudLargeFiles, Glyph.largeFile.rawValue, "big files synced", under: .space(.cloud)),
        ]
    }

    private static var protection: [NavDestination] {
        func p(_ route: ProtectionRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.protection, .protection(route), icon, keywords, pinned: pinned, under: under)
        }
        return [
            p(.findings, "exclamationmark.triangle", "threats malware results detections", pinned: true),
            p(.profiles, "slider.horizontal.3", "fast default smart protected folders paranoid", pinned: true),
            p(.realtime, "dot.radiowaves.left.and.right", "background agent watch live", pinned: true),
            p(.quarantine, "lock.doc", "isolated files restore", pinned: true),
            p(.alerts, "bell.badge", "warnings notifications", pinned: true),
            p(.history, "clock.arrow.circlepath", "past scans", pinned: true),
            p(.scanRun, "waveform.path.ecg", "current scan progress running"),
            p(.watchedPaths, "folder", "monitored paths", under: .protection(.realtime)),
        ]
    }

    private static var settings: [NavDestination] {
        func p(_ route: SettingsRoute, _ icon: String, _ keywords: String = "", pinned: Bool = false, under: Route? = nil) -> NavDestination {
            page(.settings, .settings(route), icon, keywords, pinned: pinned, under: under)
        }
        return [
            p(.general, "gearshape", "appearance theme dark light text size removal mode delete permanently", pinned: true),
            p(.monitoring, "waveform.path.ecg", "sampling interval live", pinned: true),
            p(.menuBar, "menubar.rectangle", "dock open at login launch panel icon", pinned: true),
            p(.fullDiskAccess, "lock.shield", "permission protected locations", pinned: true),
            p(.shortcuts, "keyboard", "keys hotkeys", pinned: true),
            p(.about, "info.circle", "version update release", pinned: true),
            p(.history, "clock.arrow.circlepath", "everything done log"),
            p(.statistics, "chart.bar.xaxis", "charts totals"),
            p(.permissionsGuide, "questionmark.circle", "what each permission unlocks", under: .settings(.fullDiskAccess)),
            p(.appData, "folder", "application support reset files"),
            p(.caches, "tray.full", "cache corpus yara space lens maps temporary clear"),
            p(.licenses, "doc.text", "open source notices", under: .settings(.about)),
        ]
    }
}
