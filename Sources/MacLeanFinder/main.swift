import AppKit
import FinderSync

/// Finder Sync entry point. The system instantiates this class from the appex's
/// NSExtensionPrincipalClass; it is not a normal application.
final class FinderSync: FIFinderSync {
    override init() {
        super.init()
        let controller = FIFinderSyncController.default()
        var directories: Set<URL> = []
        let applications = URL(fileURLWithPath: "/Applications")
        // Sandboxed, NSHomeDirectory() is the extension's container; the real
        // home comes from the user database.
        let home = getpwuid(getuid()).flatMap { String(validatingCString: $0.pointee.pw_dir) } ?? NSHomeDirectory()
        let userApplications = URL(fileURLWithPath: home).appendingPathComponent("Applications")
        for directory in [applications, userApplications] where FileManager.default.fileExists(atPath: directory.path) {
            directories.insert(directory)
        }
        controller.directoryURLs = directories
    }

    override var toolbarItemName: String { "Uninstall with MacLean" }
    override var toolbarItemToolTip: String {
        "Review the app and its leftovers, then move them to the Trash."
    }
    override var toolbarItemImage: NSImage {
        NSImage(systemSymbolName: "trash", accessibilityDescription: nil) ?? NSImage()
    }

    override func menu(for menuKind: FIMenuKind) -> NSMenu {
        let menu = NSMenu(title: "")
        let item = NSMenuItem(
            title: "Uninstall with MacLean",
            action: #selector(uninstallSelected(_:)),
            keyEquivalent: ""
        )
        item.target = self
        menu.addItem(item)
        return menu
    }

    @objc private func uninstallSelected(_ sender: Any?) {
        let controller = FIFinderSyncController.default()
        var urls = controller.selectedItemURLs() ?? []
        if let targeted = controller.targetedURL() {
            urls.append(targeted)
        }
        guard let application = urls.first(where: isApplication) else { return }

        var components = URLComponents()
        components.scheme = "maclean"
        components.host = "uninstall"
        components.queryItems = [URLQueryItem(name: "path", value: application.path)]
        if let url = components.url {
            NSWorkspace.shared.open(url)
        }
    }

    private func isApplication(_ url: URL) -> Bool {
        url.pathExtension.lowercased() == "app"
    }
}
