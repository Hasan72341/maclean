import MacLeanCore
import SwiftUI

enum DeveloperRoute: Hashable {
    /// One toolchain from `maclean dev`: xcode, android, packages, editors, docker.
    case tool(String)
}

enum DeveloperModule {
    /// The toolchains `maclean dev` reports, in the order they are shown.
    static let tools: [(id: String, name: String, icon: String, keywords: String)] = [
        ("xcode", "Xcode", "hammer",
         "xcode derived data deriveddata archives simulators device support ios swift swiftpm previews"),
        ("android", "Android Studio", "iphone.gen3",
         "android studio emulators avd sdk system images ndk gradle kotlin"),
        ("packages", "Package Caches", "shippingbox.circle",
         "npm yarn pnpm bun pip uv poetry go cargo cocoapods carthage maven composer pub flutter deno caches"),
        ("editors", "Editors & IDEs", "chevron.left.slash.chevron.right",
         "jetbrains intellij pycharm webstorm vs code vscode cursor windsurf vscodium caches logs"),
        ("docker", "Docker", "cube.box", "docker containers images volumes docker.raw"),
    ]

    /// What a tool leaves on disk, in a few words: the hub row and the tool
    /// page's subtitle.
    static func summary(_ id: String) -> String {
        switch id {
        case "xcode": return "DerivedData, archives, simulators, device support"
        case "android": return "Emulators, SDK images, Gradle, Studio caches"
        case "packages": return "npm, pip, Cargo, Go, CocoaPods, Maven…"
        case "editors": return "JetBrains, VS Code, Cursor caches and logs"
        case "docker": return "Disk image used by containers"
        default: return "Caches and build data"
        }
    }

    static func info(_ id: String) -> (id: String, name: String, icon: String, keywords: String)? {
        tools.first { $0.id == id }
    }

    @MainActor @ViewBuilder
    static func destination(_ route: DeveloperRoute) -> some View {
        switch route {
        case .tool(let id): DeveloperToolScreen(toolID: id)
        }
    }

    static func title(_ route: DeveloperRoute) -> String {
        switch route {
        case .tool(let id): return info(id)?.name ?? id
        }
    }
}

/// What `maclean dev` found, shared by the Developer hub and the tool screens.
@MainActor
final class DeveloperStore: ObservableObject {
    static let shared = DeveloperStore()

    @Published private(set) var report: DevReport?
    @Published private(set) var state: LoadState = .idle
    @Published private(set) var busy = false
    @Published var selection = Set<String>()
    @Published private(set) var lastResult: DevCleanResult?
    /// The report's paths that exist on disk, checked once per report so rows
    /// know whether they can be shown in Finder.
    @Published private(set) var existing = Set<String>()
    /// Every item a report has listed. Only items never seen get the engine's
    /// pick, so "Select none" survives a rescan.
    private var seen = Set<String>()
    private var measuring = false
    private var measureAgain = false

    func tool(_ id: String) -> DevTool? { report?.tools.first { $0.id == id } }

    func loadIfNeeded() {
        if state == .idle { Task { await load() } }
    }

    /// Measures again. Held while a clean runs: it measures when it ends.
    func load() async {
        guard !busy else { return }
        await measure()
    }

    /// One measurement at a time; asking during one runs another after it,
    /// so a clean's reload is never lost to a load already in flight.
    private func measure() async {
        if measuring {
            measureAgain = true
            return
        }
        measuring = true
        defer { measuring = false }
        repeat {
            measureAgain = false
            state = .loading("Measuring developer tools…")
            do {
                let report = try await RustBackend.devReport()
                let paths = report.tools.flatMap(\.groups).flatMap(\.items).map(\.path)
                existing = await Task.detached { Set(paths.filter { FileManager.default.fileExists(atPath: $0) }) }.value
                self.report = report
                let items = report.tools.flatMap(\.groups).filter(\.removable).flatMap(\.items)
                let keys = Set(items.map(\.key))
                selection.formIntersection(keys)
                selection.formUnion(items.filter { $0.autoselect && !seen.contains($0.key) }.map(\.key))
                seen.formUnion(keys)
                state = .loaded(Date())
            } catch {
                state = .failed(error.localizedDescription)
            }
        } while measureAgain
    }

    static func preselected(_ report: DevReport) -> Set<String> {
        Set(report.tools.flatMap(\.groups).filter(\.removable).flatMap(\.items).filter(\.autoselect).map(\.key))
    }

    func items(in tool: DevTool) -> [(group: DevGroup, item: DevItem)] {
        tool.groups.filter(\.removable).flatMap { group in group.items.map { (group, $0) } }
    }

    /// Removes the chosen items of one tool, deleted or moved to the Trash as
    /// Settings → General says (simulators are deleted with simctl), then
    /// measures again.
    func clean(_ tool: DevTool) async -> DevCleanResult {
        let chosen = items(in: tool).filter { selection.contains($0.item.key) }
        guard !chosen.isEmpty, !busy else { return DevCleanResult() }
        busy = true
        defer { busy = false }
        if !measuring { state = .loading("Cleaning \(tool.name)…") }
        let simulators = chosen.filter { $0.group.action == "simulator" }.compactMap(\.item.id)
        let paths = chosen.filter { $0.group.action == "trash" }.map(\.item.path)
        var result: DevCleanResult
        do {
            result = try await RustBackend.devClean(paths: paths, simulators: simulators)
        } catch {
            result = DevCleanResult()
            result.failed = chosen.map { DeepCleanFailure(path: $0.item.path, reason: error.localizedDescription) }
        }
        lastResult = result
        var summary = RemovalSummary()
        summary.removed = result.removed.count
        summary.bytes = result.bytes
        summary.failures = result.failed.map { ($0.path, $0.reason) }
        summary.trashMoves = result.moves.map { ($0.from, $0.to) }
        _ = ActivityLog.shared.record("Developer", "\(tool.name): cleaned", summary)
        selection.subtract(result.removed)
        // What comes back later (a cache rebuilt) is new and picked again.
        seen.subtract(result.removed)
        await measure()
        return result
    }
}
