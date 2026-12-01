import MacLeanCore
import SwiftUI

// MARK: - Screen scaffold (header with back + breadcrumbs)

/// Standard screen frame. Shows a back button and breadcrumb trail whenever
/// the screen sits above its section root.
struct ScreenScaffold<Actions: View, Content: View>: View {
    let title: String
    var subtitle: String? = nil
    /// A subtitle that changes with the samples, drawn as a live slot. Set
    /// with `liveSubtitle(_:)`: as a parameter it would take the place of
    /// `actions` wherever that is written as a trailing closure.
    private var liveSubtitle: LiveValue<String>? = nil
    var scrolls: Bool = true
    var liveContent: Bool = true
    var systemPane: SystemPane? = nil
    @ViewBuilder var actions: () -> Actions
    @ViewBuilder var content: () -> Content
    @EnvironmentObject private var nav: Navigator
    @Environment(\.isCompactWidth) private var compact
    @Environment(\.animateScreenHeader) private var animateHeader

    private var hPad: CGFloat { compact ? 16 : 28 }

    init(
        _ title: String,
        subtitle: String? = nil,
        scrolls: Bool = true,
        liveContent: Bool = true,
        systemPane: SystemPane? = nil,
        @ViewBuilder actions: @escaping () -> Actions = { EmptyView() },
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.title = title
        self.subtitle = subtitle
        self.scrolls = scrolls
        self.liveContent = liveContent
        self.systemPane = systemPane
        self.actions = actions
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if animateHeader {
                renderedHeader
                    .modifier(ScreenEntrance(rises: nav.canGoUp))
                    .clipped()
            } else {
                renderedHeader
            }
            Hairline()
            if scrolls && !liveContent {
                ScrollView { scrollContent }
            } else if scrolls {
                // The whole screen is one live surface: a live slot anywhere
                // in `content` is drawn by it (see `LiveSurface`).
                GeometryReader { viewport in
                    ScrollView {
                        LiveSurface(viewportHeight: viewport.size.height) { scrollContent }
                    }
                    .coordinateSpace(name: LiveSurfaceViewport.name)
                }
            } else {
                LiveSurface {
                    VStack(alignment: .leading, spacing: 16) { content() }
                        .padding(.horizontal, hPad)
                        .padding(.vertical, compact ? 12 : 18)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                }
            }
        }
        .background(Theme.paper)
    }

    @ViewBuilder
    private var renderedHeader: some View {
        if liveSubtitle == nil {
            header
        } else {
            LiveSurface { header }
        }
    }

    private var scrollContent: some View {
        VStack(alignment: .leading, spacing: compact ? 14 : 20) { content() }
            .padding(.horizontal, hPad)
            .padding(.vertical, compact ? 14 : 22)
            .frame(maxWidth: .infinity, alignment: .topLeading)
    }

    /// The same screen with a subtitle that follows the samples.
    func liveSubtitle(_ text: LiveValue<String>?) -> ScreenScaffold {
        var copy = self
        copy.liveSubtitle = text
        return copy
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                // Back is where the window was before, which may be another
                // section; the trail beside it goes up within this one. Both
                // buttons keep their place, faint when there is nowhere to go.
                HStack(spacing: 4) {
                    historyButton(forward: false, to: nav.backTarget)
                    historyButton(forward: true, to: nav.forwardTarget)
                }
                .fixedSize()
                if nav.canGoUp {
                    breadcrumbs
                } else {
                    Text(nav.section.title.uppercased())
                        .font(Type.label)
                        .tracking(1.1)
                        .foregroundStyle(Theme.faint)
                        .padding(.leading, 6)
                }
                Spacer()
                if let pane = systemPane ?? SystemPane.forRoute(nav.path.last, section: nav.section) {
                    SystemSettingsLink(pane: pane)
                }
            }
            // Title and actions side by side; actions move under the title when narrow.
            ViewThatFits(in: .horizontal) {
                HStack(alignment: .bottom, spacing: 16) {
                    titleBlock
                    Spacer(minLength: 12)
                    HStack(spacing: 8) { actions() }.fixedSize()
                }
                VStack(alignment: .leading, spacing: 10) {
                    titleBlock
                    ScrollView(.horizontal) {
                        HStack(spacing: 8) { actions() }.fixedSize()
                    }
                    .scrollIndicators(.never)
                }
            }
        }
        .padding(.horizontal, hPad)
        .padding(.top, compact ? 30 : 34)
        .padding(.bottom, compact ? 10 : 14)
    }

    private var titleBlock: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(Type.display(compact ? 23 : 28))
                .foregroundStyle(Theme.ink)
                .lineLimit(1)
                .minimumScaleFactor(0.75)
            if let subtitle {
                Text(subtitle)
                    .font(Type.text(12))
                    .foregroundStyle(Theme.muted)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let liveSubtitle {
                LiveText(.text(12), color: { _ in Theme.muted }, label: title, text: liveSubtitle)
            }
        }
    }

    private func historyButton(forward: Bool, to target: Navigator.Location?) -> some View {
        HistoryButton(forward: forward, target: target)
    }

    /// The screens above this one, each a way up to it; the title below is
    /// the last link of the chain.
    private var breadcrumbs: some View {
        HStack(spacing: 1) {
            Crumb(text: nav.section.title, icon: nav.section.icon) { nav.pop(toIndex: -1) }
            ForEach(Array(nav.path.dropLast().enumerated()), id: \.offset) { item in
                crumbSeparator
                Crumb(text: item.element.title) { nav.pop(toIndex: item.offset) }
            }
            crumbSeparator
        }
        .padding(.leading, 4)
    }

    private var crumbSeparator: some View {
        Image(systemName: "chevron.right").font(.system(size: 8, weight: .semibold)).foregroundStyle(Theme.faint)
    }
}

