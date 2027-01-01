import AppKit
import MacLeanCore
import QuartzCore
import SwiftUI

/// Opt-in UI smoke run: `MACLEAN_SMOKE_DIR=/some/dir` hosts the shell in its
/// own window (works even while the screen is locked), visits every section
/// root and every argument-free route, renders each into a PNG, then quits.
/// Never active in normal launches.
@MainActor
enum SmokeTest {
    private static var started = false

    static var directory: URL? {
        ProcessInfo.processInfo.environment["MACLEAN_SMOKE_DIR"].map { URL(fileURLWithPath: $0) }
    }

    static let routes: [(AppSection, Route)] = [
        (.dashboard, .monitor(.healthScore)),
        (.dashboard, .monitor(.cpuOverview)),
        (.dashboard, .monitor(.cores)),
        (.dashboard, .monitor(.loadAverage)),
        (.dashboard, .monitor(.topCPU)),
        (.dashboard, .monitor(.memoryOverview)),
        (.dashboard, .monitor(.memoryPressure)),
        (.dashboard, .monitor(.topMemory)),
        (.dashboard, .monitor(.processList)),
        (.dashboard, .monitor(.processUsers)),
        (.dashboard, .monitor(.diskOverview)),
        (.dashboard, .monitor(.diskIO)),
        (.dashboard, .monitor(.volumes)),
        (.dashboard, .monitor(.networkOverview)),
        (.dashboard, .monitor(.battery)),
        (.dashboard, .monitor(.thermal)),
        (.dashboard, .monitor(.powerAssertions)),
        (.dashboard, .monitor(.systemInfo)),
        (.cleanup, .cleanup(.scanResults)),
        (.cleanup, .cleanup(.reviewSelection)),
        (.cleanup, .cleanup(.cleanResult)),
        (.cleanup, .cleanup(.cautionItems)),
        (.cleanup, .cleanup(.rootItems)),
        (.cleanup, .cleanup(.trash)),
        (.cleanup, .cleanup(.largeFiles)),
        (.cleanup, .cleanup(.devJunk)),
        (.cleanup, .cleanup(.browserCaches)),
        (.cleanup, .cleanup(.aiData)),
        (.cleanup, .cleanup(.updateLeftovers)),
        (.cleanup, .cleanup(.systemJunk)),
        (.cleanup, .cleanup(.rulesCatalog)),
        (.cleanup, .cleanup(.scanOptions)),
        (.cleanup, .cleanup(.cleanupHistory)),
        (.cleanup, .cleanup(.newRule)),
        (.cleanup, .cleanup(.ruleDetail("user-caches"))),
        (.cleanup, .cleanup(.ruleEditor("user-caches"))),
        (.apps, .apps(.allApps)),
        (.apps, .apps(.unusedApps)),
        (.apps, .apps(.largeApps)),
        (.apps, .apps(.recentApps)),
        (.apps, .apps(.vendors)),
        (.apps, .apps(.appStoreApps)),
        (.apps, .apps(.otherApps)),
        (.apps, .apps(.architectures)),
        (.apps, .apps(.orphans)),
        (.space, .space(.lensHome)),
        (.apps, .apps(.extensions)),
        (.apps, .apps(.runningApps)),
        (.performance, .apps(.loginItems)),
        (.apps, .apps(.systemUpdates)),
        (.privacy, .privacy(.allItems)),
        (.privacy, .privacy(.browsers)),
        (.privacy, .privacy(.recentItems)),
        (.privacy, .privacy(.permissions)),
        (.privacy, .privacy(.savedState)),
        (.privacy, .privacy(.quarantineEvents)),
        (.privacy, .privacy(.shellHistory)),
        (.privacy, .privacy(.clipboard)),
        (.privacy, .privacy(.wifiNetworks)),
        (.privacy, .privacy(.quickLookCache)),
        (.privacy, .privacy(.result)),
        (.performance, .performance(.startupItems)),
        (.performance, .performance(.userAgents)),
        (.performance, .performance(.globalAgents)),
        (.performance, .performance(.launchDaemons)),
        (.performance, .performance(.brokenItems)),
        (.performance, .performance(.runningItems)),
        (.performance, .performance(.loginItems)),
        (.performance, .performance(.snapshots)),
        (.performance, .performance(.maintenance)),
        (.performance, .performance(.maintenanceHistory)),
        (.performance, .performance(.flushDNS)),
        (.performance, .performance(.reindexLaunchServices)),
        (.performance, .performance(.rebuildSpotlight)),
        (.performance, .performance(.clearFontCaches)),
        (.performance, .performance(.runPeriodicScripts)),
        (.performance, .performance(.verifyDisk)),
        (.performance, .performance(.repairHomePermissions)),
        (.performance, .performance(.thinSnapshots)),
        (.performance, .performance(.freeRAM)),
        (.space, .space(.largeOldFiles)),
        (.space, .space(.duplicates)),
        (.space, .space(.similarImages)),
        (.space, .space(.diskImages)),
        (.space, .space(.projectArtifacts)),
        (.space, .space(.downloads)),
        (.space, .space(.fileTypes)),
        (.space, .space(.extensions)),
        (.space, .space(.cloud)),
        (.space, .space(.cloudLargeFiles)),
        (.space, .space(.mailAttachments)),
        (.space, .space(.emptyFolders)),
        (.space, .space(.archives)),
        (.protection, .protection(.profiles)),
        (.protection, .protection(.scanRun)),
        (.protection, .protection(.findings)),
        (.protection, .protection(.history)),
        (.protection, .protection(.quarantine)),
        (.protection, .protection(.realtime)),
        (.protection, .protection(.watchedPaths)),
        (.protection, .protection(.alerts)),
        (.settings, .settings(.menuBar)),
        (.cleanup, .protection(.deepScan)),
        (.cleanup, .protection(.mailTrash)),
        (.cleanup, .protection(.photosDuplicates)),
        (.cleanup, .protection(.photoLibraries)),
        (.cleanup, .protection(.documentVersions)),
        (.cleanup, .protection(.deletedUsers)),
        (.cleanup, .protection(.systemCaches)),
        (.protection, .protection(.universalBinaries)),
        (.protection, .protection(.translations)),
        (.settings, .settings(.general)),
        (.settings, .settings(.monitoring)),
        (.settings, .settings(.history)),
        (.settings, .settings(.statistics)),
        (.settings, .settings(.fullDiskAccess)),
        (.settings, .settings(.permissionsGuide)),
        (.settings, .settings(.cliInstall)),
        (.settings, .settings(.appData)),
        (.settings, .settings(.caches)),
        (.settings, .settings(.shortcuts)),
        (.settings, .settings(.licenses)),
        (.settings, .settings(.about)),
    ]

