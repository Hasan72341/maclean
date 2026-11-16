import AppKit
import Combine
import Metal
import QuartzCore
import SwiftUI

// MARK: - Which renderer

/// Whether the live parts are drawn with Metal or by the SwiftUI fallback.
///
/// The fallback is used when there is no usable GPU, and while VoiceOver is
/// on: what Metal draws is pixels, which a screen reader cannot read, so the
/// fallback gives each number an accessibility value instead.
/// `defaults write xyz.nyora.maclean maclean.liveRenderer swiftui` (or the
/// environment variable `MACLEAN_LIVE=swiftui`) forces it.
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
        let next: Bool
        if let forced {
            next = forced && LiveRenderer.shared != nil
        } else if Self.preference == "swiftui" {
            next = false
        } else if let renderer = LiveRenderer.shared, !renderer.failed {
            next = Self.preference == "metal" || !NSWorkspace.shared.isVoiceOverEnabled
        } else {
            next = false
        }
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

/// A region whose live slots are drawn together by one layer laid over it:
/// a Metal layer, or a SwiftUI `Canvas` when Metal is not in use. SwiftUI lays
/// out and draws everything that does not change with a sample (cards,
/// labels, icons, buttons) exactly as before.
struct LiveSurface<Content: View>: View {
    @ObservedObject private var mode = LiveRendering.shared
    @ViewBuilder var content: () -> Content

