import AppKit
import Combine
import Metal
import QuartzCore
import SwiftUI

// MARK: - Which renderer

/// Whether the live parts are drawn with Metal or by the SwiftUI fallback.
///
/// The fallback is the default: it draws inside the app's window, so it cannot
/// paint over other apps or flicker with the Metal layer's commits. Metal is
/// opt-in for measuring (`defaults write xyz.nyora.maclean maclean.liveRenderer
/// metal` or `MACLEAN_LIVE=metal`). VoiceOver still forces the fallback.
@MainActor
final class LiveRendering: ObservableObject {
    static let shared = LiveRendering()

    @Published private(set) var usesMetal = false

    /// Pins the choice, for tests and the measuring harness.
    var forced: Bool? {
        didSet { refresh() }
    }

    private var voiceOverWatch: NSKeyValueObservation?

    private init() {
        voiceOverWatch = NSWorkspace.shared.observe(\.isVoiceOverEnabled) { _, _ in
            Task { @MainActor in LiveRendering.shared.refresh() }
        }
        refresh()
    }

    static var preference: String? {
        ProcessInfo.processInfo.environment["MACLEAN_LIVE"] ?? UserDefaults.standard.string(forKey: "maclean.liveRenderer")
    }

    func refresh() {
        let wantsMetal = forced ?? (Self.preference == "metal" && !NSWorkspace.shared.isVoiceOverEnabled)
        let next = wantsMetal && (LiveRenderer.shared?.failed == false)
        if next != usesMetal { usesMetal = next }
    }
}

// MARK: - Slots

/// A slot and what it shows, as reported up the view tree.
struct LiveItem {
    var bounds: Anchor<CGRect>
    var content: LiveContent
}

struct LiveItemsKey: PreferenceKey {
    static var defaultValue: [LiveItem] { [] }
    static func reduce(value: inout [LiveItem], nextValue: () -> [LiveItem]) {
        value.append(contentsOf: nextValue())
    }
}

/// A slot placed in its surface.
struct LivePlaced {
    var rect: CGRect
    var content: LiveContent
}

enum LiveSurfaceViewport {
    static let name = "maclean.liveViewport"
}

/// A region whose live slots are drawn together by one layer laid over it:
/// a Metal layer, or SwiftUI when Metal is not in use. SwiftUI lays out and
/// draws everything that does not change with a sample (cards, labels, icons,
/// buttons) exactly as before.
///
/// Every `ScreenScaffold` is one, so a slot anywhere on a screen is drawn; a
/// region outside a screen (the sidebar, the status strip) declares its own.
/// A region without slots costs nothing.
struct LiveSurface<Content: View>: View {
    @ObservedObject private var mode = LiveRendering.shared
    var viewportHeight: CGFloat? = nil
    @ViewBuilder var content: () -> Content

    var body: some View {
        content()
            .overlayPreferenceValue(LiveItemsKey.self) { items in
                if !items.isEmpty {
                    GeometryReader { proxy in
                        let placed = items.map { LivePlaced(rect: proxy[$0.bounds], content: $0.content) }
                        if mode.usesMetal {
                            LiveSurfaceHost(items: placed).accessibilityHidden(true)
                        } else {
                            let visible = viewportHeight.map { height in
                                let y = proxy.frame(in: .named(LiveSurfaceViewport.name)).minY
                                return CGRect(x: 0, y: -y, width: proxy.size.width, height: height)
                                    .insetBy(dx: -12, dy: -80)
                            }
                            let bands = LiveBand.split(placed, visible: visible)
                            LiveFallback(items: placed, bands: bands)
                        }
                    }
                    .allowsHitTesting(false)
                }
            }
            // A slot belongs to the nearest surface around it, and to no other.
            .transformPreference(LiveItemsKey.self) { $0.removeAll() }
    }
}

/// An empty area that the enclosing `LiveSurface` draws `content` into. It
/// takes whatever space it is given; size it like any other view. Outside a
/// `LiveSurface` it shows nothing.
struct LiveSlot: View {
    let content: LiveContent

    var body: some View {
        Color.clear.anchorPreference(key: LiveItemsKey.self, value: .bounds) { [LiveItem(bounds: $0, content: content)] }
    }
}