    /// Keeps a test run out of the way of whoever works on this Mac: no Dock
    /// icon, never the app in front, every window behind the wallpaper and
    /// deaf to the real mouse. Events made by the checks still arrive.
    static func stayBehind() {
        let center = NotificationCenter.default
        func tuck() {
            if NSApp.activationPolicy() != .accessory { NSApp.setActivationPolicy(.accessory) }
            let behind = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.desktopWindow)) - 1)
            for window in NSApp.windows where window.level != behind {
                window.level = behind
                window.ignoresMouseEvents = true
                window.collectionBehavior = [.stationary, .ignoresCycle]
            }
            if NSApp.isActive { NSApp.deactivate() }
        }
        for name in [NSApplication.willFinishLaunchingNotification, NSApplication.didFinishLaunchingNotification,
                     NSApplication.didUpdateNotification, NSApplication.didBecomeActiveNotification,
                     NSWindow.didUpdateNotification, NSWindow.didBecomeKeyNotification, NSWindow.didChangeOcclusionStateNotification] {
            center.addObserver(forName: name, object: nil, queue: nil) { _ in MainActor.assumeIsolated { tuck() } }
        }
    }

    static func runIfRequested() {
        guard let directory, !started else { return }
        started = true
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let env = ProcessInfo.processInfo.environment
        if env["MACLEAN_SMOKE_NAVSTRESS"] != nil || env["MACLEAN_SMOKE_SCROLLCHECK"] != nil {
            runIdle(seconds: [1], directory: directory)
            return
        }
        if let seconds = idleSeconds {
            runIdle(seconds: seconds, directory: directory)
            return
        }
        let dwell = Double(env["MACLEAN_SMOKE_DWELL"] ?? "") ?? 2
        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: smokeSize.width, height: smokeSize.height),
            styleMask: [.titled, .resizable],
            backing: .buffered,
            defer: false
        )
        window.contentView = NSHostingView(rootView: RootShell(smoke: true).frame(width: smokeSize.width, height: smokeSize.height))
        window.orderFrontRegardless()
        var log = ""
        Task { @MainActor in
            // The capture window is never the app in front, and may not be on
            // screen at all; the screens are still captured live.
            LiveVisibility.shared.forced = .window
            SystemMonitor.shared.start()
            // MACLEAN_SMOKE_WARMUP=seconds lets live graphs fill before the first capture.
            let warmup = Double(env["MACLEAN_SMOKE_WARMUP"] ?? "") ?? 2
            try? await Task.sleep(nanoseconds: UInt64(warmup * 1_000_000_000))
            let nav = Navigator.shared
            var index = 0
            for section in AppSection.allCases {
                nav.go(section)
                nav.popToRoot()
                try? await Task.sleep(nanoseconds: UInt64(dwell * 1_000_000_000))
                index += 1
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-%@.png", index, section.rawValue)))
                log += "ok root \(section.rawValue)\n"
            }
            if env["MACLEAN_SMOKE_SCAN"] != nil {
                // Read-only Smart Scan to capture the live verbose views.
                nav.go(.cleanup)
                nav.popToRoot()
                CleanupStore.shared.scan()
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                index += 1
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-scan-live.png", index)))
                nav.go(.cleanup)
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                index += 1
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-scan-console-live.png", index)))
                while CleanupStore.shared.scanState.isLoading {
                    try? await Task.sleep(nanoseconds: 500_000_000)
                }
                try? await Task.sleep(nanoseconds: 800_000_000)
                index += 1
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-scan-console-done.png", index)))
                nav.popToRoot()
                try? await Task.sleep(nanoseconds: 800_000_000)
                index += 1
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-scan-hub-done.png", index)))
                log += "ok scan \(ScanTrace.shared.lines.count) lines, \(ScanTrace.shared.rulesDone) rules\n"
            }
            if env["MACLEAN_SMOKE_PANES"] != nil {
                let panes: [SystemPane] = SystemPane.Anchor.allCases.map { .privacy($0) } + [
                    .privacySecurity, .fileVault, .loginItems, .extensions, .softwareUpdate, .battery, .network, .wifi,
                    .bluetooth, .storage, .spotlight, .timeMachine, .startupDisk, .usersGroups, .sharing,
                    .notifications(bundleID: "com.apple.Safari"), .general, .about, .profiles, .systemExtensions,
                ]
                log += "panes: \(SettingsCatalog.shared.summary)\n"
                for pane in panes { log += "pane \(pane.path) -> \(pane.urlString)\n" }
            }
            if env["MACLEAN_SMOKE_LENS"] != nil {
                log += await lensTest(window: window, directory: directory, index: &index)
                try? log.write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
            }
            if env["MACLEAN_SMOKE_MENU"] != nil {
                // Render the menu bar popover in both appearances.
                for (name, appearance) in [("light", NSAppearance.Name.aqua), ("dark", NSAppearance.Name.darkAqua)] {
                    let host = NSHostingView(rootView: MenuBarPanel())
                    let panel = NSWindow(contentRect: NSRect(x: 80, y: 80, width: 360, height: 640), styleMask: [.borderless], backing: .buffered, defer: false)
                    panel.appearance = NSAppearance(named: appearance)
                    panel.contentView = host
                    host.setFrameSize(host.fittingSize)
                    panel.setContentSize(host.fittingSize)
                    panel.orderFront(nil)
                    try? await Task.sleep(nanoseconds: 4_000_000_000)
                    host.setFrameSize(host.fittingSize)
                    panel.setContentSize(host.fittingSize)
                    try? await Task.sleep(nanoseconds: 500_000_000)
                    index += 1
                    snapshot(panel, to: directory.appendingPathComponent(String(format: "%03d-menubar-\(name).png", index)))
                    log += "menu bar panel (\(name)): \(Int(host.fittingSize.width))×\(Int(host.fittingSize.height)) · CPU \(Int(SystemMonitor.shared.latest.cpu.total * 100))% · processes \(SystemMonitor.shared.processes.count)\n"
                    panel.orderOut(nil)
                }
                try? log.write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
            }
            if env["MACLEAN_SMOKE_RESCUE"] != nil {
                // A file the user cannot delete: it sits in a read-only folder.
                let base = FileManager.default.temporaryDirectory.appendingPathComponent("maclean-rescue-\(UUID().uuidString)")
                let locked = base.appendingPathComponent("Locked Leftovers")
                try? FileManager.default.createDirectory(at: locked, withIntermediateDirectories: true)
                let victim = locked.appendingPathComponent("com.example.helper.plist")
                try? Data("x".utf8).write(to: victim)
                try? FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: locked.path)
                var summary = RemovalSummary()
                do { try FileManager.default.removeItem(at: victim) } catch { summary.failures = [(victim.path, error.localizedDescription)] }
                summary.failures.append(("/System/Library/CoreServices/Finder.app", "Operation not permitted"))
                _ = ActivityLog.shared.record("Apps", "Remove leftovers", summary)
                let rescue = RemovalRescue.shared
                // The engine is asked what a retry could help before the sheet opens.
                for _ in 0..<40 where !rescue.isPresented { try? await Task.sleep(nanoseconds: 250_000_000) }
                var rlog = "rescue: offered=\(rescue.isPresented) items=\(rescue.items.count) elevatable=\(rescue.elevatable.count)\n"
                @MainActor func render(_ name: String) {
                    for (suffix, appearance) in [("light", NSAppearance.Name.aqua), ("dark", NSAppearance.Name.darkAqua)] {
                        let host = NSHostingView(rootView: RemovalRescueSheet())
                        let panel = NSWindow(contentRect: NSRect(x: 80, y: 80, width: 640, height: 600), styleMask: [.borderless], backing: .buffered, defer: false)
                        panel.appearance = NSAppearance(named: appearance)
                        panel.contentView = host
                        host.setFrameSize(NSSize(width: 640, height: host.fittingSize.height))
                        panel.setContentSize(NSSize(width: 640, height: host.fittingSize.height))
                        panel.orderFront(nil)
                        index += 1
                        snapshot(panel, to: directory.appendingPathComponent(String(format: "%03d-rescue-\(name)-\(suffix).png", index)))
                        panel.orderOut(nil)
                    }
                }
                try? await Task.sleep(nanoseconds: 600_000_000)
                render("offer")
                // Unlock so the (non-elevated, test-mode) retry can succeed for one item…
                rescue.retryAsAdministrator()
                for _ in 0..<40 where rescue.stage == .running { try? await Task.sleep(nanoseconds: 250_000_000) }
                rlog += "rescue after retry (locked): stage=\(rescue.stage) left=\(rescue.items.map(\.path))\n"
                render("failed")
                rescue.dismiss()
                try? FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: locked.path)
                try? FileManager.default.removeItem(at: base)
                try? (log + rlog).write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
                log += rlog
            }
            if env["MACLEAN_SMOKE_SELECTBAR"] != nil {
                let bars = VStack(alignment: .leading, spacing: 14) {
                    ForEach([(0, 0), (12, 2_400_000_000), (48, 9_100_000_000)], id: \.0) { state in
                        SelectionBar(selectedCount: state.0, totalCount: 48, selectedBytes: Int64(state.1), actionTitle: "Remove Leftovers",
                                     onSelectAll: {}, onSelectNone: {}, action: {})
                    }
                    Text("narrow").font(Type.number(10)).foregroundStyle(Theme.muted)
                    SelectionBar(selectedCount: 12, totalCount: 48, selectedBytes: 2_400_000_000, actionTitle: "Remove Leftovers",
                                 onSelectAll: {}, onSelectNone: {}, action: {})
                        .frame(width: 380)
                }
                .padding(20).frame(width: 760).background(Theme.paper)
                let host = NSHostingView(rootView: bars)
                let panel = NSWindow(contentRect: NSRect(x: 80, y: 80, width: 760, height: 500), styleMask: [.borderless], backing: .buffered, defer: false)
                panel.contentView = host
                panel.setContentSize(host.fittingSize)
                panel.orderFront(nil)
                try? await Task.sleep(nanoseconds: 500_000_000)
                index += 1
                snapshot(panel, to: directory.appendingPathComponent(String(format: "%03d-selectbar.png", index)))
                panel.orderOut(nil)
            }
            if env["MACLEAN_SMOKE_LENS_DISK"] != nil {
                let store = LensStore.shared
                let nav = Navigator.shared
                nav.go(.space, .space(.lens("/")))
                store.scan("/", force: true)
                let started = Date()
                try? await Task.sleep(nanoseconds: 8_000_000_000)
                index += 1
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-disk-progress.png", index)))
                while store.sessions["/"]?.state.isLoading == true, Date().timeIntervalSince(started) < 1200 {
                    try? await Task.sleep(nanoseconds: 1_000_000_000)
                }
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                if let root = store.item("/"), let disk = SpaceLensHomeScreen.volume("/") {
                    let used = disk.physicalUsed
                    log += "admin pipeline: \(store.sessions["/"]?.elevated == true ? "used" : "not used")\(store.sessions["/"]?.note.map { " · " + $0 } ?? "")\n"
                    log += "disk scan: \(Format.bytes(root.bytes)) found of \(Format.bytes(used)) used · \(Format.count(root.files)) files · \(Format.count(root.folders)) folders · \(root.unreadable) unreadable · \(String(format: "%.0f", Date().timeIntervalSince(started))) s\n"
                    // APFS clones are counted per file (like du), so allow 10 %.
                    log += (root.bytes <= used + used / 10 ? "PASS" : "FAIL") + " no double counting: found within 10 % of used space\n"
                    for child in root.children.prefix(8) { log += "  \(child.name): \(Format.bytes(child.bytes))\n" }
                } else {
                    log += "FAIL disk scan did not finish\n"
                }
                index += 1
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-disk-map.png", index)))
                store.unload("/")
                try? log.write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
            }
            if env["MACLEAN_SMOKE_LEFTOVERS"] != nil {
                log += await leftoverTest(window: window, directory: directory, index: &index)
                try? log.write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
            }
            if env["MACLEAN_SMOKE_ACTION"] != nil {
                log += await actionTest(window: window, directory: directory, index: &index)
                try? log.write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
            }
            for (section, route) in routes {
                nav.go(section, route)
                try? await Task.sleep(nanoseconds: UInt64(dwell * 1_000_000_000))
                index += 1
                let name = String(describing: route).replacingOccurrences(of: "/", with: "_")
                snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-%@.png", index, name)))
                log += "ok \(name)\n"
                try? log.write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
            }
            log += "DONE \(index) screens\n"
            try? log.write(to: directory.appendingPathComponent("progress.log"), atomically: true, encoding: .utf8)
            NSApp.terminate(nil)
        }
    }

    /// End-to-end check of the selection dock on dummy files the test creates
    /// itself in ~/.maclean-smoketest, removed by the engine in whichever mode
    /// Settings → General sets: the checks only ask that the files are gone.
    static func actionTest(window: NSWindow, directory: URL, index: inout Int) async -> String {
        var out = ""
        func check(_ ok: Bool, _ text: String) { out += (ok ? "PASS " : "FAIL ") + text + "\n" }
        func shot(_ name: String) {
            index += 1
            snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-%@.png", index, name)))
        }
        let fm = FileManager.default
        let folder = EngineActions.home.appendingPathComponent(".maclean-smoketest")
        try? fm.removeItem(at: folder)
        try? fm.createDirectory(at: folder, withIntermediateDirectories: true)
        let names = ["one.bin", "two.bin", "three.bin"]
        for name in names {
            try? Data(repeating: 0x5A, count: 300_000).write(to: folder.appendingPathComponent(name))
        }
        let ruleID = "custom-smoketest"
        let created = RuleLab.shared.saveCustom(CustomRule(id: ruleID, title: "Smoke test files", category: .system, relativePath: "~/.maclean-smoketest", mode: .contents, risk: .safe, autoselect: false))
        check(created, "custom rule created")
        let store = CleanupStore.shared
        await store.rescan(.system)
        let paths = Set(store.items(rule: ruleID).map(\.path))
        check(paths.count == 3, "scan found \(paths.count)/3 test files through the custom rule")
        store.selection = paths
        let nav = Navigator.shared
        nav.go(.cleanup, .cleanup(.ruleGroup(ruleID)))
        try? await Task.sleep(nanoseconds: 1_500_000_000)
        let dock = SelectionDock.shared
        check(dock.active?.selected == 3, "dock shows \(dock.active?.selected ?? 0) selected, action \(dock.active?.title ?? "none")")
        shot("dock-selected")

        dock.send(.selectNone)
        try? await Task.sleep(nanoseconds: 800_000_000)
        check(store.selection.isDisjoint(with: paths) && dock.active == nil, "dock Clear deselects and hides the dock")
        shot("dock-cleared")

        store.selection.insert(paths.first ?? "")
        try? await Task.sleep(nanoseconds: 800_000_000)
        check(dock.active?.selected == 1, "dock reappears for a single checkbox (\(dock.active?.selected ?? 0))")
        dock.send(.selectAll)
        try? await Task.sleep(nanoseconds: 800_000_000)
        check(paths.isSubset(of: store.selection) && dock.active?.selected == 3, "dock Select all selects the whole list")
        shot("dock-select-all")

        dock.send(.run)
        try? await Task.sleep(nanoseconds: 500_000_000)
        while store.cleaning { try? await Task.sleep(nanoseconds: 300_000_000) }
        try? await Task.sleep(nanoseconds: 1_200_000_000)
        let left = names.filter { fm.fileExists(atPath: folder.appendingPathComponent($0).path) }
        check(left.isEmpty, "dock action cleaned the files (\(left.count) left in place)")
        check(store.lastClean?.removed.count == 3, "engine reports \(store.lastClean?.removed.count ?? 0) removed, \(store.lastClean?.failures.count ?? 0) failures")
        check(nav.path.last == .cleanup(.cleanResult), "navigated to the cleanup result")
        shot("dock-clean-result")

        RuleLab.shared.deleteCustom(ruleID)
        try? fm.removeItem(at: folder)
        check(!EngineRules.isCustom(ruleID), "custom rule removed")
        return out
    }

    /// End-to-end check of leftover detection and removal: creates files of a
    /// made-up app that was never installed, removes them from the app group
    /// screen through the dock, and verifies they are gone.
    static func leftoverTest(window: NSWindow, directory: URL, index: inout Int) async -> String {
        var out = ""
        func check(_ ok: Bool, _ text: String) { out += (ok ? "PASS " : "FAIL ") + text + "\n" }
        func shot(_ name: String) {
            index += 1
            snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-%@.png", index, name)))
        }
        let fm = FileManager.default
        let id = "com.smokeprobe.ghostwriter"
        let lib = EngineActions.home.appendingPathComponent("Library")
        let old = Date().addingTimeInterval(-120 * 86_400)
        let files = [
            "Application Support/\(id)/library.db",
            "Caches/\(id)/blob.cache",
            "Caches/\(id).ShipIt/update.zip",
            "HTTPStorages/\(id)/httpstorages.sqlite",
        ]
        var tops: [URL] = []
        for relative in files {
            let url = lib.appendingPathComponent(relative)
            try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? Data(repeating: 0x42, count: 200_000).write(to: url)
            let top = lib.appendingPathComponent(relative.split(separator: "/").prefix(2).joined(separator: "/"))
            tops.append(top)
            try? fm.setAttributes([.modificationDate: old], ofItemAtPath: url.path)
            try? fm.setAttributes([.modificationDate: old], ofItemAtPath: top.path)
        }
        let prefs = lib.appendingPathComponent("Preferences/\(id).plist")
        try? (["CFBundleName": "Ghostwriter"] as NSDictionary).write(to: prefs)
        try? fm.setAttributes([.modificationDate: old], ofItemAtPath: prefs.path)
        tops.append(prefs)

        let store = AppsStore.shared
        let nav = Navigator.shared
        nav.go(.apps, .apps(.orphans))
        store.loadOrphans(force: true)
        try? await Task.sleep(nanoseconds: 500_000_000)
        while store.orphansState.isLoading { try? await Task.sleep(nanoseconds: 300_000_000) }
        try? await Task.sleep(nanoseconds: 1_000_000_000)
        shot("leftovers-list")
        let group = store.orphanGroup(id)
        check(group != nil, "engine found the probe app (\(store.visibleOrphans.count) apps with leftovers)")
        for item in group?.items ?? [] { out += "  item \(item.group): \(item.path)\n" }
        check(group?.items.count == 5, "probe group has \(group?.items.count ?? 0)/5 items in \(group?.locations.count ?? 0) locations")
        check(group?.displayName == "Ghostwriter", "display name read from preferences: \(group?.displayName ?? "-")")
        check(group?.confidence == .high, "confidence \(group?.confidence.title ?? "-")")

        nav.push(.apps(.orphanGroup(id)))
        try? await Task.sleep(nanoseconds: 1_200_000_000)
        shot("leftovers-group")
        let dock = SelectionDock.shared
        let paths = group?.items.map(\.path) ?? []
        // Like a user: tick one box (the dock appears), then use the dock's Select all.
        store.leftoverSelection.insert(paths.first ?? "")
        try? await Task.sleep(nanoseconds: 800_000_000)
        check(dock.active?.selected == 1, "dock appears after ticking one item (\(dock.active?.title ?? "none"))")
        dock.send(.selectAll)
        try? await Task.sleep(nanoseconds: 800_000_000)
        check(Set(paths).isSubset(of: store.leftoverSelection) && dock.active?.selected == paths.count, "dock Select all picks \(dock.active?.selected ?? 0) items (\(dock.active?.title ?? "none"))")
        shot("leftovers-group-selected")
        dock.send(.run)
        try? await Task.sleep(nanoseconds: 600_000_000)
        var waited = 0
        while store.orphanGroup(id) != nil, waited < 40 { try? await Task.sleep(nanoseconds: 250_000_000); waited += 1 }
        try? await Task.sleep(nanoseconds: 800_000_000)
        shot("leftovers-group-removed")
        let left = tops.filter { fm.fileExists(atPath: $0.path) }
        check(left.isEmpty, "ArtifactCleaner \(RemovalPreference.wording.done) the leftovers (\(left.count) left)")
        check(store.lastLeftoverClean?.summary.failures.isEmpty == true && store.lastLeftoverClean?.removed.count == 5, "result: \(store.lastLeftoverClean?.removed.count ?? 0) removed, \(store.lastLeftoverClean?.summary.failures.count ?? -1) failures")
        check(store.orphanGroup(id) == nil, "group disappears from the list")
        nav.pop()
        try? await Task.sleep(nanoseconds: 1_000_000_000)
        shot("leftovers-after")
        for url in tops { try? fm.removeItem(at: url) }
        return out
    }

    /// Space Lens end to end on a folder the test builds itself.
    static func lensTest(window: NSWindow, directory: URL, index: inout Int) async -> String {
        var out = ""
        func check(_ ok: Bool, _ text: String) { out += (ok ? "PASS " : "FAIL ") + text + "\n" }
        func shot(_ name: String) {
            index += 1
            snapshot(window, to: directory.appendingPathComponent(String(format: "%03d-%@.png", index, name)))
        }
        func wait(_ seconds: Double) async { try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000)) }
        let fm = FileManager.default
        let root = EngineActions.home.appendingPathComponent(".maclean-smoketest-lens")
        try? fm.removeItem(at: root)
        func make(_ relative: String, _ bytes: Int) {
            let url = root.appendingPathComponent(relative)
            try? fm.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? Data(repeating: 0x33, count: bytes).write(to: url)
        }
        make("big/a.bin", 4_000_000); make("big/b.bin", 2_000_000); make("big/c.bin", 1_000_000)
        make("media/clip.mov", 3_000_000); make("media/photo.jpg", 1_000_000)
        make("docs/report.pdf", 25_000_000)
        for i in 0..<60 { make("small/note\(i).txt", 1_000) }
        make("small/deep/inner/archive.zip", 600_000)

        let store = LensStore.shared
        let nav = Navigator.shared
        nav.go(.space, .space(.lensHome))
        await wait(1)
        shot("lens-home")

        // Live progress on a real scan of the home folder, then cancel.
        nav.push(.space(.lens(SpacePaths.home)))
        await wait(2.5)
        shot("lens-progress")
        let live = store.sessions[LensStore.normalize(SpacePaths.home)]?.live.files ?? 0
        check(live > 0, "live counters move during a home scan (\(live) files after 2.5 s)")
        store.cancel(SpacePaths.home)
        await wait(1.5)
        check(store.sessions[LensStore.normalize(SpacePaths.home)] == nil, "cancel stops the scan and drops the session")

        let path = LensStore.normalize(root.path)
        nav.push(.space(.lens(path)))
        var waited = 0
        while store.item(path) == nil, waited < 60 { await wait(0.25); waited += 1 }
        await wait(0.8)
        guard let item = store.item(path) else { check(false, "scan of the test folder finished"); return out }
        check(item.files == 67, "counted \(item.files)/67 files")
        let expected: Int64 = 4_000_000 + 2_000_000 + 1_000_000 + 3_000_000 + 1_000_000 + 25_000_000 + 60_000 + 600_000
        check(abs(item.bytes - expected) < 2_000_000, "size \(item.bytes) ≈ \(expected) bytes on disk")
        let small = item.find(path + "/small")
        check(small?.children.contains { $0.isAggregate } == true, "60 tiny files are grouped into one entry (\(small?.children.count ?? 0) children kept)")
        check(item.kindBytes[LensKind.video.rawValue] >= 3_000_000 && item.kindBytes[LensKind.documents.rawValue] >= 25_000_000, "per-kind totals (video \(item.kindBytes[LensKind.video.rawValue]), documents \(item.kindBytes[LensKind.documents.rawValue]))")
        check(store.largest(under: path).first?.name == "report.pdf", "largest-files list starts with report.pdf")

        for style in LensChartStyle.allCases {
            store.style = style
            await wait(0.8)
            shot("lens-\(style.rawValue.lowercased())")
        }
        store.style = .sunburst

        let sessions = store.sessions.count
        if let media = item.find(path + "/media") { LensStore.open(media, nav: nav) }
        await wait(0.8)
        check(store.sessions.count == sessions && nav.path.last == .space(.lens(path + "/media")), "drilling into a sub-folder reuses the tree (no new scan)")
        shot("lens-drill-media")
        nav.pop()
        await wait(0.6)

        let before = item.bytes
        if let big = item.find(path + "/big") {
            let summary = await store.remove([big], title: "Smoke test: Lens removal")
            check(summary.failures.isEmpty && !fm.fileExists(atPath: root.appendingPathComponent("big").path), "removed big/ through the engine (\(summary.failures.count) failures)")
        }
        await wait(0.6)
        check(item.find(path + "/big") == nil && item.bytes <= before - 7_000_000, "tree updated in place: \(Format.bytes(before)) → \(Format.bytes(item.bytes))")
        shot("lens-after-remove")

        // Smaller items: list what is folded and remove a few of them.
        if let small = item.find(path + "/small"), let aggregate = small.children.first(where: { $0.isAggregate }) {
            let countBefore = aggregate.aggregateCount
            let bytesBefore = item.bytes
            nav.push(.space(.lensSmall(small.path)))
            await wait(1.2)
            shot("lens-small-items")
            let folded = (try? await RustBackend.foldedItems(of: small)) ?? []
            check(folded.count == countBefore, "smaller-items screen lists \(folded.count)/\(countBefore) grouped items")
            let victims = Array(folded.filter { !$0.isDirectory }.prefix(5))
            let summary = await store.remove(victims, title: "Smoke test: smaller items")
            await wait(0.6)
            let gone = victims.filter { !fm.fileExists(atPath: $0.path) }.count
            check(summary.failures.isEmpty && gone == 5, "removed 5 grouped files (\(gone) gone, \(summary.failures.count) failures)")
            check(aggregate.aggregateCount == countBefore - 5 && item.bytes < bytesBefore, "grouped entry shrank to \(aggregate.aggregateCount) and totals dropped")
            nav.pop()
            await wait(0.5)
        } else {
            check(false, "test folder has a smaller-items entry")
        }

        // Saved maps: drop from memory, reopen from disk.
        await wait(2.5)
        check(fm.fileExists(atPath: LensArchive.file(for: path).path), "map saved to disk after the scan")
        let bytesInMemory = item.bytes
        store.unload(path)
        nav.popToRoot()
        nav.push(.space(.lens(path)))
        waited = 0
        while store.item(path) == nil, waited < 40 { await wait(0.25); waited += 1 }
        await wait(0.8)
        let reopened = store.session(covering: path)
        check(reopened?.fromDisk == true && store.item(path)?.bytes == bytesInMemory, "reopened from the saved map (\(Format.bytes(store.item(path)?.bytes ?? 0)), from disk: \(reopened?.fromDisk == true))")
        shot("lens-saved-map")

        nav.push(.space(.lensLargest(path)))
        await wait(0.8)
        shot("lens-largest")
        nav.pop()
        nav.push(.space(.lensTypes(path)))
        await wait(0.8)
        shot("lens-types")
        store.forget(path)
        try? fm.removeItem(at: root)
        return out
    }

    /// MACLEAN_SMOKE_SIZE=WxH (default 1240x800); MACLEAN_SMOKE_SCALE=1.2 sets the interface size.
    static var smokeSize: CGSize {
        if let raw = ProcessInfo.processInfo.environment["MACLEAN_SMOKE_SCALE"], let value = Double(raw) {
            InterfaceScale.current = CGFloat(value)
        }
        let parts = (ProcessInfo.processInfo.environment["MACLEAN_SMOKE_SIZE"] ?? "").split(separator: "x").compactMap { Double($0) }
        return parts.count == 2 ? CGSize(width: parts[0], height: parts[1]) : CGSize(width: 1240, height: 800)
    }

    static func snapshot(_ window: NSWindow, to url: URL) {
        guard let view = window.contentView,
              let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
        view.cacheDisplay(in: view.bounds, to: rep)
        // What a view caches leaves out its Metal layers, so each live surface
        // is drawn again off screen and laid over the picture where it sits.
        if view.bounds.width > 0, let context = NSGraphicsContext(bitmapImageRep: rep)?.cgContext {
            // The context may already be scaled to the picture's pixels.
            let scale = CGFloat(rep.pixelsWide) / view.bounds.width / max(0.01, abs(context.ctm.a))
            func pixels(_ rect: CGRect) -> CGRect {
                let y = view.isFlipped ? view.bounds.height - rect.maxY : rect.minY
                return CGRect(x: rect.minX * scale, y: y * scale, width: rect.width * scale, height: rect.height * scale)
            }
            // Not under the search panel: laid over the picture, they would cover it.
            for surface in LiveHub.shared.all where surface.window === window && !surface.visibleRect.isEmpty && !QuickOpen.shared.isOpen {
                guard let drawn = surface.snapshot() else { continue }
                context.saveGState()
                context.clip(to: pixels(surface.convert(surface.visibleRect, to: view)))
                context.draw(drawn.image, in: pixels(surface.convert(drawn.frame, to: view)))
                context.restoreGState()
            }
        }
        try? rep.representation(using: .png, properties: [:])?.write(to: url)
    }

    // MARK: - Idle measurement

    /// `MACLEAN_SMOKE_IDLE=<a,b,c>`: instead of the screenshot tour, leave the
    /// app's own main window on one screen and record what the process costs
    /// while nothing happens, for N seconds in each state. One row per state
    /// goes to `idle.csv` (CPU of the app and its children as a share of one
    /// core, memory footprint, and what `LiveVisibility` made of the state).
    ///
    /// - `MACLEAN_SMOKE_STATES` lists the states (default `visible,hidden,closed`):
    ///   `visible` (MacLean in front), `resize` (in front, the window resized
    ///   thirty times a second), `background` (on screen behind another
    ///   app), `label` (window closed, only the menu bar number), `panel`
    ///   (window closed, the menu bar panel open), `hidden` (Cmd-H),
    ///   `minimized`, `closed` and `shown` (the window back after one of
    ///   those three). All but the last four are pinned, because the
    ///   harness windows open behind whatever else is on screen; those four
    ///   are left to what the windows really report.
    /// - `MACLEAN_SMOKE_SECTION` picks the screen (default: dashboard);
    ///   `MACLEAN_SMOKE_SCREEN` then opens one of that section's screens
    ///   behind it, by the names `screen(named:in:)` knows (for the Monitor
    ///   `cpu`, `memory`, `processes`, `process` for the detail screen of
    ///   this process, and so on).
    /// - `MACLEAN_SMOKE_WARMUP` seconds are left out of the measurement.
    static var idleSeconds: [Double]? {
        guard let raw = ProcessInfo.processInfo.environment["MACLEAN_SMOKE_IDLE"] else { return nil }
        let values = raw.split(separator: ",").compactMap { Double($0.trimmingCharacters(in: .whitespaces)) }
        return values.isEmpty ? nil : values
    }

    /// The screen the harness opens behind a section's first one: by one of
    /// the short names below, or by its title in the catalog without spaces
    /// ("flushdnscache").
    static func screen(named name: String, in section: AppSection) -> Route? {
        // "lens:/some/folder" opens its map, "uninstall:/Some.app" the review of that app.
        if name.hasPrefix("lens:") { return .space(.lens(String(name.dropFirst(5)))) }
        if name.hasPrefix("uninstall:") { return .apps(.uninstallPlan(String(name.dropFirst(10)))) }
        let short: Route?
        switch section {
        case .dashboard: short = monitorScreens[name].map { .monitor($0) }
        case .performance: short = performanceScreens[name].map { .performance($0) }
        case .privacy: short = name == "clipboard" ? .privacy(.clipboard) : nil
        case .apps: short = name == "running" ? .apps(.runningApps) : nil
        default: short = nil
        }
        return short ?? NavCatalog.all.first { $0.section == section && NavCatalog.words($0.title).joined() == name }?.route
    }

    /// The Performance screens the harness can open, by name.
    static var performanceScreens: [String: PerformanceRoute] {
        [
            "snapshots": .snapshots,
            "freeram": .freeRAM, "freeswap": .freeSwap, "verifydisk": .verifyDisk, "spotlight": .rebuildSpotlight,
        ]
    }

    /// One step of a two-finger scroll over the window, as the trackpad sends it.
    private static func scrollStep(dx: Double, dy: Double, phase: Int64, momentum: Int64 = 0, in window: NSWindow, at point: NSPoint) -> NSEvent? {
        guard let step = CGEvent(scrollWheelEvent2Source: nil, units: .pixel, wheelCount: 2, wheel1: Int32(dy), wheel2: Int32(dx), wheel3: 0) else { return nil }
        step.setIntegerValueField(.scrollWheelEventIsContinuous, value: 1)
        step.setIntegerValueField(.scrollWheelEventScrollPhase, value: phase)
        step.setIntegerValueField(.scrollWheelEventMomentumPhase, value: momentum)
        step.setIntegerValueField(.mouseEventWindowUnderMousePointer, value: Int64(window.windowNumber))
        step.setIntegerValueField(.mouseEventWindowUnderMousePointerThatCanHandleThisEvent, value: Int64(window.windowNumber))
        let onScreen = window.convertPoint(toScreen: point)
        step.location = CGPoint(x: onScreen.x, y: (NSScreen.screens.first?.frame.height ?? 0) - onScreen.y)
        return NSEvent(cgEvent: step)
    }

    /// Swipes on the window with staged trackpad scrolls and says where each one left it.
    private static func swipeCheck(in window: NSWindow) async -> String {
        var lines: [String] = []
        func note(_ ok: Bool, _ text: String) { lines.append("\(ok ? "PASS" : "FAIL") \(text)") }
        let nav = Navigator.shared
        let swipe = SwipeNavigation.shared
        func place() -> String { "\(nav.section.rawValue)\(nav.path.map { "/\($0)" }.joined())" }
        func settle(_ seconds: Double) async { try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000)) }
        guard let content = window.contentView else { return "FAIL the window has no content\n" }

        nav.go(.apps)
        nav.popToRoot()
        nav.push(.apps(.slimApps))
        await settle(1.5)
        let deep = place()
        // Over the page's heading, where nothing scrolls sideways.
        let point = content.convert(NSPoint(x: content.bounds.maxX - 220, y: content.isFlipped ? 110 : content.bounds.maxY - 110), to: nil)

        // The fingers go down, move in steps, and lift. A staged step names
        // no window, so it is handed to the gestures as the monitor would
        // hand it, and on to the window when they leave it alone.
        func gesture(dx: Double, dy: Double, steps: Int) async -> (peak: Double, way: Int, taken: Int) {
            var peak = 0.0
            var way = 0
            var taken = 0
            for phase in [1] + Array(repeating: 2, count: steps) + [4] {
                let moving = phase == 2
                guard let step = scrollStep(dx: moving ? dx : 0, dy: moving ? dy : 0, phase: Int64(phase), in: window, at: point) else { continue }
                if NavigationGestures.handle(step, in: window) { taken += 1 } else { content.scrollWheel(with: step) }
                await settle(0.03)
                peak = max(peak, swipe.progress)
                if swipe.direction != 0 { way = swipe.direction }
            }
            await settle(0.7)
            return (peak, way, taken)
        }

        lines.append("INFO two-finger swipe between pages is \(NSEvent.isSwipeTrackingFromScrollEventsEnabled ? "on" : "off") in System Settings")
        var made = await gesture(dx: 8, dy: 0, steps: 8)
        note(place() == deep && made.way == -1 && made.peak > 0 && made.peak < 1 && made.taken > 0,
             "a short swipe shows the mark and goes nowhere (mark at \(Int(made.peak * 100))%, window at \(place()))")
        made = await gesture(dx: 1, dy: -12, steps: 20)
        note(place() == deep && made.way == 0 && made.taken == 0, "scrolling the page down is not a swipe, and stays the page's (\(made.taken) steps taken from it)")
        made = await gesture(dx: 12, dy: 0, steps: 16)
        let back = place()
        note(back != deep && made.peak >= 1 && made.way == -1, "a full swipe to the right goes back (from \(deep) to \(back))")
        made = await gesture(dx: -12, dy: 0, steps: 16)
        note(place() == deep && made.way == 1, "and one to the left goes forward again (window at \(place()))")
        made = await gesture(dx: -12, dy: 0, steps: 16)
        note(place() == deep && made.way == 0, "with nothing ahead, a swipe to the left does nothing (window at \(place()))")
        made = await gesture(dx: 12, dy: 0, steps: 6)
        _ = await gesture(dx: -12, dy: 0, steps: 0)
        note(place() == deep, "a swipe let go halfway stays on the page (mark reached \(Int(made.peak * 100))%)")
        note(swipe.direction == 0 && swipe.progress == 0, "the mark is gone once the fingers lift")
        return lines.joined(separator: "\n") + "\n"
    }

    /// A drag as AppKit hands it to a window, carrying one pasteboard.
    private final class StagedDrag: NSObject, NSDraggingInfo {
        let window: NSWindow
        let point: NSPoint
        let pasteboard: NSPasteboard

        init(window: NSWindow, point: NSPoint, pasteboard: NSPasteboard) {
            self.window = window
            self.point = point
            self.pasteboard = pasteboard
        }

        var draggingDestinationWindow: NSWindow? { window }
        var draggingSourceOperationMask: NSDragOperation { [.copy, .link, .generic] }
        var draggingLocation: NSPoint { point }
        var draggedImageLocation: NSPoint { point }
        var draggedImage: NSImage? { nil }
        var draggingPasteboard: NSPasteboard { pasteboard }
        var draggingSource: Any? { nil }
        var draggingSequenceNumber: Int { 1 }
        func slideDraggedImage(to screenPoint: NSPoint) {}
        var draggingFormation: NSDraggingFormation = .default
        var animatesToDestination = false
        var numberOfValidItemsForDrop = 1
        func enumerateDraggingItems(options: NSDraggingItemEnumerationOptions, for view: NSView?, classes: [AnyClass],
                                    searchOptions: [NSPasteboard.ReadingOptionKey: Any], using block: @escaping (NSDraggingItem, Int, UnsafeMutablePointer<ObjCBool>) -> Void) {}
        var springLoadingHighlight: NSSpringLoadingHighlight { .none }
        func resetSpringLoading() {}
    }

    /// Drops an app on the main window in each form a file comes in, then
    /// opens one the way a drop on the Dock icon does, and says where the
    /// window went each time. The drag is handed to the view in front that
    /// takes dragged files where the pointer is.
    private static func dropCheck(in window: NSWindow, path: String) async -> String {
        var out = ""
        func check(_ ok: Bool, _ text: String) { out += (ok ? "PASS " : "FAIL ") + text + "\n" }
        let url = URL(fileURLWithPath: path)
        let nav = Navigator.shared
        let apps = AppsStore.shared
        guard let content = window.contentView else { return "FAIL the window has no content\n" }
        // Over the middle of the page, right of the sidebar.
        let point = NSPoint(x: content.bounds.width * 0.6, y: content.bounds.height * 0.5)

        func reset() async {
            nav.go(.dashboard)
            nav.popToRoot()
            ToastCenter.shared.current = nil
            try? await Task.sleep(nanoseconds: 600_000_000)
        }
        func landed() -> Bool { nav.section == .apps && nav.path == [.apps(.uninstallPlan(url.path))] }
        func place() -> String { nav.section.rawValue + nav.path.map { "/\($0)" }.joined() }
        func target() -> NSView? {
            func all(_ view: NSView) -> [NSView] { [view] + view.subviews.flatMap(all) }
            return all(content).last { !$0.registeredDraggedTypes.isEmpty && !$0.isHiddenOrHasHiddenAncestor && $0.convert($0.bounds, to: content).contains(point) }
        }
        func drag(_ name: String, _ fill: (NSPasteboard) -> Void) -> (offered: NSDragOperation, taken: Bool, view: String)? {
            let pasteboard = NSPasteboard(name: NSPasteboard.Name("maclean.smoke.drop.\(name)"))
            defer { pasteboard.releaseGlobally() }
            pasteboard.clearContents()
            fill(pasteboard)
            guard let view = target() else { return nil }
            let drag = StagedDrag(window: window, point: content.convert(point, to: nil), pasteboard: pasteboard)
            let offered = view.draggingEntered(drag)
            var taken = false
            if !offered.isEmpty {
                _ = view.draggingUpdated(drag)
                taken = view.prepareForDragOperation(drag) && view.performDragOperation(drag)
                view.concludeDragOperation(drag)
            }
            view.draggingEnded(drag)
            return (offered, taken, String(describing: type(of: view)))
        }

        let forms: [(String, (NSPasteboard) -> Void)] = [
            ("as a file path", { $0.writeObjects([url as NSURL]) }),
            // Finder names a dragged file by its id on the volume, not its path.
            ("as Finder's file reference", {
                $0.declareTypes([.fileURL], owner: nil)
                // Asked for by name: Swift's URL turns a file reference back into a path.
                let reference = ((url as NSURL).value(forKey: "fileReferenceURL") as? NSURL)?.absoluteString
                $0.setString(reference ?? url.absoluteString, forType: .fileURL)
            }),
            ("after a file that is not an app", { $0.writeObjects([URL(fileURLWithPath: "/etc/hosts") as NSURL, url as NSURL]) }),
        ]
        for (index, form) in forms.enumerated() {
            await reset()
            guard let result = drag("\(index)", form.1) else {
                check(false, "an app dragged \(form.0): no view takes dragged files there")
                continue
            }
            try? await Task.sleep(nanoseconds: 600_000_000)
            check(result.taken && landed(), "an app dragged \(form.0) opens its uninstall review (\(result.view) offered \(result.offered.rawValue), window at \(place()))")
        }
        for _ in 0 ..< 60 where apps.plans[url.path] == nil { try? await Task.sleep(nanoseconds: 250_000_000) }
        try? await Task.sleep(nanoseconds: 800_000_000)
        check((apps.plans[url.path]?.count ?? 0) > 0, "the review lists what the app has on this Mac (\(apps.plans[url.path]?.count ?? 0) items, \(String(describing: apps.planStates[url.path] ?? .idle)))")
        if let directory { snapshot(window, to: directory.appendingPathComponent("drop-review.png")) }

        await reset()
        let refused = drag("other") { $0.writeObjects([URL(fileURLWithPath: "/etc/hosts") as NSURL]) }
        try? await Task.sleep(nanoseconds: 400_000_000)
        check(refused?.offered.isEmpty == true && nav.section == .dashboard, "a file that is not an app is refused while it is dragged (offered \(refused?.offered.rawValue ?? 99), window at \(place()))")

        // A drop on the Dock icon reaches the app as a file to open.
        await reset()
        let windows = NSApp.windows.filter { $0.identifier?.rawValue.hasPrefix("main") == true }.count
        NSWorkspace.shared.open([url], withApplicationAt: Bundle.main.bundleURL, configuration: NSWorkspace.OpenConfiguration()) { _, _ in }
        for _ in 0 ..< 40 where !landed() { try? await Task.sleep(nanoseconds: 250_000_000) }
        let now = NSApp.windows.filter { $0.identifier?.rawValue.hasPrefix("main") == true }.count
        check(landed(), "an app dropped on the Dock icon opens its uninstall review (window at \(place()))")
        check(now == windows, "and opens no second window (\(windows) before, \(now) after)")
        let types = (Bundle.main.infoDictionary?["CFBundleDocumentTypes"] as? [[String: Any]])?.flatMap { $0["LSItemContentTypes"] as? [String] ?? [] } ?? []
        check(types.contains("com.apple.application-bundle"), "the Dock icon takes apps: the bundle says it opens \(types)")
        return out
    }

    /// The Monitor screens the harness can open, by name.
    static var monitorScreens: [String: MonitorRoute] {
        [
            "health": .healthScore, "cpu": .cpuOverview, "cores": .cores, "core": .coreDetail(0),
            "load": .loadAverage, "topcpu": .topCPU, "memory": .memoryOverview, "pressure": .memoryPressure,
            "topmemory": .topMemory, "processes": .processList, "process": .processDetail(Int(getpid())),
            "users": .processUsers, "disk": .diskOverview, "diskio": .diskIO, "volumes": .volumes,
            "volume": .volumeDetail("/"), "network": .networkOverview, "interface": .interfaceDetail("en0"),
            "battery": .battery, "thermal": .thermal, "assertions": .powerAssertions, "system": .systemInfo,
        ]
    }

    private static func runIdle(seconds: [Double], directory: URL) {
        let env = ProcessInfo.processInfo.environment
        let section = AppSection(rawValue: env["MACLEAN_SMOKE_SECTION"] ?? "") ?? .dashboard
        let warmup = Double(env["MACLEAN_SMOKE_WARMUP"] ?? "") ?? 6
        let states = (env["MACLEAN_SMOKE_STATES"] ?? "visible,hidden,closed").split(separator: ",").map(String.init)
        let url = directory.appendingPathComponent("idle.csv")
        let windowsURL = directory.appendingPathComponent("idle-windows.txt")
        Task { @MainActor in
            SystemMonitor.shared.start()
            Navigator.shared.go(section)
            Navigator.shared.popToRoot()
            // One screen, or several pushed one on another: "cpu+cores".
            for name in (env["MACLEAN_SMOKE_SCREEN"] ?? "").split(separator: "+") {
                if let route = screen(named: String(name), in: section) { Navigator.shared.push(route) }
            }
            // MACLEAN_SMOKE_SEARCH=<text> leaves the search panel open with that typed.
            if let text = env["MACLEAN_SMOKE_SEARCH"] { QuickOpen.shared.open(with: text) }
            // The copy is a real app with a real menu bar item: if someone
            // clicks around in it, the numbers are for some other screen.
            let screen = { "\(Navigator.shared.section.rawValue)\(Navigator.shared.path.map { "/\($0)" }.joined())".replacingOccurrences(of: ",", with: ";") }
            let expected = screen()
            // The harness window opens behind whatever is on screen, so the
            // "visible" state is pinned rather than left to what covers it.
            let visibility = LiveVisibility.shared
            if states.first == "visible" { visibility.forced = .window }
            // The window may not be up yet when this starts: wait for it, or
            // there is nothing to resize or to take a picture of.
            @MainActor func mainWindow() -> NSWindow? { NSApp.windows.first { $0.identifier?.rawValue.hasPrefix("main") == true } }
            let patience = Date().addingTimeInterval(5)
            while mainWindow() == nil, Date() < patience {
                try? await Task.sleep(nanoseconds: 100_000_000)
            }
            let window = mainWindow()
            // MACLEAN_SMOKE_SIZE=WxH resizes the window first, e.g. tall enough
            // to show a whole screen; MACLEAN_SMOKE_SHOT=1 saves a picture of it.
            let size = (env["MACLEAN_SMOKE_SIZE"] ?? "").split(separator: "x").compactMap { Double($0) }
            if size.count == 2 { window?.setContentSize(NSSize(width: size[0], height: size[1])) }
            try? await Task.sleep(nanoseconds: UInt64(warmup * 1_000_000_000))
            if env["MACLEAN_SMOKE_NAVSTRESS"] != nil {
                if window != nil {
                    await navigationStress(directory: directory)
                }
                NSApp.terminate(nil)
                return
            }
            if env["MACLEAN_SMOKE_SCROLLCHECK"] != nil, let window {
                if #available(macOS 14, *) {
                    // With MACLEAN_SMOKE_SCREEN, that screen; else Protection.
                    if Navigator.shared.path.isEmpty {
                        await protectionFrameCheck(window: window, directory: directory)
                    } else {
                        await pageFrameCheck(window: window, directory: directory)
                    }
                }
                NSApp.terminate(nil)
                return
            }
            // MACLEAN_SMOKE_PRESS=cleanup,apps presses every button there (see `SmokePress`).
            if let sections = env["MACLEAN_SMOKE_PRESS"], let window {
                await SmokePress.run(sections, in: window, directory: directory)
                NSApp.terminate(nil)
                return
            }
            // MACLEAN_SMOKE_NAVCHECK=1 goes around the app instead of measuring it.
            if env["MACLEAN_SMOKE_NAVCHECK"] != nil, let window {
                let report = await navigationCheck(in: window)
                try? report.write(to: directory.appendingPathComponent("navcheck.txt"), atomically: true, encoding: .utf8)
                NSApp.terminate(nil)
                return
            }
            // MACLEAN_SMOKE_DROP=/path/To.app drops that app on the window, the way Finder does.
            if let dropped = env["MACLEAN_SMOKE_DROP"], let window {
                let report = await dropCheck(in: window, path: dropped)
                try? report.write(to: directory.appendingPathComponent("dropcheck.txt"), atomically: true, encoding: .utf8)
                NSApp.terminate(nil)
                return
            }
            // MACLEAN_SMOKE_SWIPE=1 swipes back and forward, the way a trackpad does.
            if env["MACLEAN_SMOKE_SWIPE"] != nil, let window {
                let report = await swipeCheck(in: window)
                try? report.write(to: directory.appendingPathComponent("swipecheck.txt"), atomically: true, encoding: .utf8)
                NSApp.terminate(nil)
                return
            }
            // MACLEAN_SMOKE_SCAN=live or done runs a Smart Scan first, which only
            // reads, and goes on in the middle of it or once it is over.
            if let scan = env["MACLEAN_SMOKE_SCAN"] {
                CleanupStore.shared.scan()
                try? await Task.sleep(nanoseconds: 2_500_000_000)
                while scan != "live", CleanupStore.shared.scanState.isLoading {
                    try? await Task.sleep(nanoseconds: 300_000_000)
                }
                try? await Task.sleep(nanoseconds: 800_000_000)
            }
            if env["MACLEAN_SMOKE_SHOT"] != nil, let window {
                snapshot(window, to: directory.appendingPathComponent("idle-\(section.rawValue).png"))
                // And the middle and end of the screen, which a lazy stack builds only once it is scrolled to.
                if let scroll = scrollViews(in: window.contentView).max(by: { $0.frame.height < $1.frame.height }),
                   let document = scroll.documentView {
                    // As far as a person can: a bar that floats over the page adds its height.
                    let bottom = max(0, document.frame.height - scroll.contentView.bounds.height + scroll.contentInsets.bottom)
                    for (name, share) in [("mid", 0.5), ("end", 1.0)] {
                        let offset = bottom * share
                        scroll.contentView.scroll(to: NSPoint(x: 0, y: document.isFlipped ? offset : bottom - offset))
                        scroll.reflectScrolledClipView(scroll.contentView)
                        try? await Task.sleep(nanoseconds: 2_500_000_000)
                        snapshot(window, to: directory.appendingPathComponent("idle-\(section.rawValue)-\(name).png"))
                    }
                }
            }
            var rows = "state,seconds,cpu_percent,self_cpu_s,child_cpu_s,footprint_mb,demand,observed,live,frames,screen\n"
            var windowLog = ""
            var panel: NSWindow?
            for (index, duration) in seconds.enumerated() {
                let state = states[min(index, states.count - 1)]
                if state != "panel", let open = panel {
                    open.orderOut(nil)
                    panel = nil
                }
                switch state {
                case "panel":
                    // What clicking the menu bar item shows, with no window behind it.
                    NSApp.unhide(nil)
                    window?.close()
                    if panel == nil { panel = menuPanelWindow() }
                    visibility.forced = .window
                case "hidden":
                    visibility.forced = nil
                    NSApp.hide(nil)
                case "closed":
                    visibility.forced = nil
                    NSApp.unhide(nil)
                    window?.close()
                case "minimized":
                    visibility.forced = nil
                    NSApp.unhide(nil)
                    window?.miniaturize(nil)
                case "shown":
                    // The window back after `hidden`, `closed` or `minimized`,
                    // behind whatever else is on screen and left to what it
                    // reports: no sample comes to draw it again.
                    visibility.forced = nil
                    NSApp.unhide(nil)
                    if let window, window.isMiniaturized {
                        window.deminiaturize(nil)
                    } else if let window, !window.isVisible {
                        window.orderBack(nil)
                    }
                case "label":
                    // Only the number in the menu bar is showing.
                    NSApp.unhide(nil)
                    window?.close()
                    visibility.forced = .menuBar
                case "background":
                    // On screen while another app is in front.
                    visibility.forced = .backgroundWindow
                default:
                    // Back from `closed`, `panel` or `minimized`: the window
                    // is shown again. Behind everything else, so as not to
                    // land on top of whatever is being done on this Mac.
                    if let window, window.isMiniaturized {
                        window.deminiaturize(nil)
                    } else if let window, !window.isVisible {
                        NSApp.unhide(nil)
                        window.orderBack(nil)
                    }
                    visibility.forced = .window
                }
                // Let the state change land before the clock starts.
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                let before = ProcessCost.read()
                let framesBefore = LiveHub.shared.counts
                var resizes = 0
                if state == "resize", let window {
                    // What dragging the window's edge does: a new size, and
                    // with it a new layout and a new frame, every 33 ms. A
                    // stall shows as far fewer steps than the time allows.
                    let base = window.frame
                    let deadline = Date().addingTimeInterval(duration)
                    while Date() < deadline {
                        let swing = CGFloat(abs((resizes % 40) - 20)) * 8
                        window.setFrame(NSRect(x: base.minX, y: base.minY, width: base.width - swing, height: base.height - swing / 2), display: true)
                        resizes += 1
                        try? await Task.sleep(nanoseconds: 33_000_000)
                    }
                    window.setFrame(base, display: true)
                } else {
                    try? await Task.sleep(nanoseconds: UInt64(duration * 1_000_000_000))
                }
                let after = ProcessCost.read()
                let frames = LiveHub.shared.counts
                let own = after.selfCPU - before.selfCPU
                let children = after.childCPU - before.childCPU
                rows += String(
                    format: "%@,%.0f,%.2f,%.3f,%.3f,%.0f,%@,%@,%@,%d,%@\n",
                    state, duration, duration > 0 ? (own + children) / duration * 100 : 0, own, children,
                    Double(after.footprint) / 1_048_576,
                    String(describing: visibility.demand), String(describing: visibility.observed()),
                    LiveRendering.shared.usesMetal ? "metal" : "swiftui", frames.frames - framesBefore.frames,
                    screen() == expected ? "as-set" : "CHANGED-BY-SOMEONE:\(screen())"
                )
                try? rows.write(to: url, atomically: true, encoding: .utf8)
                windowLog += "== \(state): app hidden \(NSApp.isHidden); live surfaces \(LiveHub.shared.all.count), "
                    + "frames \(frames.frames - framesBefore.frames), refused \(frames.refused - framesBefore.refused)"
                    + (state == "resize" ? ", resized \(resizes) times in \(Int(duration)) s" : "") + "\n"
                for item in NSApp.windows {
                    let s = LiveVisibility.state(of: item)
                    windowLog += "  \(item.className) id=\(item.identifier?.rawValue ?? "-") level=\(item.level.rawValue) "
                        + "visible=\(s.isVisible) onScreen=\(s.isOnScreen) mini=\(s.isMiniaturized) menuBarItem=\(s.isMenuBarItem) "
                        + "frame=\(Int(item.frame.width))x\(Int(item.frame.height)) number=\(item.windowNumber)\n"
                }
                for surface in LiveHub.shared.all {
                    windowLog += "  surface \(Int(surface.frame.width))x\(Int(surface.frame.height)) in "
                        + "\(surface.window?.identifier?.rawValue ?? surface.window?.className ?? "no window"): \(surface.layerState)\n"
                }
                try? windowLog.write(to: windowsURL, atomically: true, encoding: .utf8)
                if env["MACLEAN_SMOKE_SHOT"] != nil, let panel {
                    snapshot(panel, to: directory.appendingPathComponent("idle-panel.png"))
                }
            }
            NSApp.terminate(nil)
        }
    }
}

