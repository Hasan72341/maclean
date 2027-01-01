import AppKit
import CoreText
import SwiftUI

// The live parts of the interface (numbers, graphs, meters that change with
// every sample) are not SwiftUI views. SwiftUI lays out an empty slot for each
// one; a single Metal layer per surface then draws all of them straight from
// the monitor. A sample therefore costs one small GPU frame instead of a
// SwiftUI update, a layout pass and a few dozen re-rasterised text layers.
//
// This file is the part both renderers share: what a slot shows (`LiveContent`),
// the handful of drawing operations it is made of (`LiveOp`), and Core Text
// layout. `LiveRenderer` turns operations into a Metal frame; `LiveFallback`
// replays them in a SwiftUI `Canvas` when Metal is not in use.

// MARK: - Where the numbers come from

/// What a slot reads its value from, at the moment a frame is drawn.
@MainActor
struct LiveSource {
    let monitor: SystemMonitor
    let store: MonitorStore
    var s: MetricsSnapshot { monitor.latest }

    static var shared: LiveSource { LiveSource(monitor: .shared, store: .shared) }
}

typealias LiveValue<T> = @MainActor (LiveSource) -> T

// MARK: - Fonts

/// A font both SwiftUI (to size the slot) and Core Text (to draw into it) can build.
struct LiveFont: Hashable, Sendable {
    enum Design: Sendable { case standard, mono }
    enum Weight: Sendable { case regular, medium, semibold, bold }

    var size: CGFloat
    var weight: Weight = .regular
    var design: Design = .standard
    /// Digits all the same width, so a changing number does not shuffle sideways.
    var tabular = false

    /// Mirrors `Type.text`.
    static func text(_ size: CGFloat = 14, weight: Weight = .regular, tabular: Bool = false) -> LiveFont {
        LiveFont(size: max(Type.smallest, size) * Type.scale, weight: weight, tabular: tabular)
    }

    /// Mirrors `Type.number`: readings that change while they are looked at.
    static func number(_ size: CGFloat = 11, weight: Weight = .regular) -> LiveFont {
        text(size, weight: weight, tabular: true)
    }

    /// Mirrors `Type.mono`.
    static func mono(_ size: CGFloat = 11, weight: Weight = .regular) -> LiveFont {
        LiveFont(size: max(10.5, size) * Type.scale, weight: weight, design: .mono)
    }

    /// The big numerals of tiles and gauges (not scaled, like the originals).
    static func numeral(_ size: CGFloat) -> LiveFont {
        LiveFont(size: size, weight: .bold, tabular: true)
    }

    func scaled(by factor: CGFloat) -> LiveFont {
        var copy = self
        copy.size = size * factor
        return copy
    }

    var font: Font {
        let weight: Font.Weight = switch self.weight {
        case .regular: .regular
        case .medium: .medium
        case .semibold: .semibold
        case .bold: .bold
        }
        let font: Font = switch design {
        case .standard: Typeface.font(size, weight)
        case .mono: .system(size: size, weight: weight, design: .monospaced)
        }
        return tabular ? font.monospacedDigit() : font
    }

    var nsFont: NSFont {
        let weight: NSFont.Weight = switch self.weight {
        case .regular: .regular
        case .medium: .medium
        case .semibold: .semibold
        case .bold: .bold
        }
        var font: NSFont
        switch design {
        case .mono:
            font = .monospacedSystemFont(ofSize: size, weight: weight)
        case .standard:
            font = Typeface.nsFont(size, weight)
        }
        if tabular {
            let descriptor = font.fontDescriptor.addingAttributes([
                .featureSettings: [[
                    NSFontDescriptor.FeatureKey.typeIdentifier: kNumberSpacingType,
                    NSFontDescriptor.FeatureKey.selectorIdentifier: kMonospacedNumbersSelector,
                ]],
            ])
            font = NSFont(descriptor: descriptor, size: size) ?? font
        }
        return font
    }
}

enum LiveAlign: Sendable { case leading, center, trailing }

/// What to do with text wider than its slot.
enum LiveFit: Hashable, Sendable {
    /// Cut it with an ellipsis.
    case truncate
    /// Use a smaller size, down to this fraction, before cutting.
    case shrink(CGFloat)
}

// MARK: - Drawing operations

