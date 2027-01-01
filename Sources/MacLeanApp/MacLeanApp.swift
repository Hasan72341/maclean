import AppKit
import Carbon
import Foundation
import MacLeanCore
import SwiftUI

struct CLIOutput: Sendable {
    let status: Int32
    let stdout: String
    let stderr: String
}

struct CLIError: LocalizedError {
    let message: String

    var errorDescription: String? { message }
}

enum CLI {
    /// The engine's command-line tool: the Rust binary the app ships with,
    /// the same one every scan and removal in the app runs.
    static func locate() -> URL? {
        try? RustBackend.binaryPath()
    }

    static func run(_ arguments: [String], timeout: TimeInterval = 900) async throws -> CLIOutput {
        guard let executable = locate() else {
            throw CLIError(
                message: "Part of MacLean is missing. Please install it again."
            )
        }
        let path = executable.path
        let result = await Task.detached(priority: .userInitiated) {
            ProcessRunner.run(path, arguments, timeout: timeout)
        }.value
        return CLIOutput(status: result.status, stdout: result.stdout, stderr: result.stderr)
    }

    static func decode<T: Decodable>(
        _ type: T.Type,
        from output: CLIOutput,
        requiringSuccess: Bool = true
    ) throws -> T {
        if requiringSuccess, output.status != 0 {
            let message = [output.stderr, output.stdout]
                .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                .first { !$0.isEmpty } ?? "maclean exited \(output.status)"
            throw CLIError(message: message)
        }
        guard let data = output.stdout.data(using: .utf8) else {
            throw CLIError(message: "maclean returned no output")
        }
        do {
            let decoder = JSONDecoder()
            decoder.dateDecodingStrategy = .iso8601
            return try decoder.decode(type, from: data)
        } catch {
            throw CLIError(message: "Could not parse maclean output: \(error.localizedDescription)")
        }
    }
}

struct ScanPayload: Decodable {
    let totalBytes: Int64
    let totalFiles: Int
    let items: [JunkItem]
}

struct AppsPayload: Decodable {
    let totalBytes: Int64
    let apps: [InstalledApp]
}

struct FailureJSON: Decodable {
    let path: String
    let reason: String
}

struct ArtifactPayload: Decodable {
    let title: String
    let apply: Bool
    let totalBytes: Int64
    let artifacts: [Artifact]
    let planned: [String]
    let movedToTrash: [String]
    let deleted: [String]
    let skipped: [FailureJSON]
    let failed: [FailureJSON]
    let reclaimedBytes: Int64
    let trashedBytes: Int64
}

struct UninstallPayload: Decodable {
    let app: AppInfo
    let result: ArtifactPayload
}

struct CleanPayloadJSON: Decodable {
    let apply: Bool
    let reclaimedBytes: Int64
    let trashedBytes: Int64
    let planned: [String]
    let movedToTrash: [String]
    let deleted: [String]
    let skipped: [FailureJSON]
    let failed: [FailureJSON]
}

struct PerformancePayload: Decodable {
    let startupItems: [StartupItem]
    let localSnapshots: [String]
    let memory: MemoryStats?
}

struct ProtectionPayload: Decodable {
    let findings: [ProtectionFinding]
    let scannedFiles: Int
    let corpus: CorpusInfo?
    let yara: YaraSummary?
    let corpusYara: YaraSummary?
}

enum Format {
    static func bytes(_ value: Int64) -> String {
        // One formatter per thread: making one costs far more than using it,
        // and the live views format a dozen sizes with every sample.
        let key = "maclean.byteFormatter"
        let storage = Thread.current.threadDictionary
        if let formatter = storage[key] as? ByteCountFormatter {
            return formatter.string(fromByteCount: value)
        }
        let formatter = ByteCountFormatter()
        formatter.countStyle = .file
        formatter.allowsNonnumericFormatting = false
        storage[key] = formatter
        return formatter.string(fromByteCount: value)
    }

    /// Memory as macOS shows it in About This Mac and Activity Monitor:
    /// counted in 1024s, so 24 GB of RAM reads "24 GB", not "25.77 GB". Disk
    /// and file sizes stay in 1000s, as Finder shows them (`bytes`).
    static func memory(_ value: Int64) -> String {
        let key = "maclean.memoryFormatter"
        let storage = Thread.current.threadDictionary
        if let formatter = storage[key] as? ByteCountFormatter {
            return formatter.string(fromByteCount: value)
        }
        let formatter = ByteCountFormatter()
        formatter.countStyle = .memory
        formatter.allowsNonnumericFormatting = false
        storage[key] = formatter
        return formatter.string(fromByteCount: value)
    }

    static func memory(_ value: UInt64) -> String {
        memory(Int64(clamping: value))
    }