extension SmokeTest {
    @available(macOS 14, *)
    private static func protectionFrameCheck(window: NSWindow, directory: URL) async {
        guard let screen = window.screen ?? NSScreen.main else { return }
        let nav = Navigator.shared
        nav.go(.dashboard)
        nav.popToRoot()
        try? await Task.sleep(for: .milliseconds(400))
        var lines = await FrameProbe.measure(screen, name: "Open Protection", frameCount: 60) { frame in
            if frame == 0 {
                nav.go(.protection)
                nav.popToRoot()
            }
        }
        for name in ["Protection", "Findings"] {
            if name == "Findings" {
                nav.push(.protection(.findings))
                try? await Task.sleep(for: .milliseconds(350))
            }
            guard let scroll = scrollViews(in: window.contentView).max(by: { $0.frame.width < $1.frame.width }) else { continue }
            lines += await trackpadFrames(name, scroll: scroll, in: window, on: screen)
        }
        try? lines.write(to: directory.appendingPathComponent("scroll-check.txt"), atomically: true, encoding: .utf8)
    }

    /// Scrolls the open screen from its top and from its middle, once a page
    /// that scans has something to show.
    @available(macOS 14, *)
    private static func pageFrameCheck(window: NSWindow, directory: URL) async {
        guard let screen = window.screen ?? NSScreen.main else { return }
        func page() -> NSScrollView? { scrollViews(in: window.contentView).max { $0.frame.width < $1.frame.width } }
        let patience = Date().addingTimeInterval(45)
        while (page()?.documentView?.frame.height ?? 0) < 3 * window.frame.height, Date() < patience {
            try? await Task.sleep(for: .milliseconds(250))
        }
        try? await Task.sleep(for: .seconds(1))
        guard let scroll = page(), let document = scroll.documentView else { return }
        var lines = "Page \(Int(document.frame.height)) pt tall, \(count(of: document)) views\n"
        for (name, place) in [("top", 0.0), ("middle", 0.5)] {
            scroll.contentView.scroll(to: NSPoint(x: 0, y: document.frame.height * place))
            scroll.reflectScrolledClipView(scroll.contentView)
            try? await Task.sleep(for: .milliseconds(500))
            let before = ProcessCost.read()
            lines += await trackpadFrames(name, scroll: scroll, in: window, on: screen)
            lines += String(format: "  app CPU %.2f s\n", ProcessCost.read().selfCPU - before.selfCPU)
        }
        try? lines.write(to: directory.appendingPathComponent("scroll-check.txt"), atomically: true, encoding: .utf8)
    }