/// Everything a surface can draw. Rectangles are in the surface's own
/// coordinates: points, origin top left.
enum LiveOp: Sendable {
    /// One line of text, its line box centred vertically in the rectangle.
    case text(String, font: LiveFont, color: Color, in: CGRect, align: LiveAlign, fit: LiveFit)
    /// A filled rectangle with rounded corners (a radius of half the height gives a capsule).
    case fill(CGRect, radius: CGFloat, color: Color)
    /// The edge of such a rectangle, stroked inside it.
    case outline(CGRect, radius: CGFloat, lineWidth: CGFloat, color: Color)
    /// A rectangle cut to the inside of a rounded one: a stretch of a bar
    /// whose ends are round.
    case segment(CGRect, color: Color, within: CGRect, radius: CGFloat)
    /// A ring stroked clockwise from twelve o'clock for `fraction` of a turn,
    /// round ended. The circle touches the rectangle; the stroke straddles it.
    case arc(in: CGRect, lineWidth: CGFloat, fraction: Double, color: Color)
    /// A line graph. `slots` is how many values span the full width; fewer
    /// values sit against the right edge. `fillTop`/`fillBottom` are the
    /// opacities of the area under the line at the top and bottom of the rectangle.
    case plot(
        [Double], in: CGRect, slots: Int, peak: Double, color: Color,
        lineWidth: CGFloat, fillTop: Double, fillBottom: Double, cornerRadius: CGFloat
    )
}

extension LiveOp {
    /// Everything the operation can touch, for leaving out what is not in sight.
    var reach: CGRect {
        switch self {
        case .text(_, _, _, let rect, _, _): rect.insetBy(dx: 0, dy: -6)
        case .fill(let rect, _, _): rect
        case .outline(let rect, _, _, _): rect
        case .segment(let rect, _, _, _): rect
        case .arc(let rect, let lineWidth, _, _): rect.insetBy(dx: -(lineWidth / 2 + 1), dy: -(lineWidth / 2 + 1))
        case .plot(_, let rect, _, _, _, _, _, _, _): rect
        }
    }

    /// The same operation somewhere else.
    func moved(by offset: CGSize) -> LiveOp {
        func move(_ rect: CGRect) -> CGRect { rect.offsetBy(dx: offset.width, dy: offset.height) }
        switch self {
        case .text(let text, let font, let color, let rect, let align, let fit):
            return .text(text, font: font, color: color, in: move(rect), align: align, fit: fit)
        case .fill(let rect, let radius, let color):
            return .fill(move(rect), radius: radius, color: color)
        case .outline(let rect, let radius, let lineWidth, let color):
            return .outline(move(rect), radius: radius, lineWidth: lineWidth, color: color)
        case .segment(let rect, let color, let within, let radius):
            return .segment(move(rect), color: color, within: move(within), radius: radius)
        case .arc(let rect, let lineWidth, let fraction, let color):
            return .arc(in: move(rect), lineWidth: lineWidth, fraction: fraction, color: color)
        case .plot(let values, let rect, let slots, let peak, let color, let lineWidth, let fillTop, let fillBottom, let cornerRadius):
            return .plot(
                values, in: move(rect), slots: slots, peak: peak, color: color,
                lineWidth: lineWidth, fillTop: fillTop, fillBottom: fillBottom, cornerRadius: cornerRadius
            )
        }
    }
}

/// One stretch of a line made of several fonts or colours.
struct LivePiece {
    var text: String
    var font: LiveFont
    var color: Color
    /// Space left after it.
    var gap: CGFloat = 0

    init(_ text: String, _ font: LiveFont, _ color: Color, gap: CGFloat = 0) {
        self.text = text
        self.font = font
        self.color = color
        self.gap = gap
    }
}

/// Collects the operations of one frame.
@MainActor
struct LiveCanvas {
    private(set) var ops: [LiveOp] = []

    func width(of text: String, font: LiveFont) -> CGFloat {
        LiveTextLayout.shared.line(text, font: font).width
    }

    /// How wide `pieces` are one after another, gaps included but for the last.
    func width(of pieces: [LivePiece]) -> CGFloat {
        var total: CGFloat = 0
        for (index, piece) in pieces.enumerated() {
            total += width(of: piece.text, font: piece.font)
            if index < pieces.count - 1 { total += piece.gap }
        }
        return total
    }