/// A line of live text. An invisible stand-in in the same font gives it the
/// height and baseline of ordinary text, so it lines up with its neighbours.
struct LiveText: View {
    enum Width {
        /// As wide as the space offered.
        case fill
        case fixed(CGFloat)
        /// As wide as this string would be: for a value of known shape.
        case like(String)
    }

    var spec: LiveTextSpec
    var width: Width = .fill

    init(
        _ font: LiveFont, color: @escaping LiveValue<Color> = { _ in Theme.ink }, width: Width = .fill,
        align: LiveAlign = .leading, fit: LiveFit = .truncate, label: String? = nil,
        text: @escaping LiveValue<String>
    ) {
        self.spec = LiveTextSpec(font: font, color: color, align: align, fit: fit, label: label, text: text)
        self.width = width
    }

    var body: some View {
        sized.overlay { LiveSlot(content: .text(spec)) }
    }

    @ViewBuilder
    private var sized: some View {
        let alignment: Alignment = switch spec.align {
        case .leading: .leading
        case .center: .center
        case .trailing: .trailing
        }
        switch width {
        case .fill:
            stand("0").frame(maxWidth: .infinity, alignment: alignment)
        case .fixed(let width):
            stand("0").frame(width: width, alignment: alignment)
        case .like(let sample):
            stand(sample)
        }
    }

    private func stand(_ sample: String) -> some View {
        Text(sample).font(spec.font.font).lineLimit(1).fixedSize().hidden()
    }
}

// MARK: - SwiftUI fallback

/// Draws a surface's slots with SwiftUI: the same operations replayed in
/// `Canvas`es, re-evaluated whenever the Metal layer would have drawn a frame.
/// A screen can be far longer than a canvas may be, so the slots are grouped
/// into bands down the surface, one canvas each, and a band exists only where
/// there are slots. A labelled slot also gets an invisible element that
/// VoiceOver can read.
private struct LiveFallback: View {
    let items: [LivePlaced]
    let bands: [LiveBand]
    @ObservedObject private var hub = LiveHub.shared

    /// Room around a band for what reaches past its slots (a ring's stroke, a descender).
    private static let bleed: CGFloat = 8

