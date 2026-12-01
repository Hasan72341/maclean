import MacLeanCore
import SwiftUI

/// The Developer section: project build folders first, then each toolchain
/// (Xcode, Android Studio, package caches, editors, Docker), then Homebrew
/// and the command line.
struct DeveloperHubScreen: View {
    @ObservedObject private var dev = DeveloperStore.shared
    @ObservedObject private var brew = HomebrewStore.shared
    @ObservedObject private var space = SpaceStore.shared
    @ObservedObject private var cleanup = CleanupStore.shared
    @ObservedObject private var settings = SettingsStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let projects = space.projectArtifacts.reduce(Int64(0)) { $0 + $1.bytes }
        let safeProjects = space.projectArtifacts.filter(\.autoselect).reduce(Int64(0)) { $0 + $1.bytes }
        let scanned = space.projectArtifactsState.loadedAt != nil
        let scanFailed: Bool = { if case .failed = space.projectArtifactsState { return true } else { return false } }()
        ScreenScaffold("Developer", subtitle: "What your developer tools leave on disk") {
            // The project scan drops a second request while one runs.
            RefreshLine(state: dev.state, disabled: dev.busy || space.cleaning) {
                Task { await dev.load() }
                Task { await space.scanProjectArtifacts() }
            }
        } content: {
            TileGrid {
                StatTile(label: "Safe to remove", value: dev.report.map { Format.bytes($0.reclaimable + safeProjects) } ?? (dev.state.isLoading || dev.state == .idle ? "…" : "—"),
                         detail: "toolchains and build folders", tint: Theme.success, icon: "checkmark.seal")
                StatTile(label: "Build folders", value: scanned ? Format.bytes(projects) : (scanFailed ? "—" : "…"),
                         detail: scanned ? "\(Format.count(space.projectArtifacts.count)) in \(Format.count(Set(space.projectArtifacts.map { ProjectPurgeList.project(of: $0.allowedRoot) }).count)) projects"
                             : (scanFailed ? "scan did not finish" : "searching your code folders"),
                         tint: Theme.warning, icon: "folder.badge.gearshape")
                ForEach(["xcode", "android"], id: \.self) { id in
                    let tool = dev.tool(id)
                    StatTile(label: DeveloperModule.info(id)?.name ?? id,
                             value: tool.map { Format.bytes($0.bytes) } ?? (dev.report == nil ? "…" : "—"),
                             detail: tool.map { t in t.version.map { "version \($0)" } ?? "\(t.groups.count) kind\(t.groups.count == 1 ? "" : "s") of data" } ?? (dev.report == nil ? nil : "not installed"),
                             icon: DeveloperModule.info(id)?.icon)
                }
                StatTile(label: "Package caches", value: dev.tool("packages").map { Format.bytes($0.bytes) } ?? (dev.report == nil ? "…" : "—"),
                         detail: dev.tool("packages").map { "\($0.groups.flatMap(\.items).count) managers" }, icon: "shippingbox.circle")
            }

            SectionHeader(title: "Projects")
            ProjectPurgeSummaryCard()

            SectionHeader(title: "Toolchains")
            TileGrid(minWidth: 300) {
                ForEach(DeveloperModule.tools, id: \.id) { info in
                    let tool = dev.tool(info.id)
                    NavRow(icon: info.icon, title: info.name, subtitle: toolSubtitle(info.id, tool),
                           value: tool.map { Format.bytes($0.bytes) } ?? (dev.state.isLoading ? "…" : "—"),
                           tint: tool?.running == true ? Theme.warning : Theme.accent,
                           route: .developer(.tool(info.id)))
                }
                NavRow(icon: "sparkles", title: "AI Tool Data", subtitle: "Models and caches",
                       value: cleanup.hasResults ? Format.bytes(cleanup.items(in: .ai).reduce(0) { $0 + $1.bytes }) : "Scan", route: .cleanup(.aiData))
            }

            SectionHeader(title: "Packages & Terminal")
            TileGrid(minWidth: 300) {
                NavRow(icon: "cup.and.saucer", title: "Homebrew", subtitle: brewSubtitle,
                       value: brew.installedState.loadedAt == nil ? nil : Format.count(brew.packages.count), route: .homebrew(.overview))
                NavRow(icon: "terminal", title: "Command-Line Tool", subtitle: settings.shellStatusError ?? "maclean purge, maclean dev and the rest in Terminal",
                       value: terminalValue,
                       tint: settings.shellStatus?.onPathIsCurrent == true ? Theme.success : (settings.shellStatusError == nil ? Theme.accent : Theme.warning),
                       route: .settings(.cliInstall))
            }
        }
        .onAppear {
            dev.loadIfNeeded()
            if space.projectArtifactsState == .idle { Task { await space.scanProjectArtifacts() } }
            brew.loadInstalledIfNeeded()
            Task { await settings.loadShellStatus() }
        }
    }

    private func toolSubtitle(_ id: String, _ tool: DevTool?) -> String {
        if let tool, tool.running { return "\(tool.name) is running" }
        return DeveloperModule.summary(id)
    }

    private var brewSubtitle: String {
        guard brew.isInstalled else { return "Formulae, casks and services" }
        let outdated = brew.outdatedState.loadedAt == nil ? "" : " · \(brew.outdated.count) outdated"
        return "Homebrew \(brew.shortVersion)\(outdated)"
    }

    private var terminalValue: String {
        guard let status = settings.shellStatus else { return settings.shellStatusError == nil ? "…" : "Can't check" }
        if status.onPathIsCurrent { return "Ready" }
        return status.onPath == nil ? "Set up" : "Other copy"
    }
}

/// The biggest projects by build folder size, straight to the purge screen.
struct ProjectPurgeSummaryCard: View {
    @ObservedObject private var space = SpaceStore.shared
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let groups = Dictionary(grouping: space.projectArtifacts) { ProjectPurgeList.project(of: $0.allowedRoot) }
            .map { (project: $0.key, bytes: $0.value.reduce(Int64(0)) { $0 + $1.bytes }, count: $0.value.count) }
            .sorted { $0.bytes > $1.bytes }
        let peak = Double(groups.first?.bytes ?? 1)
        Card("Project build files", trailing: space.projectArtifactsState.loadedAt == nil ? nil : "\(groups.count) projects") {
            VStack(alignment: .leading, spacing: 8) {
                Text(verbatim: "node_modules, target, .build, Pods and other folders your tools regenerate. Recently used ones are never preselected.")
                    .font(Type.text(12)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                if space.projectArtifactsState.isLoading && groups.isEmpty {
                    SpaceProgressPanel(title: "Searching code folders", info: space.progress["projects"]) { space.cancel("projects") }
                } else if case .failed(let message) = space.projectArtifactsState {
                    ErrorPanel(message: message == "Scan stopped" ? "The search for build folders was stopped." : "Could not search your code folders: \(message)") {
                        Task { await space.scanProjectArtifacts() }
                    }
                }
                ForEach(groups.prefix(6), id: \.project) { group in
                    BarRow(label: (group.project as NSString).lastPathComponent, value: Double(group.bytes), total: max(peak, 1),
                           valueText: "\(Format.bytes(group.bytes)) · \(group.count)") {
                        nav.push(.space(.projectArtifacts))
                    }
                }
                HStack {
                    Spacer()
                    Button("Review and purge") { nav.push(.space(.projectArtifacts)) }
                        .buttonStyle(EditorialButtonStyle(kind: .primary))
                }
            }
        }
    }
}
