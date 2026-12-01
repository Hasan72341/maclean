import SwiftUI

/// Swap in use, the swap files on disk, and the apps holding memory out of
/// RAM, each with Quit. MacLean never touches the swap files: macOS frees swap
/// once the memory in it is released, and deletes files it no longer needs.
struct PerformanceSwapScreen: View {
    @ObservedObject private var store = PerformanceStore.shared

    var body: some View {
        ScreenScaffold("Free Up Swap", subtitle: "Quit the apps holding memory out of RAM, and macOS frees their swap") {
            RefreshLine(state: store.swapState) { Task { await store.loadSwap(force: true) } }
        } content: {
            TileGrid {
                LiveStatTile(
                    label: "Swap used", icon: "arrow.left.arrow.right",
                    liveTint: { $0.s.memory.swapUsed > 0 ? Theme.warning : Theme.ink },
                    value: { Format.memory($0.s.memory.swapUsed) }, detail: { "of \(Format.memory($0.s.memory.swapTotal))" },
                    history: { $0.monitor.swapHistory }
                )
                if let usage = store.swap?.swap {
                    StatTile(label: "Swap files", value: "\(usage.files.count)",
                             detail: "\(Format.memory(usage.filesBytes)) on the startup disk", icon: "doc")
                }
                if let holders = store.swap?.holders {
                    StatTile(label: "Out of RAM", value: Format.memory(holders.reduce(0) { $0 + $1.outOfRamBytes }),
                             detail: "in \(holders.count) apps", icon: "rectangle.compress.vertical")
                }
                if let last = store.swapQuit {
                    StatTile(label: "Last quit freed", value: Format.memory(max(0, last.before - last.after)),
                             detail: "swap, by quitting \(last.outcome.name)", tint: Theme.success, icon: "checkmark.circle")
                }
            }

            Card("How swap is freed") {
                Text("macOS frees swap when the app holding it quits. Swap files cannot be removed by hand.")
                    .font(Type.text(12)).foregroundStyle(Theme.ink).fixedSize(horizontal: false, vertical: true)
            }

            Card("Swap · live") {
                LiveChartView(
                    spec: LiveChartSpec(
                        series: [.init(label: "Swap used", color: { _ in Theme.warning }, values: { $0.monitor.swapHistory })],
                        liveMax: { max(Double($0.s.memory.swapTotal), ($0.monitor.swapHistory.max() ?? 0) * 1.1, 1) },
                        format: { MonitorFmt.memory($0) }
                    ),
                    height: 110
                )
            }

            if case .failed(let message) = store.swapState {
                ErrorPanel(message: message) { Task { await store.loadSwap(force: true) } }
            } else if let holders = store.swap?.holders {
                if holders.isEmpty {
                    EmptyPanel(icon: "checkmark.circle", title: "No app has memory out of RAM",
                               message: "Everything fits in memory, so there is no swap to free.")
                } else {
                    Card("Memory out of RAM", trailing: "most first") {
                        ForEach(holders) { holder in
                            row(holder)
                        }
                    }
                }
            }
        }
        .task { await store.loadSwap() }
    }

    private func row(_ holder: SwapReport.Holder) -> some View {
        let stillOpen = store.swapQuit.map { $0.outcome.pid == holder.pid && $0.outcome.result == "stillRunning" } ?? false
        let quitting = store.swapQuitting != nil && store.swapQuitting == holder.pid
        return HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(holder.name).font(Type.text(13, weight: .medium)).foregroundStyle(Theme.ink).lineLimit(1)
                Text(detail(holder)).font(Type.mono(10)).foregroundStyle(Theme.muted).lineLimit(1)
            }
            Spacer()
            Text(Format.memory(holder.outOfRamBytes)).font(Type.mono(12)).foregroundStyle(Theme.warning)
                .frame(minWidth: 80, alignment: .trailing)
            Group {
                if let reason = holder.protected {
                    RiskBadge(text: reason, tint: Theme.info)
                } else if holder.pid == nil {
                    RiskBadge(text: "helpers only", tint: Theme.info)
                } else if quitting {
                    ProgressView().controlSize(.small)
                } else {
                    ConfirmButton(
                        title: stillOpen ? "Force Quit" : "Quit",
                        message: stillOpen
                            ? "Force quit \(holder.name)? Anything unsaved in it is lost."
                            : "Quit \(holder.name)? It can ask to save first. Its \(Format.memory(holder.outOfRamBytes)) out of RAM is then released.",
                        kind: stillOpen ? .destructive : .secondary,
                        disabled: store.swapQuitting != nil
                    ) {
                        Task { await store.quitSwapHolder(holder, force: stillOpen) }
                    }
                }
            }
            .frame(width: 150, alignment: .trailing)
        }
        .padding(.vertical, 4)
    }

    private func detail(_ holder: SwapReport.Holder) -> String {
        var parts: [String] = []
        if let pid = holder.pid { parts.append("pid \(pid)") }
        if holder.processes > 1 { parts.append("\(holder.processes) processes") }
        parts.append("\(Format.memory(holder.memoryBytes)) in all")
        return parts.joined(separator: " · ")
    }
}