/// Back or Forward. Gains colour and leans its arrow on hover so the pair
/// reads as pressable, and stays quiet when there is nowhere to go.
private struct HistoryButton: View {
    let forward: Bool
    let target: Navigator.Location?
    @EnvironmentObject private var nav: Navigator
    @State private var hovering = false

    private var enabled: Bool { target != nil }
    private var name: String { forward ? "Forward" : "Back" }
    private var key: String { forward ? "⌘]" : "⌘[" }

    var body: some View {
        Button {
            if forward { nav.forward() } else { nav.back() }
        } label: {
            HStack(spacing: 4) {
                Image(systemName: forward ? "chevron.right" : "chevron.left")
                    .font(.system(size: 11, weight: .bold))
                    .offset(x: hovering && enabled ? (forward ? 1.5 : -1.5) : 0)
                if !forward { Text("Back").font(Type.text(12, weight: .medium)) }
            }
            .foregroundStyle(enabled ? Theme.accent : Theme.faint)
            .padding(.horizontal, forward ? 8 : 9)
            .padding(.vertical, 4)
            .frame(maxHeight: .infinity)
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .fill(enabled ? Theme.accent.opacity(hovering ? 0.17 : 0.1) : Theme.line.opacity(0.35))
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .onHover { hovering = $0 && enabled }
        .animation(.easeOut(duration: 0.14), value: hovering)
        .help(target.map { "\(name) to \($0.title) (\(key))" } ?? "\(name) (\(key))")
        .accessibilityLabel(target.map { "\(name) to \($0.title)" } ?? name)
    }
}

/// One link in the trail above a screen's title.
private struct Crumb: View {
    let text: String
    var icon: String? = nil
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 5) {
                if let icon {
                    Image(systemName: icon).font(.system(size: 10, weight: .medium))
                }
                Text(text).font(Type.text(12, weight: .medium)).lineLimit(1)
            }
            .foregroundStyle(hovering ? Theme.ink : Theme.muted)
            .padding(.horizontal, 7)
            .padding(.vertical, 4)
            .background(RoundedRectangle(cornerRadius: 6).fill(hovering ? Theme.line.opacity(0.6) : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help("Up to \(text)")
    }
}

// MARK: - Containers

struct Card<Content: View>: View {
    var title: String? = nil
    var trailing: String? = nil
    var padding: CGFloat = 16
    @ViewBuilder var content: () -> Content

    init(_ title: String? = nil, trailing: String? = nil, padding: CGFloat = 16, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.trailing = trailing
        self.padding = padding
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if title != nil || trailing != nil {
                HStack {
                    if let title {
                        Text(title.uppercased())
                            .font(Type.label)
                            .tracking(1.1)
                            .foregroundStyle(Theme.muted)
                    }
                    Spacer()
                    if let trailing {
                        Text(trailing)
                            .font(Type.mono(10))
                            .foregroundStyle(Theme.faint)
                    }
                }
            }
            content()
        }
        .padding(padding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.canvas))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.line, lineWidth: 1))
    }
}

struct SectionHeader: View {
    let title: String
    var detail: String? = nil

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(title.uppercased())
                .font(Type.label)
                .tracking(1.2)
                .foregroundStyle(Theme.muted)
            Spacer()
            if let detail {
                Text(detail).font(Type.mono(10)).foregroundStyle(Theme.faint)
            }
        }
        .padding(.top, 4)
    }
}

/// Responsive grid of equal-width tiles.
struct TileGrid<Content: View>: View {
    var minWidth: CGFloat = 170
    @ViewBuilder var content: () -> Content

    init(minWidth: CGFloat = 170, @ViewBuilder content: @escaping () -> Content) {
        self.minWidth = minWidth
        self.content = content
    }

    var body: some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: min(minWidth * Type.scale, 260)), spacing: 12)], alignment: .leading, spacing: 12) {
            content()
        }
    }
}

// MARK: - Numbers

/// A labelled number, with an optional line of detail and a small graph.
///
/// The number changes without an animation. It used to roll, which on a live
/// screen meant a third of every second spent animating every tile at the
/// display's full frame rate: most of what such a screen cost.
struct StatTile: View {
    let label: String
    let value: String
    var unit: String? = nil
    var detail: String? = nil
    var tint: Color = Theme.ink
    var history: [Double]? = nil
    var icon: String? = nil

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
            HStack(alignment: .firstTextBaseline, spacing: 4) {
                Text(value)
                    .font(.system(size: 24, weight: .semibold, design: .rounded))
                    .foregroundStyle(tint)
                    .monospacedDigit()
                    .lineLimit(1)
                    .minimumScaleFactor(0.6)
                if let unit {
                    Text(unit).font(Type.text(11)).foregroundStyle(Theme.muted)
                }
            }
            if let detail {
                Text(detail).font(Type.text(11)).foregroundStyle(Theme.faint).lineLimit(1)
            }
            if let history, history.count > 1 {
                Sparkline(values: history, tint: tint == Theme.ink ? Theme.accent : tint)
                    .frame(height: 24)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.canvas))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.line, lineWidth: 1))
    }
}

struct KeyValueRow: View {
    let key: String
    let value: String
    var mono: Bool = false

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Text(key).font(Type.text(12)).foregroundStyle(Theme.muted)
            Spacer(minLength: 16)
            Text(value)
                .font(mono ? Type.mono(11) : Type.text(12, weight: .medium))
                .foregroundStyle(Theme.ink)
                .multilineTextAlignment(.trailing)
                .textSelection(.enabled)
                .monospacedDigit()
        }
        .padding(.vertical, 3)
    }
}

// MARK: - Charts