    var body: some View {
        content().overlayPreferenceValue(LiveItemsKey.self) { items in
            GeometryReader { proxy in
                let placed = items.map { LivePlaced(rect: proxy[$0.bounds], content: $0.content) }
                if mode.usesMetal {
                    LiveSurfaceHost(items: placed).accessibilityHidden(true)
                } else {
                    LiveFallback(items: placed)
                }
            }
            .allowsHitTesting(false)
        }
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

/// Draws a surface's slots with SwiftUI: the same operations, replayed in
/// one `Canvas`, re-evaluated with every sample. Each labelled number also
/// gets an invisible element that VoiceOver can read.
private struct LiveFallback: View {
    let items: [LivePlaced]
    @ObservedObject private var monitor = SystemMonitor.shared
    @ObservedObject private var store = MonitorStore.shared

    var body: some View {
        let source = LiveSource(monitor: monitor, store: store)
        let ops = items.flatMap { LiveCanvas.paint($0.content, in: $0.rect, from: source) }
        Canvas { context, _ in
            for op in ops { Self.draw(op, in: &context) }
        }
        .accessibilityHidden(true)
        .overlay(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                ForEach(Array(items.enumerated()), id: \.offset) { item in
                    if case .text(let spec) = item.element.content, let label = spec.label {
                        Color.clear
                            .frame(width: item.element.rect.width, height: item.element.rect.height)
                            .accessibilityElement()
                            .accessibilityLabel(label)
                            .accessibilityValue(spec.text(source))
                            .offset(x: item.element.rect.minX, y: item.element.rect.minY)
                    }
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }

    private static func draw(_ op: LiveOp, in context: inout GraphicsContext) {
        switch op {
        case .fill(let rect, let radius, let color):
            context.fill(Path(roundedRect: rect, cornerRadius: radius), with: .color(color))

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

/// The view behind a `LiveSurface`: a transparent Metal layer that draws a
/// frame when the hub says a sample arrived or when its slots moved, and
/// never otherwise.
///
/// Frames are not left to AppKit's display pass, which does not call a view
/// back for a Metal layer hosted by SwiftUI. A surface marks itself as needing
/// a frame and the hub draws it at the end of the same turn of the run loop,
/// just before Core Animation commits, so the frame goes out with whatever
/// SwiftUI laid out in that turn.
final class LiveSurfaceView: NSView {
    var items: [LivePlaced] = [] {
        didSet { setNeedsFrame() }
    }

    private var colors: [Color: SIMD4<Float>] = [:]
    private(set) var needsFrame = false
    /// The next frame follows a change of layout rather than a new sample.
    private var layoutChanged = true
    /// A frame was skipped because the view was scrolled out of sight.
    private var stale = false
    private var scrollWatch: NSObjectProtocol?

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not used") }

    override var isFlipped: Bool { true }
    override var isOpaque: Bool { false }
    /// Clicks go to the SwiftUI buttons underneath.
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func makeBackingLayer() -> CALayer {
        let layer = CAMetalLayer()
        layer.device = LiveRenderer.shared?.device
        layer.pixelFormat = LiveRenderer.pixelFormat
        layer.framebufferOnly = true
        layer.isOpaque = false
        layer.colorspace = CGColorSpace(name: CGColorSpace.sRGB)
        // A frame a second needs no deeper queue, and each drawable is the
        // size of the whole surface.
        layer.maximumDrawableCount = 2
        return layer
    }

    /// Asks for a frame at the end of this turn of the run loop. `layout`
    /// says the slots moved or changed size, as opposed to new numbers.
    func setNeedsFrame(layout: Bool = true) {
        needsFrame = true
        if layout { layoutChanged = true }
        LiveHub.shared.frameWanted()
    }

    /// The part of the view inside its scroll view and window.
    private var isInSight: Bool { !visibleRect.intersection(bounds).isEmpty }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if let scrollWatch { NotificationCenter.default.removeObserver(scrollWatch) }
        scrollWatch = nil
        guard window != nil else {
            LiveHub.shared.remove(self)
            return
        }
        LiveHub.shared.add(self)
        if let clip = enclosingScrollView?.contentView {
            clip.postsBoundsChangedNotifications = true
            scrollWatch = NotificationCenter.default.addObserver(forName: NSView.boundsDidChangeNotification, object: clip, queue: .main) { [weak self] _ in
                MainActor.assumeIsolated {
                    // Scrolled back into sight with an old frame showing.
                    guard let self, self.stale, self.isInSight else { return }
                    self.setNeedsFrame()
                }
            }
        }
        setNeedsFrame()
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

    /// A new sample: draw again, unless nobody could see it.
    func sampleArrived() {
        if isInSight { setNeedsFrame(layout: false) } else { stale = true }
    }

    // MARK: Drawing

    func ops() -> [LiveOp] {
        var canvas = LiveCanvas()
        let source = LiveSource.shared
        for item in items { item.content.paint(in: item.rect, from: source, on: &canvas) }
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
        guard let metal = layer as? CAMetalLayer, let window else { return }
        let scale = window.backingScaleFactor
        let size = bounds.size
        let pixels = CGSize(width: (size.width * scale).rounded(), height: (size.height * scale).rounded())
        guard pixels.width >= 1, pixels.height >= 1, pixels.width <= 16_384, pixels.height <= 16_384 else { return }
        guard isInSight else {
            stale = true
            return
        }
        stale = false
        // A frame that follows a change of layout goes out with the same
        // Core Animation transaction as the layout, so numbers never lag
        // their cards while the window is resized. A frame that only carries
        // new numbers is handed over without waiting for the GPU.
        let withLayout = layoutChanged
        layoutChanged = false
        if metal.presentsWithTransaction != withLayout { metal.presentsWithTransaction = withLayout }
        if metal.contentsScale != scale { metal.contentsScale = scale }
        if metal.drawableSize != pixels { metal.drawableSize = pixels }
        guard let drawable = metal.nextDrawable(), let commands = renderer.makeCommandBuffer() else {
            LiveHub.shared.counts.refused += 1
            return
        }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        pass.colorAttachments[0].storeAction = .store
        renderer.encode(ops(), size: size, scale: scale, color: rgba, pass: pass, into: commands)
        if withLayout {
            commands.commit()
            commands.waitUntilScheduled()
            drawable.present()
        } else {
            commands.present(drawable)
            commands.commit()
        }
        LiveHub.shared.counts.frames += 1
    }

    /// What the layer shows, drawn off screen: for screenshots, which cannot
    /// capture a Metal layer from inside the app.
    func snapshot() -> CGImage? {
        guard let renderer = LiveRenderer.shared, bounds.width >= 1, bounds.height >= 1 else { return nil }
        return renderer.image(of: ops(), size: bounds.size, scale: window?.backingScaleFactor ?? 2, color: rgba)
    }
}

/// Tells every surface when to draw: on each sample that is being shown
/// (`SystemMonitor` decides that from who is looking), once more when
/// held-back samples are released, and whenever a surface asks for a frame.
@MainActor
final class LiveHub {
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
        LiveRenderer.shared?.onReady = { [weak self] in
            guard let self else { return }
            self.wanted = true
            self.drawWanted()
        }
        // Just ahead of Core Animation's own commit (order 2,000,000) and
        // after AppKit's layout, in every mode including window resizing.
        // It costs a function call per turn of the run loop when idle.
        let observer = CFRunLoopObserverCreateWithHandler(nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 1_999_900) { _, _ in
            MainActor.assumeIsolated { LiveHub.shared.drawWanted() }
        }
        CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
        self.observer = observer
    }

    func add(_ surface: LiveSurfaceView) { surfaces.add(surface) }
    func remove(_ surface: LiveSurfaceView) { surfaces.remove(surface) }
    var all: [LiveSurfaceView] { surfaces.allObjects }

    /// A surface has something new to show.
    func frameWanted() { wanted = true }

    func redraw() {
        for surface in surfaces.allObjects { surface.sampleArrived() }
    }

    private func drawWanted() {
        guard wanted else { return }
        wanted = false
        for surface in surfaces.allObjects { surface.drawIfNeeded() }
    }
}