    var body: some View {
        // Painted here rather than inside the `ForEach`: the bands are the same
        // from one sample to the next, and SwiftUI then keeps the old picture.
        let source = LiveSource.shared
        let painted = bands.map { Self.paint($0, from: source) }
        let spoken = items.enumerated().compactMap { index, item in
            Self.spoken(item.content, from: source).map { Spoken(id: index, rect: item.rect, label: $0.label, value: $0.value) }
        }
        ZStack(alignment: .topLeading) {
            ForEach(painted) { band in
                Canvas { context, _ in
                    for op in band.ops { Self.draw(op, in: &context) }
                }
                .frame(width: band.frame.width, height: band.frame.height)
                .offset(x: band.frame.minX, y: band.frame.minY)
                .accessibilityHidden(true)
            }
            ForEach(spoken) { item in
                Color.clear
                    .frame(width: max(1, item.rect.width), height: max(1, item.rect.height))
                    .offset(x: item.rect.minX, y: item.rect.minY)
                    .accessibilityElement()
                    .accessibilityLabel(item.label)
                    .accessibilityValue(item.value)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }

    /// A band and what it shows now.
    private struct Painted: Identifiable {
        var id: LiveBand.ID
        var frame: CGRect
        var ops: [LiveOp]
    }

    /// A slot as VoiceOver reads it now.
    private struct Spoken: Identifiable {
        var id: Int
        var rect: CGRect
        var label: String
        var value: String
    }

    private static func paint(_ band: LiveBand, from source: LiveSource) -> Painted {
        let frame = band.frame.insetBy(dx: -bleed, dy: -bleed)
        let ops = band.items.flatMap {
            LiveCanvas.paint($0.content, in: $0.rect.offsetBy(dx: -frame.minX, dy: -frame.minY), from: source)
        }
        return Painted(id: band.id, frame: frame, ops: ops)
    }

    /// What VoiceOver says for a slot, if it has a name.
    private static func spoken(_ content: LiveContent, from source: LiveSource) -> (label: String, value: String)? {
        switch content {
        case .text(let spec):
            return spec.label.map { ($0, spec.text(source)) }
        case .draw(let painter):
            return painter.label.map { ($0, painter.spoken?(source) ?? "") }
        default:
            return nil
        }
    }

    private static func draw(_ op: LiveOp, in context: inout GraphicsContext) {
        switch op {
        case .fill(let rect, let radius, let color):
            context.fill(Path(roundedRect: rect, cornerRadius: radius), with: .color(color))

        case .outline(let rect, let radius, let lineWidth, let color):
            let inner = rect.insetBy(dx: lineWidth / 2, dy: lineWidth / 2)
            context.stroke(Path(roundedRect: inner, cornerRadius: max(0, radius - lineWidth / 2)), with: .color(color), lineWidth: lineWidth)

        case .segment(let rect, let color, let within, let radius):
            var clipped = context
            clipped.clip(to: Path(roundedRect: within, cornerRadius: radius))
            clipped.fill(Path(rect), with: .color(color))

        case .arc(let rect, let lineWidth, let fraction, let color):
            var path = Path()
            path.addArc(
                center: CGPoint(x: rect.midX, y: rect.midY), radius: min(rect.width, rect.height) / 2,
                startAngle: .degrees(-90), endAngle: .degrees(-90 + 360 * fraction), clockwise: false
            )
            context.stroke(path, with: .color(color), style: StrokeStyle(lineWidth: lineWidth, lineCap: .round))

        case .text(let text, let font, let color, let rect, let align, let fit):
            var resolved = context.resolve(Text(text).font(font.font).foregroundColor(color))
            var size = resolved.measure(in: CGSize(width: 10_000, height: 1_000))
            if case .shrink(let least) = fit, size.width > rect.width {
                let factor = max(least, rect.width / size.width)
                resolved = context.resolve(Text(text).font(font.scaled(by: factor).font).foregroundColor(color))
                size = resolved.measure(in: CGSize(width: 10_000, height: 1_000))
            }
            var clipped = context
            clipped.clip(to: Path(rect.insetBy(dx: 0, dy: -4)))
            switch align {
            case .leading: clipped.draw(resolved, at: CGPoint(x: rect.minX, y: rect.midY), anchor: .leading)
            case .center: clipped.draw(resolved, at: CGPoint(x: rect.midX, y: rect.midY), anchor: .center)
            case .trailing: clipped.draw(resolved, at: CGPoint(x: rect.maxX, y: rect.midY), anchor: .trailing)
            }

        case .plot(let values, let rect, let slots, let peak, let color, let lineWidth, let fillTop, let fillBottom, let cornerRadius):
            let step = rect.width / CGFloat(max(1, slots - 1))
            let start = rect.minX + CGFloat(slots - values.count) * step
            var line = Path()
            for (index, value) in values.enumerated() {
                let point = CGPoint(x: start + CGFloat(index) * step, y: rect.maxY - CGFloat(min(1, max(0, value / peak))) * rect.height)
                if index == 0 { line.move(to: point) } else { line.addLine(to: point) }
            }
            var clipped = context
            clipped.clip(to: Path(roundedRect: rect, cornerRadius: cornerRadius))
            if fillTop > 0 || fillBottom > 0 {
                var area = line
                area.addLine(to: CGPoint(x: rect.maxX, y: rect.maxY))
                area.addLine(to: CGPoint(x: start, y: rect.maxY))
                area.closeSubpath()
                clipped.fill(area, with: .linearGradient(
                    Gradient(colors: [color.opacity(fillTop), color.opacity(fillBottom)]),
                    startPoint: CGPoint(x: rect.minX, y: rect.minY), endPoint: CGPoint(x: rect.minX, y: rect.maxY)
                ))
            }
            clipped.stroke(line, with: .color(color), style: StrokeStyle(lineWidth: lineWidth, lineJoin: .round))
        }
    }
}

// MARK: - The Metal layer

private struct LiveSurfaceHost: NSViewRepresentable {
    let items: [LivePlaced]

    func makeNSView(context: Context) -> LiveSurfaceView { LiveSurfaceView() }

    func updateNSView(_ view: LiveSurfaceView, context: Context) {
        view.items = items
    }
}

/// A stretch of a surface and the slots that start in it.
struct LiveBand: Identifiable {
    /// How tall a band is, before the slots in it are measured.
    static let height: CGFloat = 480

    var id: Int
    var items: [LivePlaced]
    /// The smallest rectangle around the slots.
    var frame: CGRect

    static func split(_ items: [LivePlaced], visible: CGRect? = nil) -> [LiveBand] {
        var bands: [Int: LiveBand] = [:]
        for item in items {
            let rect = item.rect
            guard rect.origin.x.isFinite, rect.width.isFinite, rect.height.isFinite,
                  rect.width > 0, rect.height > 0,
                  let index = Int(exactly: (rect.minY / height).rounded(.down)),
                  visible?.intersects(rect) != false else { continue }
            bands[index, default: LiveBand(id: index, items: [], frame: rect)].items.append(item)
            if let frame = bands[index]?.frame { bands[index]?.frame = frame.union(rect) }
        }
        return bands.values.sorted { $0.id < $1.id }
    }
}

/// The view behind a `LiveSurface`. It is as large as the surface (for a
/// screen, the whole scrolling content) and draws nothing itself: a Metal
/// layer inside it covers only the part in sight plus a margin, and is moved
/// along as the surface scrolls. So a screen costs one layer about the size
/// of the window however long it is, and scrolling a little costs nothing.
///
/// Frames are not left to AppKit's display pass, which does not call a view
/// back for a Metal layer hosted by SwiftUI. A surface marks itself as needing
/// a frame and the hub draws it at the end of the same turn of the run loop,
/// just before Core Animation commits, so the frame goes out with whatever
/// SwiftUI laid out, or was scrolled, in that turn.
final class LiveSurfaceView: NSView {
    var items: [LivePlaced] = [] {
        didSet { setNeedsFrame() }
    }

    /// How far beyond the part in sight the layer reaches.
    static let margin: CGFloat = 160
    /// The least drawn content kept beyond the part in sight before the layer is moved.
    static let slack: CGFloat = 32

    private var canvas = LiveCanvasView()
    /// The layer has been given pictures to hold since it was made.
    private var holdsPictures = false
    private var colors: [Color: SIMD4<Float>] = [:]
    private(set) var needsFrame = false
    /// A frame was skipped because the view was out of sight.
    private var stale = false
    private var watches: [NSObjectProtocol] = []
    private var windowWatch: NSKeyValueObservation?
    private var secondLook: DispatchWorkItem?
    /// The scroll view is moving right now, gesture or momentum.
    private var liveScrolling = false
    /// The user still holds the gesture (start seen, end not yet).
    private var scrollTracking = false
    /// Set after the last bounds change; when it runs, the scroll has stopped.
    private var scrollEndWork: DispatchWorkItem?
    /// The next frame moves the layer. It waits for the GPU so the move and
    /// the picture land together: moved alone, the old picture would be seen
    /// at the new place for a frame.
    private var needsSynchronousFrame = false
    /// Frames in a row that the layer had no drawable for.
    private var refusals = 0

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layer?.masksToBounds = true
        canvas.isHidden = true
        addSubview(canvas)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    /// Clicks go to the SwiftUI buttons underneath.
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    /// Asks for a frame at the end of this turn of the run loop.
    func setNeedsFrame() {
        needsFrame = true
        LiveHub.shared.frameWanted()
    }

    /// Whether anything in a window can be seen at all. A window that was
    /// closed or minimised keeps its views, and they go on reporting a
    /// visible part; while the menu bar panel was open, the surfaces of the
    /// closed main window drew a frame for every sample.
    nonisolated static func shows(windowVisible: Bool, miniaturized: Bool) -> Bool {
        windowVisible && !miniaturized
    }

    /// The part of the view inside its scroll view and window, if the window is showing.
    private var inSight: CGRect {
        guard let window, Self.shows(windowVisible: window.isVisible, miniaturized: window.isMiniaturized) else { return .zero }
        let visible = visibleRect.intersection(bounds)
        return visible.isNull ? .zero : visible
    }

    /// How long after a window comes back its surfaces are looked at again.
    /// The first frame is asked for while the window is still being put
    /// back (the app still calls itself hidden), and with no sample on its
    /// way to a window behind others, a frame missed then would be missing
    /// until the window was brought forward.
    nonisolated static let secondLookSeconds: TimeInterval = 0.5

    /// How often in a row a frame the layer had no drawable for is asked for again.
    nonisolated static let retries = 2

    /// Whether a surface in a showing window has a frame to draw: it shows
    /// an old one, or none.
    nonisolated static func owesFrame(stale: Bool, layerHidden: Bool, holdsPictures: Bool) -> Bool {
        stale || layerHidden || !holdsPictures
    }

    /// The layer is allowed to reach beyond the part in sight so scrolling
    /// does not need a new frame. It must never reach beyond the app's own
    /// window: the window content view has to clip its sublayers, otherwise
    /// the margin is drawn over whatever is behind the app.
    private func clipToWindow(_ window: NSWindow) {
        wantsLayer = true
        layer?.masksToBounds = true
        window.contentView?.wantsLayer = true
        window.contentView?.layer?.masksToBounds = true
    }

    /// The window was closed, hidden, minimised or shown again.
    private func windowChanged() {
        guard let window else { return }
        clipToWindow(window)
        if Self.shows(windowVisible: window.isVisible, miniaturized: window.isMiniaturized) {
            // Draw what arrived while it was away.
            guard Self.owesFrame(stale: stale, layerHidden: canvas.isHidden, holdsPictures: holdsPictures) else { return }
            setNeedsFrame()
            secondLook?.cancel()
            let work = DispatchWorkItem { [weak self] in
                MainActor.assumeIsolated {
                    self?.secondLook = nil
                    self?.drawIfOwed()
                }
            }
            secondLook = work
            DispatchQueue.main.asyncAfter(deadline: .now() + Self.secondLookSeconds, execute: work)
        } else {
            // Freeze the last frame while the window is away. The layer keeps
            // it, so coming back shows it until the next sample replaces it.
            stale = true
        }
    }

    /// Asks for a frame if the window is showing and the surface owes one.
    private func drawIfOwed() {
        guard let window, Self.shows(windowVisible: window.isVisible, miniaturized: window.isMiniaturized),
              Self.owesFrame(stale: stale, layerHidden: canvas.isHidden, holdsPictures: holdsPictures) else { return }
        setNeedsFrame()
    }

    /// Where the layer goes for a part in sight: that part and a margin, kept
    /// inside the surface, and the same size wherever the surface is scrolled
    /// to, so the layer keeps its buffers.
    static func window(for visible: CGRect, in bounds: CGRect, margin: CGFloat = margin) -> CGRect {
        let width = min(bounds.width, visible.width.rounded(.up) + 2 * margin)
        let height = min(bounds.height, visible.height.rounded(.up) + 2 * margin)
        let x = min(max(visible.minX.rounded(.down) - margin, bounds.minX), bounds.maxX - width)
        let y = min(max(visible.minY.rounded(.down) - margin, bounds.minY), bounds.maxY - height)
        return CGRect(x: x, y: y, width: width, height: height)
    }

    /// Whether a layer at `frame` still covers the part in sight with room to spare.
    static func covers(_ frame: CGRect, visible: CGRect, in bounds: CGRect, slack: CGFloat = slack) -> Bool {
        let wanted = visible.insetBy(dx: -slack, dy: -slack).intersection(bounds)
        return wanted.isNull || frame.insetBy(dx: -0.5, dy: -0.5).contains(wanted)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        for watch in watches { NotificationCenter.default.removeObserver(watch) }
        watches = []
        windowWatch = nil
        secondLook?.cancel()
        secondLook = nil
        scrollEndWork?.cancel()
        scrollEndWork = nil
        liveScrolling = false
        scrollTracking = false
        guard let window else {
            LiveHub.shared.remove(self)
            return
        }
        clipToWindow(window)
        LiveHub.shared.add(self)
        // Told as the window is ordered in, so the frame lands with it.
        windowWatch = window.observe(\.isVisible) { [weak self] _, _ in
            MainActor.assumeIsolated { self?.windowChanged() }
        }
        for name in [NSWindow.didMiniaturizeNotification, NSWindow.didDeminiaturizeNotification, NSWindow.didChangeOcclusionStateNotification] {
            watches.append(NotificationCenter.default.addObserver(forName: name, object: window, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.windowChanged() }
            })
        }
        // The app is done being put back: said after its windows are.
        watches.append(NotificationCenter.default.addObserver(forName: NSApplication.didUnhideNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.windowChanged() }
        })
        if let scroll = enclosingScrollView {
            let clip = scroll.contentView
            clip.postsBoundsChangedNotifications = true
            clip.postsFrameChangedNotifications = true
            watches.append(NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification, object: clip, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.scrolled() }
            })
            watches.append(NotificationCenter.default.addObserver(forName: NSView.frameDidChangeNotification, object: clip, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated { self?.scrolled() }
            })
            // Scrolling moves the layer with the content. Its frames must not
            // wait for the GPU on the main thread mid-gesture: that wait is
            // what costs the scroll its frames. The layer is moved and drawn
            // again once the view stops moving.
            watches.append(NotificationCenter.default.addObserver(forName: NSScrollView.willStartLiveScrollNotification, object: scroll, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.scrollTracking = true
                    self.liveScrolling = true
                    self.noteScrolling()
                }
            })
            // Momentum keeps the clip view changing after the fingers lift, and
            // this notification comes at the end of tracking. Wait for the
            // changes to go quiet before moving the layer.
            watches.append(NotificationCenter.default.addObserver(forName: NSScrollView.didEndLiveScrollNotification, object: scroll, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    guard let self else { return }
                    self.scrollTracking = false
                    self.noteScrolling()
                }
            })
        }
        setNeedsFrame()
    }

    /// Pushes the end of scrolling a short way out. Every bounds change while
    /// scrolling calls this, so momentum keeps it postponed until the view has
    /// actually stopped moving.
    private func noteScrolling() {
        scrollEndWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.scrollEndWork = nil
                // A pause with the fingers still down is not the end: were it
                // taken for one, resuming the drag would move the layer and
                // wait for the GPU in the middle of a scroll.
                guard !self.scrollTracking else { return }
                self.liveScrolling = false
                self.setNeedsFrame()
            }
        }
        scrollEndWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.12, execute: work)
    }

    /// The scroll view moved or changed size: a frame is needed only once the
    /// layer no longer covers what is in sight.
    private func scrolled() {
        // Mid-scroll the layer is left exactly where it is: it moves with the
        // content anyway, so what it holds stays aligned. What it no longer
        // covers is drawn once the view stops moving. Moving it now, without
        // making the move wait for its new picture, would show the old one
        // shifted for a frame.
        guard !liveScrolling else { return noteScrolling() }
        let visible = inSight
        guard !visible.isEmpty else { return }
        if stale || canvas.isHidden || !Self.covers(canvas.frame, visible: visible, in: bounds)
            || canvas.frame.size != Self.window(for: visible, in: bounds).size {
            setNeedsFrame()
        }
    }

    override func setFrameSize(_ newSize: NSSize) {
        let changed = newSize != frame.size
        super.setFrameSize(newSize)
        if changed { setNeedsFrame() }
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        setNeedsFrame()
    }

    override func viewDidChangeEffectiveAppearance() {
        super.viewDidChangeEffectiveAppearance()
        colors.removeAll()
        setNeedsFrame()
    }

    /// New numbers: draw again, unless nobody could see them.
    func sampleArrived() {
        if inSight.isEmpty { stale = true } else { setNeedsFrame() }
    }

    // MARK: Drawing

    /// The operations for the slots that reach into `frame`. A slot outside
    /// it is not asked for its value at all.
    func ops(in frame: CGRect) -> [LiveOp] {
        var canvas = LiveCanvas()
        let source = LiveSource.shared
        let near = frame.insetBy(dx: -12, dy: -12)
        for item in items where item.rect.intersects(near) {
            item.content.paint(in: item.rect, from: source, on: &canvas)
        }
        return canvas.ops
    }

    func rgba(_ color: Color) -> SIMD4<Float> {
        if let cached = colors[color] { return cached }
        var result = SIMD4<Float>(0, 0, 0, 1)
        effectiveAppearance.performAsCurrentDrawingAppearance {
            if let resolved = NSColor(color).usingColorSpace(.sRGB) {
                result = SIMD4(Float(resolved.redComponent), Float(resolved.greenComponent), Float(resolved.blueComponent), Float(resolved.alphaComponent))
            }
        }
        if colors.count > 256 { colors.removeAll() }
        colors[color] = result
        return result
    }

    /// Draws and shows a frame if one is wanted. Called by the hub.
    func drawIfNeeded() {
        guard needsFrame else { return }
        guard let renderer = LiveRenderer.shared, renderer.isReady else { return }
        needsFrame = false
        guard let metal = canvas.layer as? CAMetalLayer, let window else { return }
        let visible = inSight
        guard !visible.isEmpty, !items.isEmpty else {
            stale = true
            if !canvas.isHidden { canvas.isHidden = true }
            return
        }
        stale = false

        var frame = canvas.frame
        let wanted = Self.window(for: visible, in: bounds)
        if canvas.isHidden || frame.size != wanted.size || !Self.covers(frame, visible: visible, in: bounds) {
            // Mid-scroll the layer stays put; drawing what it no longer covers
            // would mean moving it first, and a move without its picture is
            // the jump. The gesture's end draws it in its new place.
            if liveScrolling {
                stale = true
                return
            }
            let heldPicture = !canvas.isHidden
            frame = wanted
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            canvas.frame = frame
            canvas.isHidden = false
            CATransaction.commit()
            // A visible layer moved is only right if the move and the new
            // picture land together; a hidden one has nothing to misplace.
            if heldPicture { needsSynchronousFrame = true }
        }

        let scale = window.backingScaleFactor
        let pixels = CGSize(width: (frame.width * scale).rounded(), height: (frame.height * scale).rounded())
        guard pixels.width >= 1, pixels.height >= 1, pixels.width <= 16_384, pixels.height <= 16_384 else { return }
        // A frame waits for the GPU only when it moves a visible layer, and
        // while the user is resizing the window by hand (Core Animation commits
        // outside this run loop there). Samples, SwiftUI updates, screen
        // changes and scrolls are handed over without a wait: that wait is
        // what stuttered.
        let withLayout = !liveScrolling && (needsSynchronousFrame || window.inLiveResize)
        if metal.presentsWithTransaction != withLayout { metal.presentsWithTransaction = withLayout }
        if metal.contentsScale != scale { metal.contentsScale = scale }
        if metal.drawableSize != pixels { metal.drawableSize = pixels }
        guard let drawable = metal.nextDrawable(), let commands = renderer.makeCommandBuffer() else {
            LiveHub.shared.counts.refused += 1
            // The frame is still owed. Asked for again a few times, not
            // left to the next sample: a window behind others gets none.
            stale = true
            refusals += 1
            if refusals <= Self.retries {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { [weak self] in
                    MainActor.assumeIsolated { self?.drawIfOwed() }
                }
            }
            return
        }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        pass.colorAttachments[0].storeAction = .store
        renderer.encode(ops(in: frame), origin: frame.origin, size: frame.size, scale: scale, color: rgba, pass: pass, into: commands)
        if withLayout {
            commands.commit()
            commands.waitUntilScheduled()
            drawable.present()
        } else {
            commands.present(drawable)
            commands.commit()
        }
        holdsPictures = true
        needsSynchronousFrame = false
        refusals = 0
        LiveHub.shared.counts.frames += 1
    }

    /// The state of the layer in a few words, for the measuring harness.
    var layerState: String {
        "layer \(canvas.isHidden ? "hidden" : "shown") \(Int(canvas.frame.width))x\(Int(canvas.frame.height)), "
            + "\(holdsPictures ? "holds pictures" : "holds nothing")\(stale ? ", stale" : ""), "
            + "\(items.count) slots, \(Int(inSight.width))x\(Int(inSight.height)) in sight"
    }

    /// What the layer shows, drawn off screen, and where in this view it is:
    /// for screenshots, which cannot capture a Metal layer from inside the app.
    func snapshot() -> (image: CGImage, frame: CGRect)? {
        let visible = inSight
        guard let renderer = LiveRenderer.shared, !visible.isEmpty, !items.isEmpty else { return nil }
        let frame = Self.window(for: visible, in: bounds)
        guard frame.width >= 1, frame.height >= 1,
              let image = renderer.image(of: ops(in: frame), origin: frame.origin, size: frame.size, scale: window?.backingScaleFactor ?? 2, color: rgba)
        else { return nil }
        return (image, frame)
    }
}