/// Real-time area/line chart. Values are plotted left (old) to right (new)
/// inside a fixed `capacity` window so the graph scrolls as samples arrive.
struct LiveChart: View {
    struct Series {
        var values: [Double]
        var color: Color
        var label: String
        var fill: Bool = true
    }

    let series: [Series]
    var maxValue: Double? = nil
    var capacity: Int = SystemMonitor.historyLength
    var format: (Double) -> String = { String(format: "%.0f", $0) }
    var height: CGFloat = 140

    var body: some View {
        let peak = max(maxValue ?? (series.flatMap(\.values).max() ?? 1) * 1.15, 0.0001)
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 14) {
                ForEach(Array(series.enumerated()), id: \.offset) { item in
                    HStack(spacing: 5) {
                        Circle().fill(item.element.color).frame(width: 7, height: 7)
                        Text(item.element.label).font(Type.text(11)).foregroundStyle(Theme.muted)
                        Text(format(item.element.values.last ?? 0))
                            .font(Type.mono(11, weight: .semibold))
                            .foregroundStyle(Theme.ink)
                            .monospacedDigit()
                    }
                }
                Spacer()
                Text("max \(format(peak))").font(Type.mono(9)).foregroundStyle(Theme.faint)
            }
            Canvas { context, size in
                // Grid
                for step in 1...3 {
                    let y = size.height * CGFloat(step) / 4
                    var grid = Path()
                    grid.move(to: CGPoint(x: 0, y: y))
                    grid.addLine(to: CGPoint(x: size.width, y: y))
                    context.stroke(grid, with: .color(Theme.line.opacity(0.7)), style: StrokeStyle(lineWidth: 0.5, dash: [3, 3]))
                }
                let stepX = size.width / CGFloat(max(1, capacity - 1))
                for entry in series {
                    let values = Array(entry.values.suffix(capacity))
                    guard values.count > 1 else { continue }
                    let offset = CGFloat(capacity - values.count) * stepX
                    var line = Path()
                    for (index, value) in values.enumerated() {
                        let x = offset + CGFloat(index) * stepX
                        let y = size.height - CGFloat(min(1, max(0, value / peak))) * size.height
                        if index == 0 { line.move(to: CGPoint(x: x, y: y)) } else { line.addLine(to: CGPoint(x: x, y: y)) }
                    }
                    if entry.fill {
                        var area = line
                        area.addLine(to: CGPoint(x: size.width, y: size.height))
                        area.addLine(to: CGPoint(x: offset, y: size.height))
                        area.closeSubpath()
                        context.fill(area, with: .linearGradient(
                            Gradient(colors: [entry.color.opacity(0.35), entry.color.opacity(0.02)]),
                            startPoint: .zero, endPoint: CGPoint(x: 0, y: size.height)
                        ))
                    }
                    context.stroke(line, with: .color(entry.color), style: StrokeStyle(lineWidth: 1.6, lineJoin: .round))
                }
            }
            .frame(height: height)
            .background(RoundedRectangle(cornerRadius: 6).fill(Theme.paper.opacity(0.6)))
            .clipShape(RoundedRectangle(cornerRadius: 6))
        }
    }
}

struct Sparkline: View {
    let values: [Double]
    var tint: Color = Theme.accent
    var maxValue: Double? = nil

    var body: some View {
        Canvas { context, size in
            guard values.count > 1 else { return }
            let peak = max(maxValue ?? (values.max() ?? 1), 0.0001)
            let stepX = size.width / CGFloat(values.count - 1)
            var path = Path()
            for (index, value) in values.enumerated() {
                let point = CGPoint(x: CGFloat(index) * stepX, y: size.height - CGFloat(min(1, value / peak)) * size.height)
                if index == 0 { path.move(to: point) } else { path.addLine(to: point) }
            }
            var area = path
            area.addLine(to: CGPoint(x: size.width, y: size.height))
            area.addLine(to: CGPoint(x: 0, y: size.height))
            area.closeSubpath()
            context.fill(area, with: .color(tint.opacity(0.15)))
            context.stroke(path, with: .color(tint), lineWidth: 1.2)
        }
    }
}

struct RingGauge: View {
    let value: Double
    var label: String
    var caption: String? = nil
    var tint: Color = Theme.accent
    var size: CGFloat = 120
    var lineWidth: CGFloat = 10

    var body: some View {
        ZStack {
            Circle().stroke(Theme.line, lineWidth: lineWidth)
            Circle()
                .trim(from: 0, to: min(1, max(0, value)))
                .stroke(tint, style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))
                .rotationEffect(.degrees(-90))
            VStack(spacing: 2) {
                Text(label)
                    .font(.system(size: size * 0.2, weight: .semibold, design: .rounded))
                    .foregroundStyle(Theme.ink)
                    .monospacedDigit()
                if let caption {
                    Text(caption.uppercased()).font(Type.mono(9)).tracking(0.8).foregroundStyle(Theme.muted)
                }
            }
        }
        .frame(width: size, height: size)
    }
}

/// Horizontal bar for proportional values with label and number.
struct BarRow: View {
    let label: String
    let value: Double
    let total: Double
    var valueText: String
    var tint: Color = Theme.accent
    /// Path of an app (or any file) whose Finder icon leads the row.
    var iconPath: String? = nil
    var action: (() -> Void)? = nil