    /// The part of `rect` in which a line of `font` sits on the same baseline
    /// as a line of `anchor` centred in `rect`: how text of two sizes is made
    /// to share a line.
    func rect(for font: LiveFont, onBaselineOf anchor: LiveFont, in rect: CGRect) -> CGRect {
        guard font != anchor else { return rect }
        let layout = LiveTextLayout.shared
        let (ascent, descent) = layout.metrics(anchor)
        let baseline = rect.midY - (ascent + descent) / 2 + ascent
        let (own, below) = layout.metrics(font)
        return CGRect(x: rect.minX, y: baseline - own, width: rect.width, height: own + below)
    }

    /// Draws `pieces` one after another from the left edge of `rect`, on the
    /// baseline of a line of `anchor` centred in it. Hands back where it stopped.
    @discardableResult
    mutating func run(_ pieces: [LivePiece], in rect: CGRect, onBaselineOf anchor: LiveFont) -> CGFloat {
        var x = rect.minX
        for piece in pieces {
            let room = rect.maxX - x
            guard room > 1 else { break }
            let width = min(room, self.width(of: piece.text, font: piece.font) + 1)
            let slot = self.rect(for: piece.font, onBaselineOf: anchor, in: CGRect(x: x, y: rect.minY, width: width, height: rect.height))
            text(piece.text, font: piece.font, color: piece.color, in: slot)
            x += width - 1 + piece.gap
        }
        return x
    }

    mutating func text(
        _ text: String, font: LiveFont, color: Color, in rect: CGRect,
        align: LiveAlign = .leading, fit: LiveFit = .truncate
    ) {
        guard !text.isEmpty, rect.width > 0 else { return }
        ops.append(.text(text, font: font, color: color, in: rect, align: align, fit: fit))
    }

    mutating func fill(_ rect: CGRect, radius: CGFloat = 0, color: Color) {
        guard rect.width > 0, rect.height > 0 else { return }
        ops.append(.fill(rect, radius: radius, color: color))
    }

    mutating func outline(_ rect: CGRect, radius: CGFloat = 0, lineWidth: CGFloat = 1, color: Color) {
        guard rect.width > 0, rect.height > 0, lineWidth > 0 else { return }
        ops.append(.outline(rect, radius: radius, lineWidth: lineWidth, color: color))
    }

    /// The part of `rect` that lies inside the rounded rectangle `within`.
    mutating func segment(_ rect: CGRect, color: Color, within: CGRect, radius: CGFloat) {
        let rect = rect.intersection(within)
        guard !rect.isNull, rect.width > 0, rect.height > 0 else { return }
        ops.append(.segment(rect, color: color, within: within, radius: radius))
    }

    mutating func arc(in rect: CGRect, lineWidth: CGFloat, fraction: Double, color: Color) {
        guard fraction > 0 else { return }
        ops.append(.arc(in: rect, lineWidth: lineWidth, fraction: min(1, fraction), color: color))
    }

    mutating func plot(
        _ values: [Double], in rect: CGRect, slots: Int, peak: Double, color: Color,
        lineWidth: CGFloat, fillTop: Double = 0, fillBottom: Double = 0, cornerRadius: CGFloat = 0
    ) {
        guard values.count > 1, rect.width > 0, rect.height > 0 else { return }
        ops.append(.plot(
            values, in: rect, slots: max(slots, values.count), peak: max(peak, 0.0001), color: color,
            lineWidth: lineWidth, fillTop: fillTop, fillBottom: fillBottom, cornerRadius: cornerRadius
        ))
    }

    /// The operations for one slot.
    static func paint(_ content: LiveContent, in rect: CGRect, from source: LiveSource = .shared) -> [LiveOp] {
        var canvas = LiveCanvas()
        content.paint(in: rect, from: source, on: &canvas)
        return canvas.ops
    }
}

// MARK: - What a slot shows

struct LiveTextSpec {
    var font: LiveFont
    var color: LiveValue<Color> = { _ in Theme.ink }
    var align: LiveAlign = .leading
    var fit: LiveFit = .truncate
    /// What the number is, for VoiceOver ("CPU", "Memory used").
    var label: String?
    var text: LiveValue<String>
}

struct LiveChartSpec {
    struct Series {
        var label: String
        var color: LiveValue<Color>
        var fill = true
        var values: LiveValue<[Double]>
    }

    var series: [Series]
    /// Top of the scale; nil scales to the largest value on show.
    var maxValue: Double?
    /// Top of the scale when it depends on the readings; goes before `maxValue`.
    var liveMax: LiveValue<Double>?
    var capacity = SystemMonitor.historyLength
    var format: @MainActor (Double) -> String = { String(format: "%.0f", $0) }