    private static func count(of view: NSView) -> Int {
        view.subviews.reduce(1) { $0 + count(of: $1) }
    }

    @available(macOS 14, *)
    private static func trackpadFrames(_ name: String, scroll: NSScrollView, in window: NSWindow, on screen: NSScreen) async -> String {
        let point = scroll.convert(NSPoint(x: scroll.bounds.midX, y: scroll.bounds.midY), to: nil)
        var previousY = scroll.contentView.bounds.minY
        var distance: CGFloat = 0
        var momentumDistance: CGFloat = 0
        var swallowed = 0
        let timing = await FrameProbe.measure(screen, name: "Trackpad \(name)", frameCount: 150) { frame in
            let y = scroll.contentView.bounds.minY
            let moved = abs(y - previousY)
            previousY = y
            distance += moved
            if frame % 50 >= 37 { momentumDistance += moved }

            let phase = frame % 50
            let direction = (frame / 50).isMultiple(of: 2) ? -1.0 : 1.0
            let gesture: (dy: Double, phase: Int64, momentum: Int64) = switch phase {
            case 0: (0, 1, 0)
            case 1...34: (direction * 22, 2, 0)
            case 35: (0, 4, 0)
            case 36: (direction * 16, 0, 1)
            case 37...48: (direction * Double(49 - phase), 0, 2)
            default: (0, 0, 3)
            }
            guard let event = scrollStep(dx: gesture.phase == 2 ? 2 : 0, dy: gesture.dy,
                                         phase: gesture.phase, momentum: gesture.momentum, in: window, at: point) else { return }
            if NavigationGestures.handle(event, in: window) {
                swallowed += 1
            } else {
                scroll.scrollWheel(with: event)
            }
        }
        return timing + String(format: "  traveled %.0f pt, %.0f pt during momentum, %d events intercepted\n",
                               distance, momentumDistance, swallowed)
    }