    var body: some View {
        let bar = VStack(alignment: .leading, spacing: 5) {
            HStack {
                Text(label).font(Type.text(12)).foregroundStyle(Theme.ink).lineLimit(1)
                Spacer()
                Text(valueText).font(Type.mono(11)).foregroundStyle(Theme.muted).monospacedDigit()
                if action != nil {
                    Image(systemName: "chevron.right").font(.system(size: 9, weight: .semibold)).foregroundStyle(Theme.faint)
                }
            }
            GeometryReader { proxy in
                ZStack(alignment: .leading) {
                    Capsule().fill(Theme.line.opacity(0.6))
                    Capsule().fill(tint).frame(width: max(2, proxy.size.width * CGFloat(total > 0 ? min(1, value / total) : 0)))
                }
            }
            .frame(height: 6)
        }
        let content = HStack(spacing: 10) {
            if let iconPath { AppsIcon(path: iconPath, size: 26) }
            bar
        }
        .contentShape(Rectangle())
        if let action {
            Button(action: action) { content }.buttonStyle(.plain)
        } else {
            content
        }
    }
}

/// Single stacked bar with legend, e.g. memory composition.
struct StackedBar: View {
    struct Segment: Identifiable {
        var label: String
        var value: Double
        var color: Color
        var text: String
        var id: String { label }
    }

    let segments: [Segment]
    var total: Double? = nil

    var body: some View {
        let sum = max(total ?? segments.reduce(0) { $0 + $1.value }, 0.0001)
        VStack(alignment: .leading, spacing: 10) {
            GeometryReader { proxy in
                HStack(spacing: 1) {
                    ForEach(segments) { segment in
                        Rectangle().fill(segment.color)
                            .frame(width: max(0, proxy.size.width * CGFloat(segment.value / sum)))
                    }
                    Spacer(minLength: 0)
                }
            }
            .frame(height: 14)
            .background(Theme.line.opacity(0.5))
            .clipShape(RoundedRectangle(cornerRadius: 4))
            FlowLegend(segments: segments)
        }
        .animation(.easeOut(duration: 0.4), value: segments.map(\.value))
    }

    private struct FlowLegend: View {
        let segments: [Segment]
        var body: some View {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), alignment: .leading)], alignment: .leading, spacing: 6) {
                ForEach(segments) { segment in
                    HStack(spacing: 6) {
                        RoundedRectangle(cornerRadius: 2).fill(segment.color).frame(width: 9, height: 9)
                        Text(segment.label).font(Type.text(11)).foregroundStyle(Theme.muted)
                        Text(segment.text).font(Type.mono(11, weight: .semibold)).foregroundStyle(Theme.ink)
                    }
                }
            }
        }
    }
}

// MARK: - Rows

/// Tappable row that pushes a route (or runs an action).
struct NavRow: View {
    let icon: String
    let title: String
    var subtitle: String? = nil
    /// A second line that changes with every sample, drawn by the enclosing `LiveSurface`.
    var liveSubtitle: LiveValue<String>? = nil
    var value: String? = nil
    /// A value that changes with every sample, drawn the same way.
    var liveValue: LiveValue<String>? = nil
    /// A string as wide as the live value gets.
    var liveSample = "00.00"
    var tint: Color = Theme.accent
    var route: Route? = nil
    var action: (() -> Void)? = nil
    @EnvironmentObject private var nav: Navigator
    @State private var hovering = false

    var body: some View {
        Button {
            if let route { nav.push(route) } else { action?() }
        } label: {
            HStack(spacing: 12) {
                Image(systemName: icon)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(tint)
                    .frame(width: 32, height: 32)
                    .background(RoundedRectangle(cornerRadius: 8).fill(tint.opacity(0.12)))
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(Type.text(13, weight: .medium)).foregroundStyle(Theme.ink).lineLimit(1)
                    if let subtitle {
                        Text(subtitle).font(Type.text(11)).foregroundStyle(Theme.muted).lineLimit(1)
                    }
                    if let liveSubtitle {
                        LiveText(.text(11), color: { _ in Theme.muted }, text: liveSubtitle)
                    }
                }
                Spacer(minLength: 8)
                if let value {
                    Text(value).font(Type.mono(12, weight: .semibold)).foregroundStyle(Theme.ink).monospacedDigit()
                }
                if let liveValue {
                    LiveText(.mono(12, weight: .semibold), width: .like(liveSample), align: .trailing, label: title, text: liveValue)
                }
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold)).foregroundStyle(Theme.faint)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(RoundedRectangle(cornerRadius: 9).fill(hovering ? Theme.line.opacity(0.45) : Theme.canvas))
            .overlay(RoundedRectangle(cornerRadius: 9).stroke(Theme.line, lineWidth: 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
    }
}

/// Checkbox row for selectable engine items.
struct CheckRow: View {
    @Binding var isOn: Bool
    let title: String
    var subtitle: String? = nil
    var value: String? = nil
    var badge: String? = nil
    var badgeTint: Color = Theme.warning
    /// False for a path the engine refuses: the row shows a lock and a click
    /// changes nothing.
    var selectable = true
    var tracksHover = true
    var onOpen: (() -> Void)? = nil
    var onReveal: (() -> Void)? = nil
    @State private var hovering = false

    var body: some View {
        if tracksHover {
            row
                .onHover { hovering = $0 }
                .animation(.easeOut(duration: 0.12), value: hovering)
                .help(selectable ? (isOn ? "Click to deselect" : "Click to select") : "Protected location")
        } else {
            row
        }
    }