    /// A size setting given in MB: "500 MB", "1 GB", "2.5 GB".
    static func megabytes(_ mb: Int) -> String {
        guard mb >= 1000 else { return "\(mb) MB" }
        let gb = (Double(mb) / 1000 * 100).rounded() / 100
        return gb == gb.rounded() ? "\(Int(gb)) GB" : "\(gb) GB"
    }

    static func bytes(_ value: UInt64) -> String {
        bytes(Int64(clamping: value))
    }

    static func abbreviated(_ path: String) -> String {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        if path == home { return "~" }
        if path.hasPrefix(home + "/") {
            return "~" + path.dropFirst(home.count)
        }
        return path
    }
}

@main
@MainActor
struct MacLeanApp: App {
    @NSApplicationDelegateAdaptor(MacLeanAppDelegate.self) private var delegate

    init() {
        Scrolling.install()
        // Live numbers for the menu bar even before a window opens.
        DispatchQueue.main.async { SystemMonitor.shared.start() }
        if SmokeTest.directory != nil {
            SmokeTest.stayBehind()
            DispatchQueue.main.async { SmokeTest.runIfRequested() }
        }
    }

    var body: some Scene {
        WindowGroup("MacLean", id: "main") {
            RootShell()
                .frame(minWidth: 760, minHeight: 520)
        }
        // A file or link opened from outside goes to the window there is
        // (see the app delegate), not to a second one made for it.
        .handlesExternalEvents(matching: [])
        .windowStyle(.hiddenTitleBar)
        .defaultSize(WindowFitter.preferredSize())
        .commands {
            CommandGroup(after: .toolbar) {
                Button("Bigger Interface") { InterfaceScale.shared.bigger() }
                    .keyboardShortcut("+", modifiers: .command)
                Button("Smaller Interface") { InterfaceScale.shared.smaller() }
                    .keyboardShortcut("-", modifiers: .command)
                Button("Actual Size") { InterfaceScale.shared.reset() }
                    .keyboardShortcut("0", modifiers: .command)
                Divider()
                Button("Toggle Sidebar") {
                    let width = NSApp.keyWindow?.frame.width ?? 1200
                    SidebarState.shared.toggle(windowWidth: width)
                }
                .keyboardShortcut("s", modifiers: [.command, .control])
            }
            // MacLean › Settings… (⌘,) opens MacLean's own Settings section.
            CommandGroup(replacing: .appSettings) {
                Button("Settings…") { Navigator.shared.go(.settings) }
                    .keyboardShortcut(",", modifiers: .command)
            }
            CommandMenu("Go") {
                Button("Search…") { QuickOpen.shared.toggle() }
                    .keyboardShortcut("k", modifiers: .command)
                Divider()
                Button("Back") { QuickOpen.shared.close(); Navigator.shared.back() }
                    .keyboardShortcut("[", modifiers: .command)
                Button("Forward") { QuickOpen.shared.close(); Navigator.shared.forward() }
                    .keyboardShortcut("]", modifiers: .command)
                Button("Up One Screen") { QuickOpen.shared.close(); Navigator.shared.pop() }
                    .keyboardShortcut(.upArrow, modifiers: .command)
                Divider()
                // Numbered from the top of the sidebar down.
                ForEach(Array(AppSection.allCases.enumerated()), id: \.element) { index, section in
                    Button(section.title) { QuickOpen.shared.close(); Navigator.shared.go(section) }
                        .keyboardShortcut(KeyEquivalent(Character("\(index + 1)")), modifiers: .command)
                }
                Divider()
                Button("System Settings › Full Disk Access") { SystemPane.privacy(.fullDiskAccess).open() }
                Button("System Settings › Login Items & Extensions") { SystemPane.loginItems.open() }
                Button("System Settings › Privacy & Security") { SystemPane.privacySecurity.open() }
            }
        }
    }
}


