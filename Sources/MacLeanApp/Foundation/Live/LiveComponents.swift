import Combine
import SwiftUI

// The live counterparts of `StatTile`, `LiveChart`, `RingGauge`, `BarRow`,
// `StackedBar` and `KeyValueRow`. SwiftUI draws the frame, label and icon;
// the number, graph, bar or ring is a slot filled in by the enclosing
// `LiveSurface` (every screen is one).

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
        var onAC = false
        /// The battery reports its design and full-charge capacities.
        var batteryHasCapacity = false
        var batteryHasTemperature = false
        /// The battery reports how much of its design capacity it still holds.
        var batteryHasHealth = false
        /// 0 up to a fifth full, 1 up to half, 2 above: the icons it is shown with.
        var batteryBand = 2
        var memoryTotal: Int64 = 0
        var diskTotal: Int64 = 0
        /// The network interfaces with traffic, in the order they are reported.
        var interfaces: [String] = []
        /// 0 healthy, 1 fair, 2 poor: the bands the health score is coloured by.
        var healthLevel = 0

        init() {}

        init(_ s: MetricsSnapshot) {
            hasBattery = s.battery != nil
            charging = s.battery?.isCharging ?? false
            batteryLow = (s.battery?.percent ?? 100) < 20
            onAC = s.battery?.onAC ?? false
            batteryHasCapacity = s.battery?.designCapacity != nil && s.battery?.maxCapacity != nil
            batteryHasTemperature = s.battery?.temperatureC != nil
            batteryHasHealth = s.battery?.healthFraction != nil
            batteryBand = s.battery.map { $0.percent > 50 ? 2 : ($0.percent > 20 ? 1 : 0) } ?? 2
            memoryTotal = s.memory.total
            diskTotal = s.disk.total
            interfaces = s.network.interfaces.map(\.name)
            healthLevel = s.healthScore >= 80 ? 0 : (s.healthScore >= 55 ? 1 : 2)
            diskLevel = s.disk.usedFraction >= 0.85 ? 2 : (s.disk.usedFraction >= 0.6 ? 1 : 0)
            thermal = s.thermalState
            thermalTitle = s.thermalTitle
            pressureLevel = s.memory.pressureLevel
            pressureTitle = s.memory.pressureTitle
            coreCount = s.cpu.cores.count
        }

        var diskTint: Color { [Theme.success, Theme.warning, Theme.danger][min(2, max(0, diskLevel))] }
        var healthTint: Color { [Theme.success, Theme.warning, Theme.danger][min(2, max(0, healthLevel))] }
        var pressureTint: Color { pressureLevel >= 4 ? Theme.danger : (pressureLevel >= 2 ? Theme.warning : Theme.success) }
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
    /// The colour of the icon, and of the number and graph unless `liveTint` says otherwise.
    var tint: Color = Theme.ink
    /// The colour of the number and graph when it depends on the reading.
    var liveTint: LiveValue<Color>?
    var unit: String?
    let value: LiveValue<String>
    var detail: LiveValue<String>?
    var history: LiveValue<[Double]>?

    private static let numeral = LiveFont.numeral(24)

    var body: some View {
        let color: LiveValue<Color> = liveTint ?? { [tint] _ in tint }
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
            if let unit {
                // The unit follows the number wherever it ends, on its baseline.
                Text("0").font(Self.numeral.font).lineLimit(1).hidden()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .overlay {
                        LiveSlot(content: .draw(label: label, spoken: { [value] in "\(value($0)) \(unit)" }) { [value] rect, source, canvas in
                            canvas.run([
                                LivePiece(value(source), Self.numeral, color(source), gap: 4),
                                LivePiece(unit, .text(11), Theme.muted),
                            ], in: rect, onBaselineOf: Self.numeral)
                        })
                    }
            } else {
                LiveText(Self.numeral, color: color, fit: .shrink(0.6), label: label, text: value)
            }
            if let detail {
                LiveText(.text(11), color: { _ in Theme.faint }, text: detail)
            }
            if let history {
                // Always there, so the tile does not grow when its second sample arrives.
                LiveSlot(content: .spark(tint: { source in
                    let tint = color(source)
                    return tint == Theme.ink ? Theme.accent : tint
                }, values: history))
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
    /// A string as wide as the label gets.
    var sample = "100"
    let tint: LiveValue<Color>
    let value: LiveValue<Double>
    let label: LiveValue<String>

    var body: some View {
        ZStack {
            Circle().stroke(Theme.line, lineWidth: lineWidth)
            LiveSlot(content: .ring(lineWidth: lineWidth, tint: tint, value: value))
            VStack(spacing: 2) {
                LiveText(.numeral(size * 0.2), width: .like(sample), align: .center, fit: .shrink(0.6), label: spoken, text: label)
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

/// A line as tall as text in these fonts, drawn by `paint`: the frame most
/// live rows are built on.
struct LiveLine: View {
    var fonts: [LiveFont]
    var label: String?
    var spoken: LiveValue<String>?
    let paint: @MainActor (CGRect, LiveSource, inout LiveCanvas) -> Void

    var body: some View {
        ZStack {
            ForEach(Array(fonts.enumerated()), id: \.offset) { font in
                Text("0").font(font.element.font).lineLimit(1)
            }
        }
        .hidden()
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay { LiveSlot(content: .draw(label: label, spoken: spoken, paint)) }
    }
}

/// `BarRow` with a live label, value and bar.
struct LiveBarRow: View {
    var label: LiveValue<String>
    var valueText: LiveValue<String>
    /// How full the bar is, 0 to 1.
    var fraction: LiveValue<Double>
    var tint: LiveValue<Color> = { _ in Theme.accent }

    init(
        label: @escaping LiveValue<String>, tint: @escaping LiveValue<Color> = { _ in Theme.accent },
        valueText: @escaping LiveValue<String>, fraction: @escaping LiveValue<Double>
    ) {
        self.label = label
        self.valueText = valueText
        self.fraction = fraction
        self.tint = tint
    }

    init(
        _ label: String, tint: @escaping LiveValue<Color> = { _ in Theme.accent },
        valueText: @escaping LiveValue<String>, fraction: @escaping LiveValue<Double>
    ) {
        self.init(label: { _ in label }, tint: tint, valueText: valueText, fraction: fraction)
    }

    private static let labelFont = LiveFont.text(12)
    private static let valueFont = LiveFont.mono(11)

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            LiveLine(
                fonts: [Self.labelFont, Self.valueFont],
                label: "Bar", spoken: { [label, valueText] in "\(label($0)): \(valueText($0))" }
            ) { [label, valueText] rect, source, canvas in
                let value = valueText(source)
                let width = min(rect.width, canvas.width(of: value, font: Self.valueFont) + 1)
                canvas.text(value, font: Self.valueFont, color: Theme.muted, in: CGRect(x: rect.maxX - width, y: rect.minY, width: width, height: rect.height), align: .trailing)
                canvas.text(label(source), font: Self.labelFont, color: Theme.ink, in: CGRect(x: rect.minX, y: rect.minY, width: rect.width - width - 8, height: rect.height))
            }
            Capsule().fill(Theme.line.opacity(0.6))
                .frame(height: 6)
                .overlay { LiveSlot(content: .meter(tint: tint, value: fraction)) }
        }
    }
}

/// `StackedBar` with live stretches and legend.
struct LiveStackedBar: View {
    struct Segment {
        var label: String
        var color: LiveValue<Color>
        var value: LiveValue<Double>
        var text: LiveValue<String>

        init(_ label: String, color: @escaping LiveValue<Color>, value: @escaping LiveValue<Double>, text: @escaping LiveValue<String>) {
            self.label = label
            self.color = color
            self.value = value
            self.text = text
        }

        init(_ label: String, color: Color, value: @escaping LiveValue<Double>, text: @escaping LiveValue<String>) {
            self.init(label, color: { _ in color }, value: value, text: text)
        }
    }

    let segments: [Segment]
    /// What the whole bar stands for; nil for the sum of the stretches.
    var total: LiveValue<Double>?

    private static let labelFont = LiveFont.text(11)
    private static let valueFont = LiveFont.mono(11, weight: .semibold)

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            RoundedRectangle(cornerRadius: 4).fill(Theme.line.opacity(0.5))
                .frame(height: 14)
                .overlay {
                    LiveSlot(content: .draw { [segments, total] rect, source, canvas in
                        Self.paint(segments, total: total, in: rect, from: source, on: &canvas)
                    })
                }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), alignment: .leading)], alignment: .leading, spacing: 6) {
                ForEach(Array(segments.enumerated()), id: \.offset) { item in
                    let segment = item.element
                    LiveLine(fonts: [Self.labelFont, Self.valueFont], label: segment.label, spoken: segment.text) { rect, source, canvas in
                        canvas.fill(CGRect(x: rect.minX, y: rect.midY - 4.5, width: 9, height: 9), radius: 2, color: segment.color(source))
                        let inner = CGRect(x: rect.minX + 15, y: rect.minY, width: rect.width - 15, height: rect.height)
                        let name = min(inner.width, canvas.width(of: segment.label, font: Self.labelFont) + 1)
                        canvas.text(segment.label, font: Self.labelFont, color: Theme.muted, in: CGRect(x: inner.minX, y: inner.minY, width: name, height: inner.height))
                        canvas.text(segment.text(source), font: Self.valueFont, color: Theme.ink, in: CGRect(x: inner.minX + name + 5, y: inner.minY, width: inner.width - name - 5, height: inner.height))
                    }
                }
            }
        }
    }

    /// The stretches side by side, a point apart, cut to the bar's round ends.
    @MainActor
    static func paint(_ segments: [Segment], total: LiveValue<Double>?, in rect: CGRect, from source: LiveSource, on canvas: inout LiveCanvas) {
        let values = segments.map { max(0, $0.value(source)) }
        let sum = max(total?(source) ?? values.reduce(0, +), 0.0001)
        var x = rect.minX
        for (segment, value) in zip(segments, values) {
            let width = rect.width * CGFloat(value / sum)
            canvas.segment(CGRect(x: x, y: rect.minY, width: width, height: rect.height), color: segment.color(source), within: rect, radius: 4)
            x += width + 1
        }
    }
}

