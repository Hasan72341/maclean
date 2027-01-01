import MacLeanCore
import SwiftUI

struct SpaceOverviewScreen: View {
    @ObservedObject private var store = SpaceStore.shared
    @EnvironmentObject private var nav: Navigator

    /// The startup disk as the monitor last saw it.
    private static func disk(_ source: LiveSource) -> DiskSample { source.s.disk }

    var body: some View {
        ScreenScaffold("Storage", subtitle: "Where your storage goes, and what you can reclaim") {
            Button("Open Space Lens") { nav.push(.space(.lensHome)) }
                .buttonStyle(EditorialButtonStyle(kind: .primary))
        } content: {
            TileGrid {
                LiveStatTile(label: "Capacity", icon: "internaldrive", value: { Format.bytes(Self.disk($0).total) }, detail: { _ in "Startup disk" })
                LiveStatTile(
                    label: "Used", icon: "chart.pie",
                    liveTint: { Theme.load(Self.disk($0).usedFraction) },
                    value: { Format.bytes(Self.disk($0).used) },
                    detail: { Format.percent(Self.disk($0).usedFraction, digits: 1) + " of disk" },
                    history: { _ in SpaceStore.shared.usedHistory }
                )
                LiveStatTile(
                    label: "Free", icon: "externaldrive.badge.checkmark", liveTint: { Theme.load(Self.disk($0).usedFraction) },
                    value: { Format.bytes(Self.disk($0).available) },
                    detail: { "Purgeable ≈ " + Format.bytes(max(0, Self.disk($0).availableImportant - Self.disk($0).available)) },
                    history: { _ in SpaceStore.shared.freeHistory }
                )
                LiveStatTile(
                    label: "Disk read", icon: "arrow.down.doc", tint: Theme.info,
                    value: { Format.rate(Self.disk($0).readPerSec) }, detail: { "Total " + Format.bytes(Self.disk($0).totalRead) },
                    history: { $0.monitor.diskReadHistory }
                )
                LiveStatTile(
                    label: "Disk write", icon: "arrow.up.doc", tint: Theme.accent,
                    value: { Format.rate(Self.disk($0).writePerSec) }, detail: { "Total " + Format.bytes(Self.disk($0).totalWritten) },
                    history: { $0.monitor.diskWriteHistory }
                )
            }

            HStack(alignment: .top, spacing: 16) {
                Card("Startup disk") {
                    HStack(spacing: 22) {
                        LiveRing(
                            caption: "used", size: 140, lineWidth: 12, spoken: "Disk used", sample: "100%",
                            tint: { Theme.load(Self.disk($0).usedFraction) },
                            value: { Self.disk($0).usedFraction },
                            label: { Format.percent(Self.disk($0).usedFraction) }
                        )
                        VStack(alignment: .leading, spacing: 6) {
                            LiveKeyValueRow(key: "Total", value: { Format.bytes(Self.disk($0).total) })
                            LiveKeyValueRow(key: "Used", value: { Format.bytes(Self.disk($0).used) })
                            LiveKeyValueRow(key: "Available", value: { Format.bytes(Self.disk($0).available) })
                            LiveKeyValueRow(key: "When needed", value: { Format.bytes(Self.disk($0).availableImportant) })
                            KeyValueRow(key: "Measured in home", value: Format.bytes(measuredTotal))
                        }
                    }
                }
                .frame(maxWidth: 520)
                Card("Disk I/O · live") {
                    LiveChartView(
                        spec: LiveChartSpec(
                            series: [
                                .init(label: "Read", color: { _ in Theme.info }, values: { $0.monitor.diskReadHistory }),
                                .init(label: "Write", color: { _ in Theme.second }, values: { $0.monitor.diskWriteHistory }),
                            ],
                            format: { Format.rate($0) }
                        ),
                        height: 130
                    )
                    NavRow(icon: "waveform.path.ecg", title: "Disk activity", subtitle: "Throughput and free-space history", route: .monitor(.diskIO))
                }
            }

            Card("Home folder breakdown", trailing: breakdownTrailing) {
                VStack(alignment: .leading, spacing: 10) {
                    RefreshLine(state: store.breakdownState) { Task { await store.loadBreakdown(force: true) } }
                    if !store.breakdown.isEmpty {
                        StackedBar(segments: store.breakdown.prefix(8).enumerated().map { i, f in
                            .init(label: f.name, value: Double(f.bytes), color: SpacePalette.color(i), text: Format.bytes(f.bytes))
                        }, total: Double(max(SystemMonitor.shared.latest.disk.used, measuredTotal)))
                        let top = Double(store.breakdown.first?.bytes ?? 1)
                        ForEach(Array(store.breakdown.enumerated()), id: \.element.id) { i, folder in
                            BarRow(label: folder.name, value: Double(folder.bytes), total: max(top, 1),
                                   valueText: "\(Format.bytes(folder.bytes)) · \(Format.count(folder.files)) files",
                                   tint: SpacePalette.color(i)) {
                                nav.push(folder.name == "Trash" ? .cleanup(.trash) : .space(.lens(folder.path)))
                            }
                        }
                    } else if store.breakdownState.isLoading {
                        LoadingPanel(text: "Measuring home folders")
                    }
                }
            }

            SectionHeader(title: "What was found", detail: "by each finder")
            TileGrid(minWidth: 280) {
                NavRow(icon: "chart.pie", title: "Space Lens", subtitle: "Browse folders by size", value: Format.bytes(measuredTotal), route: .space(.lensHome))
                NavRow(icon: "clock", title: "Large & Old Files", subtitle: "Files over \(Format.megabytes(store.largeMinMB))",
                       value: store.largeState.loadedAt == nil ? nil : bytesOf(store.filteredLarge), route: .space(.largeOldFiles))
                NavRow(icon: "doc.on.doc", title: "Duplicates", subtitle: "Identical files",
                       value: store.dupState.loadedAt == nil ? nil : Format.bytes(store.duplicates.reduce(0) { $0 + $1.wastedBytes }), route: .space(.duplicates))
                NavRow(icon: "photo.stack", title: "Similar Images", subtitle: "Near-identical photos",
                       value: store.similarState.loadedAt == nil ? nil : "\(store.similar.count) groups", route: .space(.similarImages))
                NavRow(icon: "chart.bar.doc.horizontal", title: "File Types", subtitle: "Video, audio, images…",
                       value: store.typeReport.map { Format.bytes($0.totalBytes) }, route: .space(.fileTypes))
                NavRow(icon: "arrow.down.circle", title: "Downloads", subtitle: "By type and age",
                       value: store.downloadsState.loadedAt == nil ? nil : bytesOf(store.downloads), route: .space(.downloads))
                NavRow(icon: "doc.zipper", title: "Archives & Installers", subtitle: "zip, dmg, pkg, tar…",
                       value: store.archivesState.loadedAt == nil ? nil : bytesOf(store.archives), route: .space(.archives))
                NavRow(icon: Glyph.diskImage.rawValue, title: "Disk Images", subtitle: "Unused dmg / iso",
                       value: store.diskImagesState.loadedAt == nil ? nil : Format.bytes(store.diskImages.reduce(0) { $0 + $1.bytes }), route: .space(.diskImages))
                NavRow(icon: "hammer", title: "Project Build Files", subtitle: "node_modules, target…",
                       value: store.projectArtifactsState.loadedAt == nil ? nil : Format.bytes(store.projectArtifacts.reduce(0) { $0 + $1.bytes }), route: .space(.projectArtifacts))
                NavRow(icon: "folder.badge.minus", title: "Empty Folders", subtitle: "Nothing inside",
                       value: store.emptyState.loadedAt == nil ? nil : Format.count(store.emptyFolders.count), route: .space(.emptyFolders))
                NavRow(icon: "icloud", title: "Cloud Storage", subtitle: "iCloud, Dropbox, Drive",
                       value: store.cloud.map { Format.bytes($0.locations.reduce(0) { $0 + $1.bytes }) }, route: .space(.cloud))
                NavRow(icon: "paperclip", title: "Mail Attachments", subtitle: "Downloaded attachments",
                       value: store.mailState.loadedAt == nil ? nil : Format.bytes(store.mail.reduce(0) { $0 + $1.bytes }), route: .space(.mailAttachments))
            }
        }
        .task { await store.loadBreakdown() }
    }

    private var measuredTotal: Int64 { store.breakdown.reduce(0) { $0 + $1.bytes } }

    private var breakdownTrailing: String {
        store.breakdown.isEmpty ? "" : "\(Format.bytes(measuredTotal)) · \(store.breakdown.count) folders"
    }

    private func bytesOf(_ files: [SpaceFile]) -> String {
        Format.bytes(files.reduce(0) { $0 + $1.bytes })
    }
}