/// The Metal layer itself: a transparent view that `LiveSurfaceView` keeps
/// over the part of itself that is in sight.
private final class LiveCanvasView: NSView {
    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        layerContentsRedrawPolicy = .never
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func makeBackingLayer() -> CALayer {
        let layer = CAMetalLayer()
        layer.device = LiveRenderer.shared?.device
        layer.pixelFormat = LiveRenderer.pixelFormat
        layer.framebufferOnly = true
        layer.isOpaque = false
        layer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        // Two for steady samples, a third so a frame drawn while the previous
        // one is still in flight never waits for a free drawable.
        layer.maximumDrawableCount = 3
        return layer
    }
}

/// Tells every surface when to draw: on each sample that is being shown
/// (`SystemMonitor` decides that from who is looking), once more when
/// held-back samples are released, and whenever a surface asks for a frame.
/// The SwiftUI fallback observes it to redraw at the same moments.
@MainActor
final class LiveHub: ObservableObject {
    static let shared = LiveHub()

    /// How often the surfaces drew, for the measuring harness.
    struct Counts {
        /// Frames drawn and shown.
        var frames = 0
        /// Times the layer had no drawable to give.
        var refused = 0
    }

    var counts = Counts()

    private let surfaces = NSHashTable<LiveSurfaceView>.weakObjects()
    private var watches: Set<AnyCancellable> = []
    private var wanted = false
    private var observer: CFRunLoopObserver?