/// The line under a graph: the latest, average, least and greatest of what it shows.
struct LiveStatsLine: View {
    let values: LiveValue<[Double]>
    let format: @MainActor (Double) -> String

    private static let labelFont = LiveFont.mono(9, weight: .semibold)
    private static let valueFont = LiveFont.mono(11, weight: .semibold)

    @MainActor
    static func stats(_ values: [Double]) -> [(label: String, value: Double)] {
        [
            ("NOW", values.last ?? 0),
            ("AVG", values.isEmpty ? 0 : values.reduce(0, +) / Double(values.count)),
            ("MIN", values.min() ?? 0),
            ("PEAK", values.max() ?? 0),
        ]
    }

    var body: some View {
        LiveLine(
            fonts: [Self.labelFont, Self.valueFont, .mono(9)],
            label: "Statistics",
            spoken: { [values, format] source in
                Self.stats(values(source)).map { "\($0.label.lowercased()) \(format($0.value))" }.joined(separator: ", ")
            }
        ) { [values, format] rect, source, canvas in
            let values = values(source)
            var x = rect.minX
            for stat in Self.stats(values) {
                let label = canvas.width(of: stat.label, font: Self.labelFont)
                let text = format(stat.value)
                let value = canvas.width(of: text, font: Self.valueFont)
                guard x + label + 5 + value <= rect.maxX else { break }
                canvas.text(stat.label, font: Self.labelFont, color: Theme.faint, in: CGRect(x: x, y: rect.minY, width: label + 1, height: rect.height))
                x += label + 5
                canvas.text(text, font: Self.valueFont, color: Theme.ink, in: CGRect(x: x, y: rect.minY, width: value + 1, height: rect.height))
                x += value + 18
            }
            let count = "\(values.count) samples"
            if rect.maxX - x > canvas.width(of: count, font: .mono(9)) {
                canvas.text(count, font: .mono(9), color: Theme.faint, in: CGRect(x: x, y: rect.minY, width: rect.maxX - x, height: rect.height), align: .trailing)
            }
        }
    }
}

/// `SectionHeader` with a live note on the right.
struct LiveSectionHeader: View {
    let title: String
    /// A string as wide as the note gets.
    var sample = "of 0,000 processes"
    let detail: LiveValue<String>

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title.uppercased())
                .font(Type.label)
                .tracking(1.2)
                .foregroundStyle(Theme.muted)
            Spacer()
            LiveText(.mono(10), color: { _ in Theme.faint }, width: .like(sample), align: .trailing, text: detail)
        }
        .padding(.top, 4)
    }
}

extension View {
    /// The note at the top right of a `Card`, live.
    func liveCardNote(like sample: String, _ text: @escaping LiveValue<String>) -> some View {
        overlay(alignment: .topTrailing) {
            LiveText(.mono(10), color: { _ in Theme.faint }, width: .like(sample), align: .trailing, text: text)
                .padding(16)
        }
    }
}