    @available(macOS 14, *)
    @MainActor
    private final class FrameProbe: NSObject {
        private var previous: CFTimeInterval?
        private var gaps: [Double] = []
        private var frame = 0
        private let frameCount: Int
        private let update: (Int) -> Void
        private let finish: ([Double]) -> Void

        private init(frameCount: Int, update: @escaping (Int) -> Void, finish: @escaping ([Double]) -> Void) {
            self.frameCount = frameCount
            self.update = update
            self.finish = finish
        }

        @objc private func tick(_ link: CADisplayLink) {
            let now = CACurrentMediaTime()
            if let previous { gaps.append((now - previous) * 1_000) }
            previous = now
            if frame == frameCount {
                link.invalidate()
                finish(gaps)
                return
            }
            update(frame)
            frame += 1
        }

        static func measure(_ screen: NSScreen, name: String, frameCount: Int, update: @escaping (Int) -> Void) async -> String {
            let gaps: [Double] = await withCheckedContinuation { continuation in
                let probe = FrameProbe(frameCount: frameCount, update: update) { continuation.resume(returning: $0) }
                let link = screen.displayLink(target: probe, selector: #selector(tick(_:)))
                link.preferredFrameRateRange = CAFrameRateRange(minimum: 60, maximum: 60, preferred: 60)
                link.add(to: .main, forMode: .common)
            }
            let sorted = gaps.sorted()
            let rate = Double(sorted.count) * 1_000 / sorted.reduce(0, +)
            return String(format: "%@: %.1f callbacks/s, p95 %.1f ms, max %.1f ms, %d gaps >20 ms\n",
                          name, rate, sorted[Int(Double(sorted.count - 1) * 0.95)], sorted.last ?? 0, sorted.count { $0 > 20 })
        }
    }

