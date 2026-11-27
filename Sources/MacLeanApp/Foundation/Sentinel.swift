import Foundation
import MacLeanCore

/// Runs the existing leftover engine for an app the realtime monitor saw
/// move to the Trash. Detection is Rust/FSEvents in maclean-monitor; the
/// cleanup is the same Rust ArtifactCleaner the App Leftovers screens use.
@MainActor
final class Sentinel {
    static let shared = Sentinel()

    private var busy: Set<String> = []

    func clean(_ alert: MonitorAlert) async {
        guard !busy.contains(alert.path) else { return }
        busy.insert(alert.path)
        defer { busy.remove(alert.path) }

        let appURL = URL(fileURLWithPath: alert.path)
        guard let bundleID = Bundle(url: appURL)?.bundleIdentifier else {
            ToastCenter.shared.show("Could not read the trashed app's bundle.", error: true)
            return
        }

        AppsStore.shared.loadOrphans(force: true)
        for _ in 0..<40 where AppsStore.shared.orphansState.isLoading {
            try? await Task.sleep(nanoseconds: 150_000_000)
        }
        guard let group = AppsStore.shared.orphans.first(where: { $0.appID == bundleID }) else {
            ToastCenter.shared.show("No leftovers found for \(appURL.deletingPathExtension().lastPathComponent).")
            return
        }
        let items = group.items.filter(\.autoselect)
        guard !items.isEmpty else {
            ToastCenter.shared.show("No safe leftovers found for \(group.displayName).")
            return
        }

        let summary = await AppsStore.shared.cleanLeftovers(items, title: "Sentinel: \(group.displayName)")
        if summary.failures.isEmpty {
            ToastCenter.shared.show("Sentinel cleaned \(Format.bytes(summary.bytes)) of \(group.displayName) leftovers")
        } else {
            ToastCenter.shared.show(
                "Sentinel removed \(summary.removed) items; \(summary.failures.count) need review.",
                error: true
            )
        }
    }
}