    private var row: some View {
        HStack(spacing: 10) {
            // The row is the selection target, so clicking anywhere on it
            // reacts at once instead of waiting for a double-click to fail.
            Button {
                if selectable { isOn.toggle() } else { onOpen?() }
            } label: {
                HStack(spacing: 10) {
                    checkbox
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(title).font(Type.text(12, weight: .medium)).foregroundStyle(Theme.ink).lineLimit(1).truncationMode(.middle)
                            if let badge { RiskBadge(text: badge, tint: badgeTint) }
                        }
                        if let subtitle {
                            Text(subtitle).font(Type.mono(10)).foregroundStyle(Theme.muted).lineLimit(1).truncationMode(.middle)
                        }
                    }
                    Spacer(minLength: 8)
                    if let value {
                        Text(value).font(Type.mono(11, weight: .semibold)).foregroundStyle(Theme.ink).monospacedDigit()
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .simultaneousGesture(TapGesture(count: 2).onEnded { onOpen?() })
            if let onReveal, hovering || !tracksHover {
                Button(action: onReveal) { Image(systemName: "magnifyingglass") }
                    .buttonStyle(.plain).foregroundStyle(Theme.muted).help("Reveal in Finder")
            }
            if let onOpen {
                Button(action: onOpen) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .frame(width: 24, height: 26)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain).foregroundStyle(Theme.faint).help("Details")
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(RoundedRectangle(cornerRadius: 7).fill(background))
        .overlay(alignment: .leading) {
            if isOn && selectable {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(Theme.accent)
                    .frame(width: 2.5, height: 18)
                    .padding(.leading, 2)
            }
        }
        .contentShape(Rectangle())
        .accessibilityAddTraits(isOn ? .isSelected : [])
        .accessibilityAction(named: Text(selectable ? (isOn ? "Deselect" : "Select") : "Open")) {
            if selectable { isOn.toggle() } else { onOpen?() }
        }
    }

    private var checkbox: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 4)
                .fill(isOn && selectable ? Theme.accent : Color.clear)
            RoundedRectangle(cornerRadius: 4)
                .strokeBorder(isOn && selectable ? Theme.accent : (hovering && selectable ? Theme.muted : Theme.lineStrong), lineWidth: 1.4)
            if !selectable {
                Image(systemName: "lock.fill").font(.system(size: 7, weight: .bold)).foregroundStyle(Theme.muted)
            } else if isOn {
                Image(systemName: "checkmark").font(.system(size: 9, weight: .heavy)).foregroundStyle(Theme.paper)
            }
        }
        .frame(width: 17, height: 17)
        .frame(width: 24, height: 28)
        .contentShape(Rectangle())
    }

    private var background: Color {
        if isOn && selectable { return Theme.accent.opacity(hovering ? 0.16 : 0.12) }
        if hovering { return Theme.line.opacity(0.4) }
        return .clear
    }
}

struct RiskBadge: View {
    let text: String
    var tint: Color = Theme.warning

    var body: some View {
        Text(text.uppercased())
            .font(Type.mono(8, weight: .bold))
            .tracking(0.6)
            .foregroundStyle(tint)
            .padding(.horizontal, 5)
            .padding(.vertical, 2)
            .background(RoundedRectangle(cornerRadius: 3).fill(tint.opacity(0.13)))
    }
}

// MARK: - Selection toolbar + destructive confirm

/// Inline selection header. While anything is selected it also drives the
/// floating `SelectionDock` at the bottom of the window, so the action stays
/// in reach however far the list is scrolled.
struct SelectionBar: View {
    let selectedCount: Int
    let totalCount: Int
    let selectedBytes: Int64
    var actionTitle: String = "Remove Selected"
    var confirmMessage: String? = nil
    var busy: Bool = false
    var onSelectAll: () -> Void
    var onSelectNone: () -> Void
    var action: () -> Void
    @State private var confirming = false
    @State private var id = UUID()
    @ObservedObject private var dock = SelectionDock.shared
    @ObservedObject private var settings = SettingsStore.shared

    private var entry: SelectionDock.Entry {
        SelectionDock.Entry(
            id: id,
            selected: selectedCount,
            total: totalCount,
            bytes: selectedBytes,
            title: actionTitle,
            message: confirmMessage ?? "\(settings.removal.sentence) Each path is re-validated by the engine before removal.",
            busy: busy
        )
    }

    var body: some View {
        // Wide windows: one row. Narrow windows: the action drops to a second row.
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                selectAll
                summary
                Spacer(minLength: 8)
                actionButton
            }
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 12) { selectAll; summary }
                HStack { Spacer(); actionButton }
            }
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.canvas).shadow(color: .black.opacity(0.08), radius: 8, y: -1))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.line))
        .accessibilityElement(children: .contain)
        .background(
            GeometryReader { geo in
                let frame = geo.frame(in: .named(SelectionDock.space))
                Color.clear
                    .onAppear { dock.place(id, frame: frame) }
                    .onChange(of: frame) { dock.place(id, frame: $0) }
            }
        )
        .confirmationDialog(actionTitle + "?", isPresented: $confirming) {
            Button("\(actionTitle) (\(Format.count(selectedCount))\(selectedBytes > 0 ? ", " + Format.bytes(selectedBytes) : ""))", role: .destructive, action: action)
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(entry.message)
        }
        .onAppear { dock.update(entry) }
        .onDisappear { dock.remove(id) }
        .onChange(of: entry) { dock.update($0) }
        .onChange(of: dock.command) { command in
            // Commands are handled here so the latest `action` closure (and
            // the latest selection it captures) is the one that runs.
            guard let command, command.target == id else { return }
            switch command.kind {
            case .run: if selectedCount > 0, !busy { action() }
            case .selectAll: onSelectAll()
            case .selectNone: onSelectNone()
            }
        }
    }
}

extension SelectionBar {
    fileprivate var selectAll: some View {
        SelectAllToggle(selected: selectedCount, total: totalCount, disabled: busy,
                        onSelectAll: onSelectAll, onSelectNone: onSelectNone)
    }

    fileprivate var summary: some View {
        VStack(alignment: .leading, spacing: 1) {
            Text(selectedCount == 0 ? "Nothing selected" : "\(Format.count(selectedCount)) of \(Format.count(totalCount)) selected")
                .font(Type.text(12, weight: .medium)).foregroundStyle(selectedCount == 0 ? Theme.muted : Theme.ink)
                .lineLimit(1)
            if selectedCount == 0 {
                Text("Click a row to select it")
                    .font(Type.text(10)).foregroundStyle(Theme.faint)
                    .lineLimit(1)
            } else if selectedBytes > 0 {
                Text(Format.bytes(selectedBytes))
                    .font(Type.mono(11, weight: .semibold)).foregroundStyle(Theme.accent).monospacedDigit()
            }
        }
        .fixedSize()
    }