    /// Visits each catalog destination in both directions without taking screenshots.
    private static func navigationStress(directory: URL) async {
        let nav = Navigator.shared
        let destinations = NavCatalog.all
        let report = directory.appendingPathComponent("navigation-stress.txt")
        let dwell = Duration.milliseconds(60)
        let clock = ContinuousClock()
        var visits: [(name: String, elapsed: Duration)] = []
        let start = ProcessCost.read()
        let startedAt = clock.now
        for destination in destinations + destinations.reversed() {
            let switchedAt = clock.now
            nav.open(destination)
            try? await Task.sleep(for: dwell)
            visits.append(("\(destination.section.title) / \(destination.title)", switchedAt.duration(to: clock.now)))
        }
        let end = ProcessCost.read()
        let slowest = visits.sorted { $0.elapsed > $1.elapsed }
        let lines = [
            "Completed \(visits.count) visits across \(destinations.count) catalog destinations in \(startedAt.duration(to: clock.now)).",
            "Requested dwell \(dwell).",
            "Longest intervals: " + slowest.prefix(5).map { "\($0.name) (\($0.elapsed))" }.joined(separator: ", "),
            "CPU seconds app \(end.selfCPU - start.selfCPU), children \(end.childCPU - start.childCPU).",
            "Metal frames \(LiveHub.shared.counts.frames), refused \(LiveHub.shared.counts.refused).",
        ]
        try? lines.joined(separator: "\n").write(to: report, atomically: true, encoding: .utf8)
    }