    @MainActor
    func peak(_ values: [[Double]], from source: LiveSource = .shared) -> Double {
        max(liveMax?(source) ?? maxValue ?? (values.joined().max() ?? 1) * 1.15, 0.0001)
    }
}

/// A slot drawn by its own code: for anything the ready-made kinds do not
/// cover (a row of a table, a bar with its label and value).
struct LivePainter {
    /// What the slot is, for VoiceOver; nil leaves it unspoken.
    var label: String?
    /// What it says now.
    var spoken: LiveValue<String>?
    /// Draws into the rectangle the slot was given.
    var paint: @MainActor (CGRect, LiveSource, inout LiveCanvas) -> Void
}

/// The readings along the foot of the window.
struct LiveStripSpec {
    /// "Last: …", shown only when there is room for everything.
    var last: String?
    var freedLong: String
    var freedShort: String
}

enum LiveContent {
    case text(LiveTextSpec)
    /// The small graph in a tile: scaled to its own largest value.
    case spark(tint: LiveValue<Color>, values: LiveValue<[Double]>)
    /// The row above a graph: a dot, name and latest value per series, the scale on the right.
    case legend(LiveChartSpec)
    case plot(LiveChartSpec)
    case ring(lineWidth: CGFloat, tint: LiveValue<Color>, value: LiveValue<Double>)
    /// A bar filled from the left.
    case meter(tint: LiveValue<Color>, value: LiveValue<Double>)
    case strip(LiveStripSpec)
    case draw(LivePainter)

    /// A slot drawn by `paint`.
    static func draw(
        label: String? = nil, spoken: LiveValue<String>? = nil,
        _ paint: @escaping @MainActor (CGRect, LiveSource, inout LiveCanvas) -> Void
    ) -> LiveContent {
        .draw(LivePainter(label: label, spoken: spoken, paint: paint))
    }

    @MainActor
    func paint(in rect: CGRect, from source: LiveSource, on canvas: inout LiveCanvas) {
        switch self {
        case .text(let spec):
            canvas.text(spec.text(source), font: spec.font, color: spec.color(source), in: rect, align: spec.align, fit: spec.fit)

        case .spark(let tint, let values):
            let values = values(source)
            canvas.plot(
                values, in: rect, slots: values.count, peak: values.max() ?? 1, color: tint(source),
                lineWidth: 1.2, fillTop: 0.15, fillBottom: 0.15
            )

        case .plot(let spec):
            let all = spec.series.map { Array($0.values(source).suffix(spec.capacity)) }
            let peak = spec.peak(all, from: source)
            for (series, values) in zip(spec.series, all) {
                canvas.plot(
                    values, in: rect, slots: spec.capacity, peak: peak, color: Theme.lead(series.color(source)),
                    lineWidth: 1.6, fillTop: series.fill ? 0.35 : 0, fillBottom: series.fill ? 0.02 : 0, cornerRadius: 0
                )
            }

        case .legend(let spec):
            let all = spec.series.map { $0.values(source) }
            let nameFont = LiveFont.text(11)
            let valueFont = LiveFont.number(11, weight: .semibold)
            var x = rect.minX
            for (series, values) in zip(spec.series, all) {
                canvas.fill(CGRect(x: x, y: rect.midY - 3.5, width: 7, height: 7), radius: 3.5, color: Theme.lead(series.color(source)))
                x += 12
                let name = canvas.width(of: series.label, font: nameFont)
                canvas.text(series.label, font: nameFont, color: Theme.muted, in: CGRect(x: x, y: rect.minY, width: name + 1, height: rect.height))
                x += name + 5
                let value = spec.format(values.last ?? 0)
                let width = canvas.width(of: value, font: valueFont)
                canvas.text(value, font: valueFont, color: Theme.ink, in: CGRect(x: x, y: rect.minY, width: width + 1, height: rect.height))
                x += width + 14
            }
            let scale = "max \(spec.format(spec.peak(all, from: source)))"
            let room = rect.maxX - x
            // Left out rather than cut: half a number misleads.
            if room > canvas.width(of: scale, font: .number(9)) {
                canvas.text(scale, font: .number(9), color: Theme.faint, in: CGRect(x: x, y: rect.minY, width: room, height: rect.height), align: .trailing)
            }

        case .ring(let lineWidth, let tint, let value):
            canvas.arc(in: rect, lineWidth: lineWidth, fraction: min(1, max(0, value(source))), color: tint(source))

        case .meter(let tint, let value):
            let width = max(2, rect.width * min(1, max(0, value(source))))
            canvas.fill(CGRect(x: rect.minX, y: rect.minY, width: width, height: rect.height), radius: rect.height / 2, color: tint(source))

        case .strip(let spec):
            Self.paintStrip(spec, in: rect, from: source, on: &canvas)

        case .draw(let painter):
            painter.paint(rect, source, &canvas)
        }
    }