    fileprivate var actionButton: some View {
        HStack(spacing: 8) {
            if busy { ProgressView().controlSize(.small) }
            Button(selectedCount > 0 ? "\(actionTitle) · \(Format.count(selectedCount))" : actionTitle) { confirming = true }
                .buttonStyle(EditorialButtonStyle(kind: .primary))
                .disabled(selectedCount == 0 || busy)
                .fixedSize()
        }
    }
}

/// A clearly visible tri-state "Select all" control: a bordered chip with a
/// checkbox that shows none / some / all, the count, and toggles everything.
struct SelectAllToggle: View {
    let selected: Int
    let total: Int
    var disabled = false
    var compact = false
    var onSelectAll: () -> Void
    var onSelectNone: () -> Void
    @State private var hovering = false

    private var all: Bool { total > 0 && selected >= total }
    private var some: Bool { selected > 0 && !all }

    var body: some View {
        Button {
            all ? onSelectNone() : onSelectAll()
        } label: {
            HStack(spacing: 7) {
                ZStack {
                    RoundedRectangle(cornerRadius: 4)
                        .fill(selected > 0 ? Theme.accent : Color.clear)
                    RoundedRectangle(cornerRadius: 4)
                        .stroke(selected > 0 ? Theme.accent : Theme.muted, lineWidth: 1.5)
                    if selected > 0 {
                        Image(systemName: all ? "checkmark" : "minus")
                            .font(.system(size: 10, weight: .heavy))
                            .foregroundStyle(Color.white)
                    }
                }
                .frame(width: 16, height: 16)
                Text(all ? "Deselect all" : "Select all")
                    .font(Type.text(12, weight: .semibold))
                    .foregroundStyle(Theme.ink)
                if !compact {
                    Text(Format.count(total))
                        .font(Type.mono(10, weight: .bold))
                        .foregroundStyle(selected > 0 ? Theme.accent : Theme.muted)
                        .padding(.horizontal, 5).padding(.vertical, 1)
                        .background(Capsule().fill((selected > 0 ? Theme.accent : Theme.muted).opacity(0.14)))
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 7).fill(selected > 0 || hovering ? Theme.accent.opacity(0.10) : Theme.paper))
            .overlay(RoundedRectangle(cornerRadius: 7).stroke(selected > 0 ? Theme.accent.opacity(0.7) : Theme.line, lineWidth: 1))
            .contentShape(RoundedRectangle(cornerRadius: 7))
            .fixedSize()
        }
        .buttonStyle(.plain)
        .disabled(disabled || total == 0)
        .opacity(disabled || total == 0 ? 0.5 : 1)
        .onHover { hovering = $0 }
        .keyboardShortcut(compact ? nil : KeyboardShortcut("a", modifiers: [.command, .shift]))
        .help(all ? "Deselect all \(total) items (⇧⌘A)" : (some ? "Select the remaining \(total - selected) items (⇧⌘A)" : "Select all \(total) items (⇧⌘A)"))
        .accessibilityLabel(all ? "Deselect all" : "Select all \(total) items")
        .accessibilityValue(all ? "all selected" : (some ? "\(selected) selected" : "none selected"))
    }
}

/// Floating action dock shared by every selectable list.
@MainActor
final class SelectionDock: ObservableObject {
    static let shared = SelectionDock()

    struct Entry: Equatable {
        let id: UUID
        var selected: Int
        var total: Int
        var bytes: Int64
        var title: String
        var message: String
        var busy: Bool
    }

    struct Command: Equatable {
        enum Kind: Equatable { case run, selectAll, selectNone }
        let target: UUID
        let kind: Kind
        let nonce = UUID()
    }

    @Published private(set) var entries: [UUID: Entry] = [:]
    @Published private(set) var focus: UUID?
    @Published private(set) var command: Command?
    /// Selection bars whose own row is in view: the dock stays out of the way
    /// of those, so the same controls never show twice.
    @Published private(set) var onScreen: Set<UUID> = []
    /// Height of the content area, in the `SelectionDock.space` coordinates.
    var contentHeight: CGFloat = 0 {
        didSet { if contentHeight != oldValue { frames.forEach { place($0.key, frame: $0.value) } } }
    }
    private var frames: [UUID: CGRect] = [:]

    static let space = "maclean.content"

    /// The entry the dock shows: the most recently changed list with a
    /// selection, while its own bar is scrolled out of view.
    var active: Entry? {
        guard let focus, !onScreen.contains(focus), let entry = entries[focus], entry.selected > 0 || entry.busy else { return nil }
        return entry
    }

    /// Records where a bar is; publishes only when it enters or leaves view.
    func place(_ id: UUID, frame: CGRect) {
        frames[id] = frame
        // The dock floats about 70 points above the bottom edge.
        let visible = contentHeight > 0 && frame.minY < contentHeight - 20 && frame.maxY > 0
        if visible != onScreen.contains(id) {
            if visible { onScreen.insert(id) } else { onScreen.remove(id) }
        }
    }

    func update(_ entry: Entry) {
        let old = entries[entry.id]
        guard old != entry else { return }
        entries[entry.id] = entry
        if entry.selected > 0 || entry.busy {
            if old == nil || old?.selected != entry.selected || focus == nil { focus = entry.id }
        } else if focus == entry.id {
            focus = entries.values.first { $0.selected > 0 }?.id
        }
    }