    /// Goes around the app the way a person does (the keys of the Go menu,
    /// typing in the search panel, a click on a result, a mouse's back
    /// button) and writes down where each step led. The events are made here
    /// and handed to the app, so neither the pointer nor another app is touched.
    @MainActor
    fileprivate static func navigationCheck(in window: NSWindow) async -> String {
        let nav = Navigator.shared
        let quick = QuickOpen.shared
        var lines: [String] = []
        var failures = 0
        var steps = 0
        func pause(_ seconds: Double = 0.4) async {
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
        }
        func place() -> String {
            ([nav.section.rawValue] + nav.path.map(\.title)).joined(separator: "/") + (quick.isOpen ? " +search" : "")
        }
        func check(_ step: String, _ got: String, _ expected: String) {
            steps += 1
            if got != expected { failures += 1 }
            lines.append(got == expected ? "ok    \(step) -> \(got)" : "FAIL  \(step) -> \(got), expected \(expected)")
        }
        func keyDown(_ characters: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags) -> NSEvent? {
            NSEvent.keyEvent(
                with: .keyDown, location: .zero, modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, characters: characters,
                charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code
            )
        }
        /// A key of the menu bar.
        func menu(_ characters: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags = .command) async {
            if let event = keyDown(characters, code, modifiers), NSApp.mainMenu?.performKeyEquivalent(with: event) != true {
                lines.append("      no menu item took that key")
            }
            await pause()
        }
        /// A key pressed in the window.
        func press(_ characters: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags = [], wait: Double = 0.4) async {
            if let event = keyDown(characters, code, modifiers) { NSApp.postEvent(event, atStart: false) }
            await pause(wait)
        }
        func type(_ text: [(String, UInt16)]) async {
            for (character, code) in text { await press(character, code, wait: 0.12) }
            await pause()
        }
        func click(at point: NSPoint) async {
            for kind in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                if let event = NSEvent.mouseEvent(
                    with: kind, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1,
                    pressure: kind == .leftMouseDown ? 1 : 0
                ) {
                    NSApp.postEvent(event, atStart: false)
                }
                await pause(0.15)
            }
            await pause()
        }
        /// A side button of a mouse: 3 is back, 4 forward.
        func sideButton(_ number: Int64) async {
            // An event made for this window, then told which button it was.
            let plain = NSEvent.mouseEvent(
                with: .otherMouseDown, location: NSPoint(x: 20, y: 20), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: 1, pressure: 1
            )
            if let made = plain?.cgEvent {
                made.setIntegerValueField(.mouseEventButtonNumber, value: number)
                if let event = NSEvent(cgEvent: made) { NSApp.postEvent(event, atStart: false) }
            }
            await pause()
        }
        /// Which of two views is drawn over the other. SwiftUI orders the
        /// layers of what it hosts itself, so it is the layers that tell.
        func order(_ front: NSView, _ back: NSView) -> String {
            guard let first = front.layer, let second = back.layer else { return "without layers" }
            let above = Array(sequence(first: first, next: \.superlayer))
            let below = Array(sequence(first: second, next: \.superlayer))
            for (i, shared) in above.enumerated() {
                guard let j = below.firstIndex(where: { $0 === shared }) else { continue }
                guard i > 0, j > 0 else { return "one inside the other" }
                let a = above[i - 1], b = below[j - 1]
                if a.zPosition != b.zPosition { return a.zPosition > b.zPosition ? "in front" : "behind" }
                let layers = shared.sublayers ?? []
                let ia = layers.firstIndex { $0 === a } ?? -1
                let ib = layers.firstIndex { $0 === b } ?? -1
                return ia > ib ? "in front" : "behind"
            }
            return "in another window"
        }
        /// How many layers drawn after a view's cover a point of the window:
        /// the panel's shade and its rows, over the tiles behind them.
        func layersOver(_ back: NSView, at point: NSPoint) -> Int {
            guard let host = window.contentView, let root = host.layer, let layer = back.layer else { return 0 }
            let chain = Array(sequence(first: layer, next: \.superlayer))
            guard let j = chain.firstIndex(where: { $0 === root }), j > 0,
                  let layers = root.sublayers, let at = layers.firstIndex(where: { $0 === chain[j - 1] })
            else { return 0 }
            let spot = host.convert(point, from: nil)
            return layers[(at + 1)...].filter { !$0.isHidden && $0.opacity > 0 && $0.frame.contains(spot) }.count
        }
        func searchField() -> NSTextField? {
            let responder = window.firstResponder
            return (responder as? NSTextView)?.delegate as? NSTextField ?? responder as? NSTextField
        }
        let up = String(UnicodeScalar(NSUpArrowFunctionKey)!)
        let down = String(UnicodeScalar(NSDownArrowFunctionKey)!)
        let arrows: NSEvent.ModifierFlags = [.function, .numericPad]