    // MARK: Status strip

    /// One reading of the strip: a small label and its value.
    struct StripStat: Equatable {
        var label: String
        var value: String
        /// Shown in red.
        var alarm = false
    }

    /// The readings for a level of detail, 3 (everything) down to 0.
    @MainActor
    static func stripStats(_ s: MetricsSnapshot, level: Int) -> [StripStat] {
        var stats = [
            StripStat(label: "CPU", value: String(format: "%.0f%%", s.cpu.total * 100), alarm: s.cpu.total >= 0.85),
            StripStat(label: "Memory", value: level >= 2 ? "\(Format.memory(s.memory.used)) / \(Format.memory(s.memory.total))" : Format.memory(s.memory.used), alarm: s.memory.pressureLevel >= 4),
            StripStat(label: "Free", value: Format.bytes(s.disk.available), alarm: s.disk.usedFraction >= 0.85),
        ]
        if level >= 1 {
            stats.append(StripStat(label: "↓", value: Format.rate(s.network.rxPerSec)))
            stats.append(StripStat(label: "↑", value: Format.rate(s.network.txPerSec)))
        }
        if level >= 2, let battery = s.battery {
            stats.append(StripStat(label: "Battery", value: "\(battery.percent)%\(battery.isCharging ? " ⚡︎" : "")", alarm: battery.percent < 20 && !battery.onAC))
        }
        return stats
    }

    /// Drops the least important readings first as the window narrows: the
    /// first level whose content fits is the one drawn.
    @MainActor
    private static func paintStrip(_ spec: LiveStripSpec, in rect: CGRect, from source: LiveSource, on canvas: inout LiveCanvas) {
        let labelFont = LiveFont.number(9, weight: .semibold)
        let valueFont = LiveFont.number(10)
        let lastFont = LiveFont.number(9)
        for level in stride(from: 3, through: 0, by: -1) {
            let stats = stripStats(source.s, level: level)
            let widths = stats.map { (canvas.width(of: $0.label, font: labelFont), canvas.width(of: $0.value, font: valueFont)) }
            let freed = level >= 1 ? spec.freedLong : spec.freedShort
            let freedWidth = canvas.width(of: freed, font: labelFont)
            let last = level >= 3 ? spec.last : nil
            // A long activity title is cut short rather than pushing a reading out.
            let lastWidth = last.map { min(canvas.width(of: $0, font: lastFont), 280) } ?? 0
            let left = widths.reduce(0) { $0 + $1.0 + 5 + $1.1 } + 18 * CGFloat(max(0, stats.count - 1))
            let right = freedWidth + (last == nil ? 0 : lastWidth + 18)
            guard left + 18 + 12 + right <= rect.width || level == 0 else { continue }

            var x = rect.minX
            for (stat, width) in zip(stats, widths) {
                canvas.text(stat.label, font: labelFont, color: Theme.faint, in: CGRect(x: x, y: rect.minY, width: width.0 + 1, height: rect.height))
                x += width.0 + 5
                canvas.text(stat.value, font: valueFont, color: stat.alarm ? Theme.danger : Theme.ink, in: CGRect(x: x, y: rect.minY, width: width.1 + 1, height: rect.height))
                x += width.1 + 18
            }
            canvas.text(freed, font: labelFont, color: Theme.success, in: CGRect(x: rect.maxX - freedWidth - 1, y: rect.minY, width: freedWidth + 1, height: rect.height), align: .trailing)
            if let last {
                let end = rect.maxX - freedWidth - 18
                canvas.text(last, font: lastFont, color: Theme.faint, in: CGRect(x: end - lastWidth - 1, y: rect.minY, width: lastWidth + 1, height: rect.height), align: .trailing)
            }
            return
        }
    }
}

// MARK: - Text layout