/// Keeps MacLean (and its menu bar item) running after the last window closes;
/// clicking the Dock icon reopens the window.
final class MacLeanAppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        MainActor.assumeIsolated { !MenuBarSettings.shared.runInBackground }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        RemovalPreference.initialize()
        // The first Smart Scan screen then finds the rules already read.
        EngineRules.warm()
        MainActor.assumeIsolated {
            let settings = MenuBarSettings.shared
            settings.applyActivationPolicy()
            // Settings used to apply this only once it was opened.
            SettingsStore.shared.applyAppearance()
            if SmokeTest.directory == nil { MenuBarController.shared.start() }
            ThreatWatcher.shared.start()
            Notifier.configure()
            // Finder's Services/Quick Action menu and maclean:// URLs both
            // land here and route into the existing uninstall review.
            NSApp.servicesProvider = self
            NSUpdateDynamicServices()
            NSAppleEventManager.shared().setEventHandler(
                self,
                andSelector: #selector(handleGetURL(_:withReplyEvent:)),
                forEventClass: AEEventClass(kInternetEventClass),
                andEventID: AEEventID(kAEGetURL)
            )
            if SmokeTest.directory == nil { Updater.shared.start() }
            // Start quietly in the menu bar when asked to (never during smoke tests).
            if !settings.openWindowAtLaunch, settings.showInMenuBar, SmokeTest.directory == nil {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) {
                    for window in NSApp.windows where window.identifier?.rawValue.hasPrefix("main") == true || window.title == "MacLean" {
                        window.close()
                    }
                }
            } else if SmokeTest.directory == nil {
                askForFullDiskAccessIfNeeded()
            }
        }
    }

    /// macOS never prompts for Full Disk Access by itself, so ask at launch
    /// while it is missing, until the user grants it or opts out.
    @MainActor
    private func askForFullDiskAccessIfNeeded() {
        let suppressKey = "fullDiskAccessPromptSuppressed"
        guard !UserDefaults.standard.bool(forKey: suppressKey) else { return }
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 1_200_000_000)
            let store = SettingsStore.shared
            await store.checkAccess()
            guard store.fullDiskAccessGranted != true else { return }
            let alert = NSAlert()
            alert.messageText = "MacLean needs Full Disk Access"
            alert.informativeText = "Without it, scans skip Mail, Safari, Messages and other apps' data."
            alert.addButton(withTitle: "Open Full Disk Access")
            alert.addButton(withTitle: "Not Now")
            alert.showsSuppressionButton = true
            alert.suppressionButton?.title = "Don't ask again"
            let response = alert.runModal()
            if alert.suppressionButton?.state == .on { UserDefaults.standard.set(true, forKey: suppressKey) }
            guard response == .alertFirstButtonReturn else { return }
            Navigator.shared.go(.settings, .settings(.fullDiskAccess))
            SystemPane.privacy(.fullDiskAccess).open()
        }
    }

    /// Dock icon clicked with no window open: bring the window back.
    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool { true }

    // MARK: - Uninstall entry points

    /// Finder › Services/Quick Actions: "Uninstall with MacLean".
    @objc func uninstallFromFinder(
        _ pboard: NSPasteboard,
        userData: String,
        error: UnsafeMutablePointer<NSString>
    ) {
        let urls = pboard.readObjects(
            forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]
        ) as? [URL] ?? []
        guard let app = urls.first(where: Self.isApplication) else {
            error.pointee = "Select an application bundle to uninstall."
            return
        }
        routeToUninstall(app.path)
    }

    /// maclean://uninstall?path=/Applications/Foo.app
    @objc private func handleGetURL(_ event: NSAppleEventDescriptor, withReplyEvent reply: NSAppleEventDescriptor) {
        guard let text = event.paramDescriptor(forKeyword: keyDirectObject)?.stringValue,
              let url = URL(string: text) else { return }
        openUninstallURL(url)
    }

    /// URL schemes opened while MacLean is already running.
    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls {
            if url.scheme?.lowercased() == "maclean" {
                openUninstallURL(url)
            } else if Self.isApplication(url) {
                routeToUninstall(url.path)
            }
        }
    }

    static func uninstallPath(from url: URL) -> String? {
        guard url.scheme?.lowercased() == "maclean" else { return nil }
        guard url.host?.lowercased() == "uninstall" else { return nil }
        guard let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              let path = components.queryItems?.first(where: { $0.name == "path" })?.value,
              !path.isEmpty else { return nil }
        return (path as NSString).expandingTildeInPath
    }

    private func openUninstallURL(_ url: URL) {
        guard let path = Self.uninstallPath(from: url) else { return }
        routeToUninstall(path)
    }

    private func routeToUninstall(_ path: String) {
        let url = URL(fileURLWithPath: (path as NSString).expandingTildeInPath)
        guard Self.isApplication(url) else {
            MainActor.assumeIsolated {
                ToastCenter.shared.show("Only an application bundle can be uninstalled.", error: true)
            }
            return
        }
        // The existing review screen owns the preview, sizes, selection and
        // Trash move. Every entry point lands on that one screen.
        MainActor.assumeIsolated {
            Navigator.shared.go(.apps, .apps(.uninstallPlan(url.path)))
            MenuBarPanel.showMainWindow()
        }
    }

    static func isApplication(_ url: URL) -> Bool {
        // A bundle extension is not enough: the service can be invoked on
        // stale aliases, so require an actual bundle on disk.
        guard url.pathExtension.lowercased() == "app" else { return false }
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory),
              isDirectory.boolValue else { return false }
        return FileManager.default.fileExists(atPath: url.appendingPathComponent("Contents/Info.plist").path)
    }
}