    private init() {
        let monitor = SystemMonitor.shared
        monitor.snapshotUpdates
            .sink { [weak self] _ in
                // Behind another app the monitor shows only every few samples.
                MainActor.assumeIsolated {
                    if SystemMonitor.shared.presenting { self?.redraw() }
                }
            }
            .store(in: &watches)
        // Back in front or back on screen. Drawn even if nothing was held:
        // the latest sample may have come while only the menu bar showed it.
        monitor.presentHeldChanges
            .sink { [weak self] in MainActor.assumeIsolated { self?.redraw() } }
            .store(in: &watches)
        monitor.historyCleared
            .sink { [weak self] in MainActor.assumeIsolated { self?.redraw() } }
            .store(in: &watches)
        monitor.processUpdates
            .sink { [weak self] _ in
                MainActor.assumeIsolated {
                    if SystemMonitor.shared.presenting { self?.redraw() }
                }
            }
            .store(in: &watches)
    }

    func add(_ surface: LiveSurfaceView) {
        surfaces.add(surface)
        guard observer == nil else { return }

        LiveRenderer.shared?.onReady = { [weak self] in
            self?.frameWanted()
        }
        // Commit pending frames after AppKit lays out the window.
        let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 1_999_900) { _, _ in
            MainActor.assumeIsolated { LiveHub.shared.drawWanted() }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        self.observer = observer
    }

    func remove(_ surface: LiveSurfaceView) {
        surfaces.remove(surface)
        guard surfaces.count == 0, let observer else { return }
        CFRunLoopRemoveObserver(CFRunLoopGetMain(), observer, .commonModes)
        self.observer = nil
        wanted = false
    }
    var all: [LiveSurfaceView] { surfaces.allObjects }

    /// A surface has something new to show.
    func frameWanted() { wanted = true }

    /// What the slots read has changed: a new sample, or something a slot
    /// shows that SwiftUI does not know about (a selection in a table).
    func redraw() {
        objectWillChange.send()
        for surface in surfaces.allObjects { surface.sampleArrived() }
    }

    private func drawWanted() {
        guard wanted else { return }
        wanted = false
        for surface in surfaces.allObjects { surface.drawIfNeeded() }
    }
}