/// Core Text line layout, cached: most strings on screen are the same from one
/// sample to the next, and the rest repeat ("12%").
@MainActor
final class LiveTextLayout {
    static let shared = LiveTextLayout()

    struct Run {
        let font: CTFont
        var glyphs: [CGGlyph]
        /// Glyph origins relative to the start of the line, on its baseline.
        var positions: [CGPoint]
    }

    struct Line {
        var width: CGFloat = 0
        /// Metrics of the font asked for (not of any fallback font a glyph came from).
        var ascent: CGFloat = 0
        var descent: CGFloat = 0
        var runs: [Run] = []
    }

    private struct Key: Hashable {
        var text: String
        var font: LiveFont
        /// Half points; 0 for "as wide as it likes".
        var width: Int
        var fit: LiveFit
    }

    private var fonts: [LiveFont: CTFont] = [:]
    private var lines: [Key: Line] = [:]

    func ctFont(_ font: LiveFont) -> CTFont {
        if let cached = fonts[font] { return cached }
        let made = font.nsFont as CTFont
        if fonts.count > 64 { fonts.removeAll() }
        fonts[font] = made
        return made
    }

    /// How far a line of `font` reaches above and below its baseline.
    func metrics(_ font: LiveFont) -> (ascent: CGFloat, descent: CGFloat) {
        let ct = ctFont(font)
        return (CTFontGetAscent(ct), CTFontGetDescent(ct))
    }

    /// The whole string on one line, however wide.
    func line(_ text: String, font: LiveFont) -> Line {
        let key = Key(text: text, font: font, width: 0, fit: .truncate)
        if let cached = lines[key] { return cached }
        let line = make(text, font: font, width: nil)
        remember(line, for: key)
        return line
    }

    /// The string made to fit `width`.
    func line(_ text: String, font: LiveFont, width: CGFloat, fit: LiveFit) -> Line {
        let full = line(text, font: font)
        guard full.width > width + 0.25 else { return full }
        let key = Key(text: text, font: font, width: Int((width * 2).rounded(.down)), fit: fit)
        if let cached = lines[key] { return cached }
        var result: Line
        if case .shrink(let least) = fit, least < 1 {
            // Steps of a twentieth, so a growing number does not need a new
            // font (and new glyph bitmaps) for every pixel it gains.
            let wanted = max(least, width / full.width)
            let factor = max(least, (wanted * 20).rounded(.down) / 20)
            let smaller = font.scaled(by: factor)
            result = line(text, font: smaller)
            if result.width > width + 0.25 { result = make(text, font: smaller, width: width) }
        } else {
            result = make(text, font: font, width: width)
        }
        remember(result, for: key)
        return result
    }

    private func remember(_ line: Line, for key: Key) {
        if lines.count > 800 { lines.removeAll(keepingCapacity: true) }
        lines[key] = line
    }

    private func make(_ text: String, font: LiveFont, width: CGFloat?) -> Line {
        let ct = ctFont(font)
        let attributes: [NSAttributedString.Key: Any] = [.font: ct]
        var line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attributes))
        if let width, CTLineGetTypographicBounds(line, nil, nil, nil) > Double(width) {
            let ellipsis = CTLineCreateWithAttributedString(NSAttributedString(string: "…", attributes: attributes))
            line = CTLineCreateTruncatedLine(line, Double(max(0, width)), .end, ellipsis) ?? line
        }
        var result = Line(
            width: CGFloat(CTLineGetTypographicBounds(line, nil, nil, nil)),
            ascent: CTFontGetAscent(ct),
            descent: CTFontGetDescent(ct)
        )
        for run in (CTLineGetGlyphRuns(line) as? [CTRun]) ?? [] {
            let count = CTRunGetGlyphCount(run)
            guard count > 0 else { continue }
            let attributes = CTRunGetAttributes(run) as NSDictionary
            // Core Text substitutes another font for characters the asked-for one lacks (arrows, symbols).
            let runFont = attributes[kCTFontAttributeName as String].map { $0 as! CTFont } ?? ct
            var glyphs = [CGGlyph](repeating: 0, count: count)
            var positions = [CGPoint](repeating: .zero, count: count)
            CTRunGetGlyphs(run, CFRange(location: 0, length: count), &glyphs)
            CTRunGetPositions(run, CFRange(location: 0, length: count), &positions)
            result.runs.append(Run(font: runFont, glyphs: glyphs, positions: positions))
        }
        return result
    }
}