    func send(_ kind: Command.Kind) {
        guard let focus else { return }
        command = Command(target: focus, kind: kind)
    }

    func remove(_ id: UUID) {
        entries[id] = nil
        frames[id] = nil
        onScreen.remove(id)
        if focus == id { focus = entries.values.first { $0.selected > 0 }?.id }
    }
}

struct SelectionDockView: View {
    @ObservedObject private var dock = SelectionDock.shared
    @State private var confirming = false

    var body: some View {
        ZStack {
            if let entry = dock.active {
                HStack(spacing: 12) {
                    ZStack {
                        Circle().fill(Theme.accent)
                        Text(Format.count(entry.selected))
                            .font(Type.mono(entry.selected > 999 ? 9 : 11, weight: .bold))
                            .foregroundStyle(Color.white)
                            .minimumScaleFactor(0.6)
                    }
                    .frame(width: 30, height: 30)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("\(Format.count(entry.selected)) of \(Format.count(entry.total)) selected")
                            .font(Type.text(12, weight: .semibold)).foregroundStyle(Theme.ink)
                        if entry.bytes > 0 {
                            Text(Format.bytes(entry.bytes)).font(Type.mono(11, weight: .semibold)).foregroundStyle(Theme.accent).monospacedDigit()
                        }
                    }
                    Rectangle().fill(Theme.line).frame(width: 1, height: 26)
                    SelectAllToggle(selected: entry.selected, total: entry.total, disabled: entry.busy, compact: true,
                                    onSelectAll: { dock.send(.selectAll) }, onSelectNone: { dock.send(.selectNone) })
                    Button("Clear") { dock.send(.selectNone) }
                        .buttonStyle(EditorialButtonStyle(kind: .secondary))
                        .disabled(entry.busy)
                        .fixedSize()
                    if entry.busy {
                        ProgressView().controlSize(.small)
                        Text("Working…").font(Type.text(11)).foregroundStyle(Theme.muted)
                    }
                    Button {
                        confirming = true
                    } label: {
                        Label(entry.title, systemImage: SelectionDockView.icon(for: entry.title))
                    }
                    .buttonStyle(EditorialButtonStyle(kind: .primary))
                    .keyboardShortcut(.delete, modifiers: .command)
                    .disabled(entry.busy || entry.selected == 0)
                    .help("\(entry.title) (⌘⌫)")
                }
                .padding(.leading, 10)
                .padding(.trailing, 12)
                .padding(.vertical, 9)
                .background(
                    RoundedRectangle(cornerRadius: 14)
                        .fill(Theme.canvas)
                        .shadow(color: .black.opacity(0.28), radius: 18, y: 6)
                )
                .overlay(RoundedRectangle(cornerRadius: 14).stroke(Theme.accent.opacity(0.55), lineWidth: 1))
                .confirmationDialog(entry.title + "?", isPresented: $confirming) {
                    Button("\(entry.title) (\(Format.count(entry.selected))\(entry.bytes > 0 ? ", " + Format.bytes(entry.bytes) : ""))", role: .destructive) {
                        dock.send(.run)
                    }
                    Button("Cancel", role: .cancel) {}
                } message: {
                    Text(entry.message)
                }
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.spring(response: 0.32, dampingFraction: 0.86), value: dock.active?.id)
        .animation(.easeOut(duration: 0.15), value: dock.active?.selected)
        .padding(.bottom, 14)
    }

    static func icon(for title: String) -> String {
        let t = title.lowercased()
        if t.contains("uninstall") { return "xmark.bin" }
        if t.contains("quit") { return "xmark.octagon" }
        if t.contains("quarantine") { return "shield.lefthalf.filled" }
        if t.contains("reset") { return "arrow.counterclockwise" }
        if t.contains("forget") || t.contains("history") { return "eye.slash" }
        if t.contains("thin") { return "scissors" }
        if t.contains("clean") { return "archivebox" }
        if t.contains("permanent") { return "trash.slash" }
        return "trash"
    }
}

/// Button that asks for confirmation before running a destructive action.
struct ConfirmButton: View {
    let title: String
    var message: String
    var kind: EditorialButtonStyle.Kind = .primary
    var disabled: Bool = false
    let action: () -> Void
    @State private var confirming = false

    var body: some View {
        Button(title) { confirming = true }
            .buttonStyle(EditorialButtonStyle(kind: kind))
            .disabled(disabled)
            .confirmationDialog(title + "?", isPresented: $confirming) {
                Button(title, role: .destructive, action: action)
                Button("Cancel", role: .cancel) {}
            } message: {
                Text(message)
            }
    }
}

// MARK: - States

struct SearchField: View {
    @Binding var text: String
    var prompt: String = "Filter"
    @FocusState private var focused: Bool
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(focused ? Theme.accent : Theme.faint)
            TextField(prompt, text: $text)
                .textFieldStyle(.plain)
                .font(Type.text(12))
                .focused($focused)
            if !text.isEmpty {
                Button { text = "" } label: { Image(systemName: "xmark.circle.fill") }
                    .buttonStyle(.plain)
                    .foregroundStyle(hovering ? Theme.muted : Theme.faint)
                    .help("Clear")
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .frame(maxWidth: 260)
        .background(RoundedRectangle(cornerRadius: 7).fill(Theme.canvas))
        .overlay(
            RoundedRectangle(cornerRadius: 7)
                .stroke(focused ? Theme.accent.opacity(0.55) : (hovering ? Theme.lineStrong : Theme.line))
        )
        .onHover { hovering = $0 }
        .animation(.easeOut(duration: 0.14), value: focused)
        .animation(.easeOut(duration: 0.14), value: hovering)
    }
}

struct LoadingPanel: View {
    let text: String
    var detail: String? = nil