        window.makeKey()
        nav.go(.dashboard)
        nav.popToRoot()
        await pause()

        // The Go menu.
        await menu("3", 20); check("⌘3", place(), "apps")
        await menu("2", 19); check("⌘2", place(), "space")
        await menu("[", 33); check("⌘[ back", place(), "apps")
        await menu("]", 30); check("⌘] forward", place(), "space")
        await menu("5", 23); check("⌘5", place(), "dashboard")

        // The search panel, over the dashboard's live tiles.
        await menu("k", 40); check("⌘K", place(), "dashboard +search")
        await pause(0.6)
        check("the search field has the keyboard", searchField() == nil ? "\(Swift.type(of: window.firstResponder as Any))" : "yes", "yes")
        await type([("t", 17), ("r", 15), ("a", 0)])
        check("typing", quick.query, "tra")
        check("first result", quick.results.first?.title ?? "nothing", "Trash Bins")
        // Whatever comes second, clicking it has to open it in its own section.
        let second = quick.results.dropFirst().first
        let home = second?.section.rawValue ?? "nothing"
        let target = home + "/" + (second?.route?.title ?? "nothing")
        await press(down, 125, arrows); check("↓", "row \(quick.selected)", "row 1")
        await press(down, 125, arrows); check("↓", "row \(quick.selected)", "row 2")
        await press(up, 126, arrows); check("↑", "row \(quick.selected)", "row 1")
        if let field = searchField() {
            // The second row: under the field, a rule, the list's edge and one row.
            let frame = field.convert(field.bounds, to: nil)
            let point = NSPoint(x: frame.midX, y: frame.midY - 88)
            let under = LiveHub.shared.all.filter { $0.window === window && $0.convert($0.bounds, to: nil).contains(point) }
            lines.append("      live surfaces behind the second result: \(under.count)")
            for surface in under {
                check("the panel, against the live tiles under it, is", order(field, surface), "in front")
                let over = layersOver(surface, at: point)
                check("drawn over those tiles at that row", over > 1 ? "the shade and the panel (\(over) layers)" : "\(over) layers", "the shade and the panel (\(over) layers)")
            }
            let hit = window.contentView?.hitTest(point)
            let onSurface = sequence(first: hit, next: { $0?.superview }).contains { $0 is LiveSurfaceView }
            check("a click there lands", onSurface ? "on the live surface" : "on the panel", "on the panel")
            await click(at: point)
            check("clicking the second result", place(), target)
        } else {
            check("clicking the second result", "no search field to aim from", target)
        }

        // Up, and the mouse's side buttons.
        await menu(up, 126, [.command, .function, .numericPad]); check("⌘↑ up", place(), home)
        await sideButton(3); check("mouse back button", place(), target)
        await sideButton(4); check("mouse forward button", place(), home)

        // Return opens the chosen row; Esc closes the panel, and only then goes up.
        await menu("k", 40)
        await pause(0.6)
        await type([("d", 2), ("n", 45), ("s", 1)])
        check("typing", quick.query + ": " + (quick.results.first?.title ?? "nothing"), "dns: Flush DNS Cache")
        await press("\r", 36); check("Return", place(), "performance/Flush DNS Cache")
        await menu("k", 40); check("⌘K", place(), "performance/Flush DNS Cache +search")
        await press("\u{1B}", 53); check("Esc with the panel open", place(), "performance/Flush DNS Cache")
        await press("\u{1B}", 53); check("Esc", place(), "performance")
        check("back leads", nav.backTarget?.title ?? "nowhere", "Flush DNS Cache")
        check("recent screens", nav.recents(limit: 3).map(\.title).joined(separator: ", "), "Flush DNS Cache, \(second?.section.title ?? "nothing"), \(second?.title ?? "nothing")")

        // A page is shown where it was left when going back to it, and from
        // its top when it is opened anew.
        func page() -> NSScrollView? {
            scrollViews(in: window.contentView)
                .filter { ($0.documentView?.frame.height ?? 0) > $0.contentView.bounds.height + 300 }
                .max { $0.frame.width * $0.frame.height < $1.frame.width * $1.frame.height }
        }
        func depth() -> String { page().map { "\(Int($0.contentView.bounds.minY.rounded()))" } ?? "no page to scroll" }
        nav.go(.cleanup)
        nav.popToRoot()
        nav.push(.cleanup(.rulesCatalog))
        await pause(1)
        if let scroll = page() {
            scroll.contentView.scroll(to: NSPoint(x: 0, y: 240))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
        await pause()
        check("scrolled down the page", depth(), "240")
        nav.go(.performance)
        await pause(0.6)
        nav.back()
        await pause(1)
        check("back on the page, its place", depth(), "240")
        nav.popToRoot()
        await pause(0.6)
        nav.push(.cleanup(.rulesCatalog))
        await pause(1)
        check("opened anew, its place", depth(), "0")

        lines.append(failures == 0 ? "navigation: all \(steps) steps as expected" : "navigation: \(failures) of \(steps) steps FAILED")
        return lines.joined(separator: "\n") + "\n"
    }

    /// The menu bar panel in a window of its own, sized to fit it.
    @MainActor
    fileprivate static func menuPanelWindow() -> NSWindow {
        let host = NSHostingView(rootView: MenuBarPanel())
        let panel = NSWindow(contentRect: NSRect(x: 80, y: 80, width: 360, height: 640), styleMask: [.borderless], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.contentView = host
        panel.setContentSize(host.fittingSize)
        panel.orderFront(nil)
        return panel
    }

    fileprivate static func scrollViews(in view: NSView?) -> [NSScrollView] {
        guard let view else { return [] }
        if let scroll = view as? NSScrollView { return [scroll] }
        return view.subviews.flatMap { scrollViews(in: $0) }
    }
}

/// CPU time this process and the children it has reaped have used so far, and
/// its memory footprint (the figure Activity Monitor shows).
enum ProcessCost {
    struct Reading {
        var selfCPU: Double = 0
        var childCPU: Double = 0
        var footprint: Int64 = 0
    }

    static func read() -> Reading {
        var reading = Reading()
        var own = rusage()
        if getrusage(RUSAGE_SELF, &own) == 0 { reading.selfCPU = seconds(own) }
        var children = rusage()
        if getrusage(RUSAGE_CHILDREN, &children) == 0 { reading.childCPU = seconds(children) }
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.stride / MemoryLayout<natural_t>.stride)
        let status = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        if status == KERN_SUCCESS { reading.footprint = Int64(info.phys_footprint) }
        return reading
    }

    private static func seconds(_ usage: rusage) -> Double {
        Double(usage.ru_utime.tv_sec) + Double(usage.ru_utime.tv_usec) / 1_000_000
            + Double(usage.ru_stime.tv_sec) + Double(usage.ru_stime.tv_usec) / 1_000_000
    }
}
