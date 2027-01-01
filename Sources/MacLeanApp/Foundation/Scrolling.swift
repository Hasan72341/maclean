import AppKit
import SwiftUI

/// How pages scroll: thin bars that show only while scrolling, content that
/// fades out under the header instead of being cut, no bounce on a page that
/// fits, and the place kept when going back.
enum Scrolling {
    /// With a mouse connected macOS falls back to wide bars that are always
    /// there. Registered as a default, so that somebody who chose "Always" in
    /// System Settings keeps it.
    static func install() {
        UserDefaults.standard.register(defaults: ["AppleShowScrollBars": "WhenScrolling"])
    }
}

extension View {
    /// The edges of a scrolling page. `ground` is what the page lies on.
    func softScroll(on ground: Color = Theme.paper) -> some View {
        modifier(SoftScroll(ground: ground))
    }

    /// No bounce where everything fits, for a small scroll area on a panel.
    @ViewBuilder
    func restful() -> some View {
        if #available(macOS 13.3, *) {
            scrollBounceBehavior(.basedOnSize)
        } else {
            self
        }
    }

    /// Keeps the place of this page for when the window comes back to it.
    /// Goes on what scrolls, inside the scroll view.
    func remembersScroll() -> some View {
        modifier(RemembersScroll())
    }
}

private struct SoftScroll: ViewModifier {
    let ground: Color

    func body(content: Content) -> some View {
        content
            .restful()
            .overlay(alignment: .top) { fade(from: .top) }
            .overlay {
                // At the edge of the page, also where a bar floats above it.
                VStack(spacing: 0) {
                    Spacer(minLength: 0)
                    fade(from: .bottom)
                }
                .ignoresSafeArea(edges: .bottom)
                .allowsHitTesting(false)
            }
    }

    private func fade(from edge: UnitPoint) -> some View {
        LinearGradient(colors: [ground, ground.opacity(0)], startPoint: edge, endPoint: edge == .top ? .bottom : .top)
            .frame(height: 16)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

private struct RemembersScroll: ViewModifier {
    @EnvironmentObject private var nav: Navigator

    func body(content: Content) -> some View {
        content.background(ScrollMemory(place: nav.location, returning: nav.returning).frame(width: 0, height: 0))
    }
}

private struct ScrollMemory: NSViewRepresentable {
    let place: Navigator.Location
    let returning: Bool

    func makeNSView(context: Context) -> ScrollMemoryView { ScrollMemoryView(place: place, returning: returning) }
    func updateNSView(_ view: ScrollMemoryView, context: Context) {}
}

final class ScrollMemoryView: NSView {
    /// How far down each page was left.
    static var offsets: [Navigator.Location: CGFloat] = [:]

    private let place: Navigator.Location
    private let returning: Bool
    private var tries = 0

    init(place: Navigator.Location, returning: Bool) {
        self.place = place
        self.returning = returning
        super.init(frame: .zero)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not built from a nib") }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        super.viewWillMove(toWindow: newWindow)
        guard newWindow == nil, let scroll = enclosingScrollView else { return }
        Self.offsets[place] = scroll.contentView.bounds.minY
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        guard window != nil, returning, let offset = Self.offsets[place], offset > 0 else { return }
        restore(offset)
    }

    /// The page may still be laying out, so it is tried again until it is long enough.
    private func restore(_ offset: CGFloat) {
        DispatchQueue.main.async { [weak self] in
            guard let self, self.window != nil, let scroll = self.enclosingScrollView, let page = scroll.documentView else { return }
            let most = max(0, page.frame.height - scroll.contentView.bounds.height)
            if most < offset, self.tries < 12 {
                self.tries += 1
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.03) { [weak self] in self?.restore(offset) }
                return
            }
            scroll.contentView.scroll(to: NSPoint(x: 0, y: min(offset, most)))
            scroll.reflectScrolledClipView(scroll.contentView)
        }
    }
}