    var body: some View {
        HStack(spacing: 14) {
            ProgressView().controlSize(.regular)
            VStack(alignment: .leading, spacing: 3) {
                Text(text).font(Type.text(13, weight: .medium)).foregroundStyle(Theme.ink)
                if let detail { Text(detail).font(Type.text(11)).foregroundStyle(Theme.muted) }
            }
            Spacer()
        }
        .padding(18)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.canvas))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.line))
    }
}

struct EmptyPanel: View {
    let icon: String
    let title: String
    var message: String? = nil
    var actionTitle: String? = nil
    var action: (() -> Void)? = nil

    var body: some View {
        VStack(spacing: 10) {
            Image(systemName: icon).font(.system(size: 28, weight: .light)).foregroundStyle(Theme.faint)
            Text(title).font(Type.text(14, weight: .semibold)).foregroundStyle(Theme.ink)
            if let message {
                Text(message).font(Type.text(12)).foregroundStyle(Theme.muted).multilineTextAlignment(.center).frame(maxWidth: 420)
            }
            if let actionTitle, let action {
                Button(actionTitle, action: action).buttonStyle(EditorialButtonStyle(kind: .primary)).padding(.top, 4)
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 36)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.canvas))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.line))
    }
}

struct ErrorPanel: View {
    let message: String
    var solution: String? = nil
    var details: String? = nil
    var solutionTitle: String? = nil
    var solutionAction: (() -> Void)? = nil
    var retry: (() -> Void)? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(Theme.danger)
                VStack(alignment: .leading, spacing: 5) {
                    Text(message).font(Type.text(12)).foregroundStyle(Theme.ink).textSelection(.enabled)
                    if let solution, !solution.isEmpty {
                        Label(solution, systemImage: "lightbulb.fill")
                            .font(Type.text(11))
                            .foregroundStyle(Theme.warning)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
                if let solutionAction, let solutionTitle {
                    Button(solutionTitle, action: solutionAction)
                        .buttonStyle(EditorialButtonStyle(kind: .secondary))
                }
                if let retry { Button("Retry", action: retry) }
            }
            if let details, !details.isEmpty {
                DisclosureGroup("Technical details") {
                    ScrollView {
                        Text(details)
                            .font(Type.mono(10))
                            .foregroundStyle(Theme.muted)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 180)
                }
                .font(Type.text(11))
            }
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 10).fill(Theme.danger.opacity(0.08)))
        .overlay(RoundedRectangle(cornerRadius: 10).stroke(Theme.danger.opacity(0.35)))
    }
}

/// One or two lines on what an action breaks or cannot take back, where
/// the action is chosen.
struct DangerNote: View {
    let text: String
    var detail: String? = nil

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 11))
                .foregroundStyle(Theme.danger)
            VStack(alignment: .leading, spacing: 2) {
                Text(text).font(Type.text(12, weight: .semibold)).foregroundStyle(Theme.danger)
                if let detail {
                    Text(detail).font(Type.text(11)).foregroundStyle(Theme.ink)
                }
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .background(RoundedRectangle(cornerRadius: 8).fill(Theme.danger.opacity(0.08)))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(Theme.danger.opacity(0.35)))
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Warning: \(text)\(detail.map { " " + $0 } ?? "")")
    }
}

/// Lists failures returned by a removal.
struct FailureList: View {
    let failures: [(path: String, reason: String)]

    var body: some View {
        if !failures.isEmpty {
            Card("Not removed", trailing: "\(failures.count)") {
                ForEach(Array(failures.prefix(50).enumerated()), id: \.offset) { item in
                    VStack(alignment: .leading, spacing: 2) {
                        Text(Format.abbreviated(item.element.path)).font(Type.mono(10)).foregroundStyle(Theme.ink).lineLimit(1).truncationMode(.middle)
                        Text(item.element.reason).font(Type.text(11)).foregroundStyle(Theme.danger)
                    }
                }
            }
        }
    }
}

/// Header line with "scanned x ago" and a refresh button.
struct RefreshLine: View {
    let state: LoadState
    var showsError: Bool = true
    /// Holds the button while something else (a clean) is changing what a
    /// rescan would read.
    var disabled: Bool = false
    let action: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            switch state {
            case .loading(let text):
                ProgressView().controlSize(.small)
                Text(text).font(Type.text(11)).foregroundStyle(Theme.muted)
            case .loaded(let date):
                Image(systemName: "clock").font(.system(size: 10)).foregroundStyle(Theme.faint)
                Text("Updated \(Format.relative(date))").font(Type.text(11)).foregroundStyle(Theme.muted)
            case .failed(let message):
                Image(systemName: "exclamationmark.triangle").foregroundStyle(Theme.danger)
                Text(showsError ? message : "Could not refresh")
                    .font(Type.text(11))
                    .foregroundStyle(Theme.danger)
                    .lineLimit(showsError ? 2 : 1)
            case .idle:
                Text("Not scanned yet").font(Type.text(11)).foregroundStyle(Theme.muted)
            }
            Button(state.loadedAt == nil ? "Scan" : "Rescan", action: action)
                .disabled(state.isLoading || disabled)
        }
    }
}

// MARK: - Removal mode

/// One dim line saying how removals are done, where a screen once had a
/// switch of its own. Settings → General is the only place to change it; the
/// line opens it.
struct RemovalModeNote: View {
    @ObservedObject private var settings = SettingsStore.shared

    var body: some View {
        Button {
            Navigator.shared.go(.settings, .settings(.general))
        } label: {
            HStack(spacing: 4) {
                Text(settings.removal.settingNote)
                Image(systemName: "arrow.up.forward").font(.system(size: 9, weight: .semibold))
            }
            .font(Type.text(11))
            .foregroundStyle(Theme.muted)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Open Settings → General")
        .accessibilityHint("Opens Settings, General")
    }
}
