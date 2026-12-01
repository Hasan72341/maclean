import AppKit
import Foundation

/// The bundled Finder Sync extension ("Uninstall with MacLean" when you
/// right-click an app in Finder). macOS registers it but leaves it off until
/// the user turns it on; this reads and changes that through `pluginkit`.
@MainActor
final class FinderExtension: ObservableObject {
    static let shared = FinderExtension()
    nonisolated static let identifier = "xyz.nyora.maclean.finder"

    enum State: Equatable {
        case unknown, on, off, missing
    }

    @Published private(set) var state: State = .unknown
    @Published private(set) var working = false

    private var appexPath: String {
        Bundle.main.bundleURL.appendingPathComponent("Contents/PlugIns/MacLeanFinder.appex").path
    }

    func refresh() {
        Task {
            let output = await Self.pluginkit(["-m", "-i", Self.identifier])
            state = Self.parse(output)
        }
    }

    /// Registers the extension if macOS has not yet, then turns it on.
    func turnOn() {
        guard !working else { return }
        working = true
        Task {
            defer { working = false }
            if FileManager.default.fileExists(atPath: appexPath) {
                _ = await Self.pluginkit(["-a", appexPath])
            }
            _ = await Self.pluginkit(["-e", "use", "-i", Self.identifier])
            state = Self.parse(await Self.pluginkit(["-m", "-i", Self.identifier]))
            if state == .on {
                ToastCenter.shared.show("Finder: right-click an app › Uninstall with MacLean")
            } else {
                openSettings()
            }
        }
    }

    func turnOff() {
        Task {
            _ = await Self.pluginkit(["-e", "ignore", "-i", Self.identifier])
            state = Self.parse(await Self.pluginkit(["-m", "-i", Self.identifier]))
        }
    }

    /// System Settings › Login Items & Extensions, where Finder extensions live.
    func openSettings() {
        for link in ["x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
                     "x-apple.systempreferences:com.apple.ExtensionsPreferences"] {
            if let url = URL(string: link), NSWorkspace.shared.open(url) { return }
        }
    }

    /// `pluginkit -m` prints `+` for on, `-` for off and a space for the
    /// default, which for Finder extensions is off; nothing when unregistered.
    nonisolated static func parse(_ output: String) -> State {
        guard let line = output.split(separator: "\n").first(where: { $0.contains(identifier) }) else {
            return .missing
        }
        return line.trimmingCharacters(in: .init(charactersIn: "\t")).first == "+" ? .on : .off
    }

    private nonisolated static func pluginkit(_ arguments: [String]) async -> String {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                let process = Process()
                process.executableURL = URL(fileURLWithPath: "/usr/bin/pluginkit")
                process.arguments = arguments
                let pipe = Pipe()
                process.standardOutput = pipe
                process.standardError = FileHandle.nullDevice
                do {
                    try process.run()
                    let data = pipe.fileHandleForReading.readDataToEndOfFile()
                    process.waitUntilExit()
                    continuation.resume(returning: String(decoding: data, as: UTF8.self))
                } catch {
                    continuation.resume(returning: "")
                }
            }
        }
    }
}
