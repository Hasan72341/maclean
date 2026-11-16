import Combine
import SwiftUI

// The live counterparts of `StatTile`, `LiveChart`, `RingGauge` and
// `KeyValueRow`. SwiftUI draws the frame, label and icon; the number, graph
// or ring is a slot filled in by the enclosing `LiveSurface`.

// MARK: - What rarely changes

/// The few facts about the system that change what SwiftUI itself draws (an
/// icon, a colour, a title), as opposed to the numbers that change with every
/// sample. A view that observes this is re-evaluated when one of them flips,
/// which is rare, instead of once per sample.
@MainActor
final class LiveShape: ObservableObject {
    static let shared = LiveShape()

    struct Facts: Equatable {
        var hasBattery = false
        var charging = false
        var batteryLow = false
        /// 0 plenty of room, 1 filling up, 2 nearly full.
        var diskLevel = 0
        var thermal = ProcessInfo.ThermalState.nominal
        var thermalTitle = "Nominal"
        var pressureLevel = 1
        var pressureTitle = "Normal"
        var coreCount = 0

        init() {}

        init(_ s: MetricsSnapshot) {
            hasBattery = s.battery != nil
            charging = s.battery?.isCharging ?? false
            batteryLow = (s.battery?.percent ?? 100) < 20
            diskLevel = s.disk.usedFraction >= 0.85 ? 2 : (s.disk.usedFraction >= 0.6 ? 1 : 0)
            thermal = s.thermalState
            thermalTitle = s.thermalTitle
            pressureLevel = s.memory.pressureLevel
            pressureTitle = s.memory.pressureTitle
            coreCount = s.cpu.cores.count
        }

        var diskTint: Color { [Theme.success, Theme.warning, Theme.danger][min(2, max(0, diskLevel))] }
    }

    @Published private(set) var facts: Facts
    @Published private(set) var paused: Bool
    @Published private(set) var intervalSeconds: Double

    private var watches: Set<AnyCancellable> = []

    private init() {
        let monitor = SystemMonitor.shared
        let store = MonitorStore.shared
        facts = Facts(monitor.latest)
        paused = store.paused
        intervalSeconds = monitor.intervalSeconds
        monitor.snapshotUpdates
            .sink { [weak self] snapshot in
                MainActor.assumeIsolated { self?.take(Facts(snapshot)) }
            }
            .store(in: &watches)
        monitor.$intervalSeconds
            .sink { [weak self] value in
                MainActor.assumeIsolated {
                    guard let self, self.intervalSeconds != value else { return }
                    self.intervalSeconds = value
                }
            }
            .store(in: &watches)
        store.$paused
            .sink { [weak self] value in
                MainActor.assumeIsolated {
                    guard let self, self.paused != value else { return }
                    self.paused = value
                }
            }
            .store(in: &watches)
    }

    private func take(_ next: Facts) {
        if next != facts { facts = next }
    }
}

// MARK: - Components

/// `StatTile` with a live value, detail line and graph.
struct LiveStatTile: View {
    let label: String
    var icon: String?
    var tint: Color = Theme.ink
    let value: LiveValue<String>
    var detail: LiveValue<String>?
    var history: LiveValue<[Double]>?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                if let icon {
                    Image(systemName: icon).font(.system(size: 11)).foregroundStyle(tint == Theme.ink ? Theme.muted : tint)
                }
                Text(label.uppercased())
                    .font(Type.label)
                    .tracking(1)
                    .foregroundStyle(Theme.muted)
                    .lineLimit(1)
            }
            LiveText(.numeral(24), color: { [tint] _ in tint }, fit: .shrink(0.6), label: label, text: value)
            if let detail {
                LiveText(.text(11), color: { _ in Theme.faint }, text: detail)
            }
            if let history {
                // Always there, so the tile does not grow when its second sample arrives.
                LiveSlot(content: .spark(tint: { [tint] _ in tint == Theme.ink ? Theme.accent : tint }, values: history))
                    .frame(height: 24)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.canvas))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.line, lineWidth: 1))
    }
}

/// `LiveChart` with its legend and lines drawn live; the plot's background
/// and grid stay in SwiftUI, drawn once.
struct LiveChartView: View {
    let spec: LiveChartSpec
    var height: CGFloat = 140

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            // As tall as the legend's two fonts.
            ZStack {
                Text("0").font(Type.text(11))
                Text("0").font(Type.mono(11, weight: .semibold))
            }
            .hidden()
            .frame(maxWidth: .infinity, alignment: .leading)
            .overlay { LiveSlot(content: .legend(spec)) }

            LiveSlot(content: .plot(spec))
                .frame(height: height)
                .background(ChartGrid())
                .background(RoundedRectangle(cornerRadius: 6).fill(Theme.paper.opacity(0.6)))
                .clipShape(RoundedRectangle(cornerRadius: 6))
        }
    }

    private struct ChartGrid: View {
        var body: some View {
            Canvas { context, size in
                for step in 1...3 {
                    let y = size.height * CGFloat(step) / 4
                    var grid = Path()
                    grid.move(to: CGPoint(x: 0, y: y))
                    grid.addLine(to: CGPoint(x: size.width, y: y))
                    context.stroke(grid, with: .color(Theme.line.opacity(0.7)), style: StrokeStyle(lineWidth: 0.5, dash: [3, 3]))
                }
            }
        }
    }
}

/// `RingGauge` with a live arc and number.
struct LiveRing: View {
    var caption: String?
    var size: CGFloat = 120
    var lineWidth: CGFloat = 10
    /// What the number is, for VoiceOver.
    var spoken: String?
    let tint: LiveValue<Color>
    let value: LiveValue<Double>
    let label: LiveValue<String>

    var body: some View {
        ZStack {
            Circle().stroke(Theme.line, lineWidth: lineWidth)
            LiveSlot(content: .ring(lineWidth: lineWidth, tint: tint, value: value))
            VStack(spacing: 2) {
                LiveText(.numeral(size * 0.2), width: .like("100"), align: .center, label: spoken, text: label)
                if let caption {
                    Text(caption.uppercased()).font(Type.mono(9)).tracking(0.8).foregroundStyle(Theme.muted)
                }
            }
        }
        .frame(width: size, height: size)
    }
}

/// `KeyValueRow` with a live value.
struct LiveKeyValueRow: View {
    let key: String
    let value: LiveValue<String>

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 16) {
            Text(key).font(Type.text(12)).foregroundStyle(Theme.muted)
            LiveText(.text(12, weight: .medium, tabular: true), align: .trailing, label: key, text: value)
        }
        .padding(.vertical, 3)
    }
}
