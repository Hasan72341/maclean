import AppKit
import MacLeanCore
import SwiftUI

// MARK: - CLI install

struct SettingsCLIInstallScreen: View {
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        let status = store.shellStatus
        let ready = status?.onPathIsCurrent == true
        let ourLinks = status?.links.filter(\.ours) ?? []
        ScreenScaffold("Command-Line Tool", subtitle: "Use MacLean from Terminal") {
            RefreshLine(state: store.engineState) {
                Task {
                    await store.loadEngine()
                    await store.loadShellStatus()
                }
            }
        } content: {
            let unread = status == nil ? (store.shellStatusError == nil ? "…" : "—") : nil
            TileGrid {
                StatTile(label: "In Terminal", value: unread ?? (ready ? "Ready" : (status?.onPath == nil ? "Not set up" : "Other copy")),
                         detail: status?.onPath.map(Format.abbreviated) ?? (store.shellStatusError == nil ? "type maclean in a new window" : "could not check"),
                         tint: ready ? Theme.success : Theme.look, icon: "terminal")
                StatTile(label: "Tab completion", value: unread ?? (status?.completionInstalled == true ? "On" : "Off"),
                         tint: status?.completionInstalled == true ? Theme.success : Theme.ink, icon: "keyboard")
                StatTile(label: "Version", value: store.engineInfo.cliVersion.isEmpty ? "—" : store.engineInfo.cliVersion, icon: "terminal")
            }

            if store.installCommand() != nil {
                Card("maclean in Terminal", trailing: ready ? "ready" : nil) {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(pathText(status))
                            .font(Type.text(12)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 10) {
                            if !ready {
                                ConfirmButton(
                                    title: ourLinks.isEmpty ? "Set Up" : "Repair",
                                    message: "Lets you type maclean, or mc for short, in Terminal.\(SettingsStore.canWrite("/usr/local/bin") ? "" : " Needs Touch ID or your password.")",
                                    kind: .primary,
                                    disabled: store.cliInstallBusy
                                ) { Task { await store.installCLI() } }
                            }
                            if !ourLinks.isEmpty {
                                ConfirmButton(
                                    title: "Remove",
                                    message: "Terminal stops knowing maclean. The app is not affected.",
                                    kind: .destructive,
                                    disabled: store.cliInstallBusy
                                ) { Task { await store.uninstallCLI() } }
                            }
                            if store.cliInstallBusy { ProgressView().controlSize(.small) }
                        }
                    }
                }
            } else if store.engineState.isLoading {
                LoadingPanel(text: "Checking…")
            } else {
                ErrorPanel(message: "Part of MacLean is missing. Please install it again.") {
                    Task { await store.loadEngine() }
                }
            }

            if store.shellStatusError != nil {
                ErrorPanel(message: "Could not check your Terminal.",
                           solution: status == nil ? "Please try again." : "Showing the last answer.") {
                    Task { await store.loadShellStatus() }
                }
            }

            if let status {
                Card("Tab completion", trailing: status.shell) {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(status.completionInstalled
                             ? "Press Tab to finish a maclean command."
                             : "Lets you press Tab to finish a maclean command.")
                            .font(Type.text(12)).foregroundStyle(Theme.muted).fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 10) {
                            if status.completionInstalled {
                                Button("Turn Off") { Task { await store.setCompletion(false) } }
                                    .buttonStyle(EditorialButtonStyle(kind: .secondary)).disabled(store.cliInstallBusy)
                            } else {
                                Button("Turn On") { Task { await store.setCompletion(true) } }
                                    .buttonStyle(EditorialButtonStyle(kind: .primary)).disabled(store.cliInstallBusy)
                                if status.onPath == nil {
                                    Text("Works once maclean is set up.").font(Type.text(11)).foregroundStyle(Theme.look)
                                }
                            }
                        }
                    }
                }
            }

            Card("Try it") {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach([
                        "maclean status", "maclean scan", "maclean clean --dry-run", "maclean purge --dry-run",
                        "maclean brew --outdated", "maclean lens ~/Downloads", "maclean help",
                    ], id: \.self) { line in
                        HStack {
                            Text("$ " + line).font(Type.mono(12)).foregroundStyle(Theme.ink)
                            Spacer()
                            Button("Copy") { SettingsStore.copy(line) }.buttonStyle(EditorialButtonStyle(kind: .inline))
                        }
                    }
                }
            }
        }
        .onAppear {
            store.loadEngineIfNeeded()
            store.refreshCLILink()
            Task {
                await store.loadShellStatus()
            }
        }
    }

    private func pathText(_ status: ShellStatus?) -> String {
        guard let status else {
            return store.shellStatusError == nil ? "Checking what a new Terminal window runs…" : "Could not check what a new Terminal window runs."
        }
        if status.onPathIsCurrent {
            return "Type maclean in any new Terminal window."
        }
        if let other = status.onPath {
            return "Terminal uses another copy of maclean (\(Format.abbreviated(other)))."
        }
        return "Terminal can't find maclean yet."
    }
}

// MARK: - Licenses

struct SettingsLicensesScreen: View {
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        ScreenScaffold("Licenses", subtitle: "Third-party components bundled with MacLean") {
            RefreshLine(state: store.licenseState) { Task { await store.loadLicenses() } }
        } content: {
            TileGrid {
                StatTile(label: "Notices", value: Format.count(store.licenses.count), icon: "doc.text")
                StatTile(label: "Total text", value: Format.bytes(store.licenses.reduce(0) { $0 + $1.bytes }), icon: "textformat")
            }
            if store.licenseState.isLoading && store.licenses.isEmpty {
                LoadingPanel(text: "Locating license files…")
            } else if store.licenses.isEmpty {
                EmptyPanel(icon: "questionmark.folder", title: "No license files found", message: "Bundled resources were not located.")
            } else {
                VStack(spacing: 8) {
                    ForEach(store.licenses) { license in
                        NavRow(icon: "doc.text", title: license.name, subtitle: license.summary, value: Format.bytes(license.bytes), route: .settings(.licenseDetail(license.name)))
                    }
                }
            }
            Card {
                Text("MacLean is built with these open-source projects.")
                    .font(Type.text(12)).foregroundStyle(Theme.muted)
            }
        }
        .onAppear { store.loadLicensesIfNeeded() }
    }
}

struct SettingsLicenseDetailScreen: View {
    let name: String
    @ObservedObject private var store = SettingsStore.shared

    var body: some View {
        let license = store.licenses.first { $0.name == name }
        ScreenScaffold(name, subtitle: license.map { Format.abbreviated($0.path) }) {
            if let license {
                Button("Copy") { SettingsStore.copy(license.text) }
                Button("Reveal") { EngineActions.reveal(license.path) }
            }
        } content: {
            if let license {
                TileGrid {
                    StatTile(label: "Size", value: Format.bytes(license.bytes), icon: "doc")
                    StatTile(label: "Lines", value: Format.count(license.text.split(separator: "\n", omittingEmptySubsequences: false).count), icon: "text.alignleft")
                    StatTile(label: "Words", value: Format.count(license.text.split(whereSeparator: { $0.isWhitespace }).count), icon: "textformat")
                }
                Card {
                    Text(license.text).font(Type.mono(11)).foregroundStyle(Theme.ink).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
            } else if store.licenseState.isLoading {
                LoadingPanel(text: "Loading…")
            } else {
                EmptyPanel(icon: "questionmark.folder", title: "License not found")
            }
        }
        .onAppear { store.loadLicensesIfNeeded() }
    }
}
