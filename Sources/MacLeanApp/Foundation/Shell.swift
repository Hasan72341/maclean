import AppKit
import SwiftUI

/// Window chrome: sidebar + routed detail + live status strip.
struct RootShell: View {
    var smoke = false
    private let nav = Navigator.shared
    // Handed to the views below, deliberately not observed here: a sample
    // must not make the whole window re-evaluate once a second.
    private let monitor = SystemMonitor.shared
    @StateObject private var activity = ActivityLog.shared
    @StateObject private var toasts = ToastCenter.shared
    @ObservedObject private var updater = Updater.shared
    @ObservedObject private var rescue = RemovalRescue.shared
    @ObservedObject private var scale = InterfaceScale.shared
    @ObservedObject private var sidebar = SidebarState.shared
    @State private var dropActive = false
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        GeometryReader { proxy in
            let collapsed = sidebar.collapsed(windowWidth: proxy.size.width)
            let sidebarWidth: CGFloat = collapsed ? 64 : 232 * min(1.15, max(0.9, Type.scale))
            shell(collapsed: collapsed)
                .environment(\.contentWidth, max(320, proxy.size.width - sidebarWidth - 1))
                .environment(\.sidebarWidth, sidebarWidth)
                .environment(\.windowWidth, proxy.size.width)
        }
        // Rebuild every view when the interface size changes (fonts are computed).
        .id(scale.value)
        .background(WindowAccessor { window in
            WindowFitter.fit(window)
            window.minSize = NSSize(width: 760, height: 520)
        })
    }

    @ViewBuilder
    private func shell(collapsed: Bool) -> some View {
        HStack(spacing: 0) {
            ShellSidebar(collapsed: collapsed)
            Rectangle().fill(Theme.line).frame(width: 1)
            VStack(spacing: 0) {
                RoutedContent()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .coordinateSpace(name: SelectionDock.space)
                    .background(
                        GeometryReader { geo in
                            Color.clear
                                .onAppear { SelectionDock.shared.contentHeight = geo.size.height }
                                .onChange(of: geo.size.height) { SelectionDock.shared.contentHeight = $0 }
                        }
                    )
                    .overlay(alignment: .bottom) { SelectionDockView() }
                    .overlay { SwipeIndicator() }
                LiveStatusStrip()
            }
            .sheet(isPresented: $rescue.isPresented) { RemovalRescueSheet() }
            .background(Theme.paper)
        }
        .background(Theme.paper)
        .tint(Theme.accent)
        .buttonStyle(EditorialButtonStyle())
        .environmentObject(nav)
        .environmentObject(monitor)
        .environmentObject(activity)
        .environmentObject(toasts)
        .overlay(alignment: .top) { ToastOverlay() }
        .overlay { QuickOpenOverlay() }
        .sheet(isPresented: Binding(get: { updater.showPopup && !smoke }, set: { if !$0 { updater.showPopup = false } })) {
            UpdateSheet()
        }
        .background {
            // Esc goes up one screen. Back and forward (⌘[ and ⌘]) and the
            // search (⌘K) are in the Go menu.
            Button("") { nav.pop() }
                .keyboardShortcut(.escape, modifiers: [])
                .opacity(0)
        }
        .onAppear {
            WindowOpener.action = openWindow
            NavigationGestures.install()
            monitor.start()
            if !smoke { SmokeTest.runIfRequested() }
        }
        .background {
            // A dropped app opens the same review screen as the Finder
            // service and the maclean:// link. Nothing is removed here.
            AppDropTarget(targeted: $dropActive) { app in
                Navigator.shared.go(.apps, .apps(.uninstallPlan(app.path)))
                MenuBarPanel.showMainWindow()
            }
        }
        .overlay { if dropActive { DropOverlay() } }
    }
}

private struct RoutedContent: View {
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let location = nav.location
        Group {
            if location.section == .protection {
                screen(at: location)
                    .environment(\.animateScreenHeader, true)
            } else {
                screen(at: location)
                    .modifier(ScreenEntrance(rises: !location.path.isEmpty))
            }
        }
        .id(location)
        .transition(.identity)
        .animation(nil, value: location)
        .clipped()
    }

    @ViewBuilder
    private func screen(at location: Navigator.Location) -> some View {
        if let route = location.path.last {
            RouteView(route: route)
        } else {
            SectionRootView(section: location.section)
        }
    }
}

private struct AnimateScreenHeaderKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    var animateScreenHeader: Bool {
        get { self[AnimateScreenHeaderKey.self] }
        set { self[AnimateScreenHeaderKey.self] = newValue }
    }
}

struct ScreenEntrance: ViewModifier {
    let rises: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var arrived = false

    func body(content: Content) -> some View {
        content
            .offset(y: arrived || reduceMotion || !rises ? 0 : 5)
            .opacity(arrived ? 1 : 0.86)
            .task {
                guard !arrived else { return }
                // Let the replacement lay out before animating its layer.
                // SwiftUI cancels this task if another destination replaces it.
                do { try await Task.sleep(for: .milliseconds(16)) } catch { return }
                guard !Task.isCancelled else { return }
                withAnimation(.easeOut(duration: reduceMotion ? 0.10 : 0.16)) {
                    arrived = true
                }
            }
    }
}

/// Takes an app dragged onto the window, wherever on it.
///
/// An AppKit view rather than `onDrop`: it reads what is dragged while the
/// drag is still under way, so it can refuse anything that is not an app
/// before it is let go, and it reads the file the way Finder names it (by
/// its id on the volume, not by its path).
struct AppDropTarget: NSViewRepresentable {
    @Binding var targeted: Bool
    let onDrop: (URL) -> Void

    func makeNSView(context: Context) -> AppDropView { AppDropView() }

    func updateNSView(_ view: AppDropView, context: Context) {
        view.onTarget = { targeted = $0 }
        view.onDrop = onDrop
    }
}

final class AppDropView: NSView {
    var onTarget: ((Bool) -> Void)?
    var onDrop: ((URL) -> Void)?

    override init(frame: NSRect) {
        super.init(frame: frame)
        registerForDraggedTypes([.fileURL])
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("not built from a nib") }

    /// Clicks and scrolls belong to the screen in front. A drag finds this
    /// view by the types it registered for, not by a click's hit test.
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    /// The first application among the dragged files.
    nonisolated static func app(in pasteboard: NSPasteboard) -> URL? {
        let files = pasteboard.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
        return files.lazy
            // Finder's file reference becomes a path here.
            .map { ($0 as NSURL).filePathURL ?? $0 }
            .map(\.standardizedFileURL)
            .first(where: MacLeanAppDelegate.isApplication)
    }

    /// What the drag under way is offered, decided once as it comes in.
    private var offered: NSDragOperation = []

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        guard Self.app(in: sender.draggingPasteboard) != nil else {
            offered = []
            return []
        }
        // No "+" on the pointer: nothing is copied anywhere.
        offered = sender.draggingSourceOperationMask.contains(.generic) ? .generic : .copy
        onTarget?(true)
        return offered
    }

    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { offered }
    override func draggingExited(_ sender: NSDraggingInfo?) { onTarget?(false) }
    override func draggingEnded(_ sender: NSDraggingInfo) { onTarget?(false) }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool { !offered.isEmpty }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        onTarget?(false)
        guard let app = Self.app(in: sender.draggingPasteboard) else { return false }
        onDrop?(app)
        return true
    }
}

private struct DropOverlay: View {
    var body: some View {
        ZStack {
            Theme.paper.opacity(0.94)
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(Theme.accent, style: StrokeStyle(lineWidth: 2, dash: [8, 6]))
                .padding(22)
            VStack(spacing: 10) {
                Image(systemName: "arrow.down.app.fill")
                    .font(.system(size: 38, weight: .medium))
                    .foregroundStyle(Theme.accent)
                Text("Drop an app to uninstall")
                    .font(Type.display(24, weight: .semibold))
                    .foregroundStyle(Theme.ink)
                Text("Nothing is removed until you confirm.")
                    .font(Type.text(12))
                    .foregroundStyle(Theme.muted)
            }
        }
        .allowsHitTesting(false)
    }
}

private struct ShellSidebar: View {
    var collapsed = false
    @EnvironmentObject private var nav: Navigator
    @Environment(\.sidebarWidth) private var width
    @Environment(\.windowWidth) private var windowWidth
    @ObservedObject private var sidebar = SidebarState.shared
    /// The selected section's pill, sliding from one row to the next.
    @Namespace private var sectionSelection

    private var groups: [(String, [AppSection])] {
        var result: [(String, [AppSection])] = []
        for section in AppSection.allCases {
            if let index = result.firstIndex(where: { $0.0 == section.group }) {
                result[index].1.append(section)
            } else {
                result.append((section.group, [section]))
            }
        }
        return result
    }

    var body: some View {
        if collapsed { rail } else { full }
    }

    private var searchButton: some View {
        Button { QuickOpen.shared.open() } label: {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").font(.system(size: 11, weight: .medium))
                Text("Search").font(Type.text(12))
                Spacer(minLength: 4)
                KeyCap("⌘K")
            }
            .foregroundStyle(Theme.muted)
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
            .background(RoundedRectangle(cornerRadius: 7).fill(Theme.paper))
            .overlay(RoundedRectangle(cornerRadius: 7).stroke(Theme.line))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("Find any screen or tool by name (⌘K)")
    }

    private var toggleButton: some View {
        Button {
            withAnimation(.easeInOut(duration: 0.18)) { sidebar.toggle(windowWidth: windowWidth) }
        } label: {
            Image(systemName: "sidebar.left")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(Theme.muted)
                .frame(width: 26, height: 22)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(collapsed ? "Show the sidebar (⌃⌘S)" : "Collapse the sidebar (⌃⌘S)")
    }

    /// Narrow windows: icons only.
    private var rail: some View {
        VStack(spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 0) {
                Text("m").font(Type.display(24, weight: .semibold)).foregroundStyle(Theme.ink)
                Text(".").font(Type.display(24, weight: .semibold)).foregroundStyle(Theme.accent)
            }
            .padding(.top, 40)
            toggleButton.padding(.top, 8)
            Button { QuickOpen.shared.open() } label: {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(Theme.muted)
                    .frame(width: 40, height: 30)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .help("Find any screen or tool by name (⌘K)")
            .accessibilityLabel("Search")
            .padding(.bottom, 4)
            ScrollView {
                VStack(spacing: 4) {
                    ForEach(groups, id: \.0) { group in
                        Rectangle().fill(Theme.line).frame(width: 24, height: 1).padding(.vertical, 6)
                        ForEach(group.1) { section in
                            let selected = nav.section == section
                            Button {
                                if selected { nav.popToRoot() } else { nav.section = section }
                            } label: {
                                Image(systemName: section.icon)
                                    .font(.system(size: 15, weight: .medium))
                                    .foregroundStyle(selected ? Theme.accent : Theme.muted)
                                    .frame(width: 40, height: 34)
                                    .background {
                                        if selected {
                                            RoundedRectangle(cornerRadius: 8)
                                                .fill(Theme.accent.opacity(0.14))
                                                .matchedGeometryEffect(id: "rail-selection", in: sectionSelection)
                                        }
                                    }
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .help(section.title)
                            .accessibilityLabel(section.title)
                        }
                    }
                }
                .frame(maxWidth: .infinity)
                .animation(.spring(response: 0.32, dampingFraction: 0.86), value: nav.section)
            }
            .scrollIndicators(.hidden)
            .padding(.bottom, 10)
        }
        .frame(width: width)
        .background(Theme.canvas)
    }

    private var full: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 2) {
                Text("maclean").font(Type.display(26)).foregroundStyle(Theme.ink)
                Text(".").font(Type.display(26)).foregroundStyle(Theme.accent)
                Spacer()
                toggleButton.alignmentGuide(.firstTextBaseline) { $0[.bottom] - 4 }
            }
            .padding(.leading, 20)
            .padding(.trailing, 10)
            .padding(.top, 44)
            .padding(.bottom, 12)

            searchButton
                .padding(.horizontal, 12)
                .padding(.bottom, 12)

            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    ForEach(groups, id: \.0) { group in
                        VStack(alignment: .leading, spacing: 2) {
                            Text(group.0.uppercased())
                                .font(Type.label)
                                .tracking(1.1)
                                .foregroundStyle(Theme.faint)
                                .padding(.horizontal, 20)
                                .padding(.bottom, 4)
                            ForEach(group.1) { section in
                                let selected = nav.section == section
                                ShellSidebarRow(
                                    section: section,
                                    selected: selected,
                                    atRoot: !selected || nav.path.isEmpty,
                                    namespace: sectionSelection
                                ) {
                                    if selected {
                                        nav.popToRoot()
                                    } else {
                                        nav.section = section
                                    }
                                }
                                // The section's main pages, a click apart from one another.
                                if selected {
                                    ForEach(NavCatalog.pinned(in: section)) { page in
                                        ShellSidebarPage(page: page, current: page.route.map(nav.path.contains) ?? false) {
                                            nav.open(page)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                .padding(.vertical, 6)
                .animation(nav.section == .protection ? nil : .spring(response: 0.32, dampingFraction: 0.86), value: nav.section)
            }
            .scrollIndicators(.hidden)

            SidebarMeters()
                .padding(.horizontal, 20)
                .padding(.bottom, 18)
        }
        .frame(width: width)
        .background(Theme.canvas)
    }
}

private struct ShellSidebarRow: View {
    let section: AppSection
    let selected: Bool
    /// The section's first screen is showing, not a page under it.
    let atRoot: Bool
    let namespace: Namespace.ID
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: section.icon)
                    .font(.system(size: 13, weight: .medium))
                    .frame(width: 18)
                    .foregroundStyle(selected ? Theme.accent : Theme.muted)
                Text(section.title)
                    .font(Type.text(13, weight: selected ? .semibold : .regular))
                    .foregroundStyle(Theme.ink)
                Spacer()
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background {
                // The chosen row is one pill that slides between sections;
                // while a page under it shows, it is quieter.
                if selected {
                    RoundedRectangle(cornerRadius: 7)
                        .fill(Theme.accent.opacity(atRoot ? 0.12 : (hovering ? 0.09 : 0.05)))
                        .matchedGeometryEffect(id: "section-selection", in: namespace)
                } else if hovering {
                    RoundedRectangle(cornerRadius: 7).fill(Theme.line.opacity(0.5))
                }
            }
            .padding(.horizontal, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(selected && !atRoot ? "Back to \(section.title)" : section.title)
    }
}

/// One of a section's main pages, listed under it while it is selected.
private struct ShellSidebarPage: View {
    let page: NavDestination
    let current: Bool
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                Image(systemName: page.icon)
                    .font(.system(size: 10, weight: .medium))
                    .frame(width: 14)
                    .foregroundStyle(current ? Theme.accent : Theme.faint)
                Text(page.title)
                    .font(Type.text(12, weight: current ? .semibold : .regular))
                    .foregroundStyle(current || hovering ? Theme.ink : Theme.muted)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.leading, 24)
            .padding(.trailing, 10)
            .padding(.vertical, 4.5)
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .fill(current ? Theme.accent.opacity(0.12) : (hovering ? Theme.line.opacity(0.5) : .clear))
            )
            .padding(.horizontal, 8)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .accessibilityLabel("\(page.title), \(page.section.title)")
    }
}

/// Follows one two-finger scroll and says when it has become a swipe back or
/// forward. A scroll is the page's own until it has clearly gone sideways;
/// from then on it is a swipe, and the page stays still.
struct SwipeTracker {
    enum Verdict: Equatable {
        case undecided
        /// Up, down, or sideways where something scrolls sideways: not a swipe.
        case scrolling
        /// -1 back, 1 forward.
        case swiping(Int)
    }

    /// How far the fingers travel before the scroll is taken for a swipe or not.
    static let slop: CGFloat = 14
    /// How far they travel for the swipe to count when let go.
    static let full: CGFloat = 120

    private(set) var verdict: Verdict = .undecided
    private var dx: CGFloat = 0
    private var verticalTravel: CGFloat = 0

    /// Which way a sideways scroll goes, as in Safari: the page is pulled
    /// right to uncover the one before it.
    static func direction(deltaX: CGFloat) -> Int { deltaX > 0 ? -1 : 1 }

    /// Adds a step of the scroll. `allowed` is asked once, when the scroll
    /// first shows itself to be sideways: is there somewhere to go that way,
    /// and nothing under the pointer that scrolls that way itself.
    mutating func add(dx stepX: CGFloat, dy stepY: CGFloat, allowed: (Int) -> Bool) {
        guard verdict != .scrolling else { return }
        dx += stepX
        guard verdict == .undecided else { return }
        verticalTravel += abs(stepY)
        guard max(abs(dx), verticalTravel) >= Self.slop else { return }
        let way = Self.direction(deltaX: dx)
        verdict = abs(dx) > verticalTravel * 2 && allowed(way) ? .swiping(way) : .scrolling
    }

    /// How much of the swipe is done, 0 to 1. Going back the other way undoes it.
    var progress: Double {
        guard case .swiping(let way) = verdict else { return 0 }
        let travelled = way < 0 ? dx : -dx
        return Double(min(1, max(0, (travelled - Self.slop) / (Self.full - Self.slop))))
    }

    /// Letting go now goes back or forward.
    var armed: Bool { progress >= 1 }
}

/// The swipe under way, for the mark at the edge of the page.
@MainActor
final class SwipeNavigation: ObservableObject {
    static let shared = SwipeNavigation()

    /// -1 back, 1 forward, 0 no swipe.
    @Published fileprivate(set) var direction = 0
    @Published fileprivate(set) var progress: Double = 0
}

/// Back and forward from a mouse's side buttons, and from a sideways swipe
/// with two fingers on a trackpad (or three, where the system is set so).
///
/// The swipe is followed here rather than with AppKit's swipe tracking, whose
/// own page animation ran against the app's screen transition. Nothing moves
/// but a mark at the edge until the fingers lift; then the screen changes
/// the way it does for ⌘[ and ⌘].
@MainActor
enum NavigationGestures {
    private static var monitor: Any?
    private static var tracker = SwipeTracker()
    /// The scroll being followed was taken as a swipe, so what is left of it
    /// (the glide after the fingers lift) is not the page's either.
    private static var swallowing = false

    /// Which way a mouse button goes: -1 back, 1 forward, 0 neither.
    nonisolated static func direction(button: Int) -> Int {
        button == 3 ? -1 : (button == 4 ? 1 : 0)
    }

    static func install() {
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.otherMouseDown, .scrollWheel, .swipe]) { event in
            let taken = MainActor.assumeIsolated { event.window.map { handle(event, in: $0) } ?? false }
            return taken ? nil : event
        }
    }

    /// Whether the event, on its way to this window, was a navigation
    /// gesture, and so is nobody else's.
    static func handle(_ event: NSEvent, in window: NSWindow) -> Bool {
        guard window.identifier?.rawValue.hasPrefix("main") == true,
              window.attachedSheet == nil, !QuickOpen.shared.isOpen else {
            return false
        }
        switch event.type {
        case .otherMouseDown:
            return go(direction(button: event.buttonNumber))
        case .swipe:
            // Three fingers, where System Settings says so. As in Safari.
            return event.deltaX == 0 ? false : go(event.deltaX > 0 ? -1 : 1)
        case .scrollWheel:
            return scrolled(event, in: window)
        default:
            return false
        }
    }

    @discardableResult
    private static func go(_ way: Int) -> Bool {
        if way < 0 { Navigator.shared.back() } else if way > 0 { Navigator.shared.forward() }
        return way != 0
    }

    private static func scrolled(_ event: NSEvent, in window: NSWindow) -> Bool {
        // The glide after a swipe: swallowed with it.
        let phase = event.phase
        if phase.isEmpty {
            let momentum = event.momentumPhase
            if momentum.isEmpty { swallowing = false }
            return swallowing && !momentum.isEmpty
        }
        if phase.contains(.began) || phase.contains(.mayBegin) {
            tracker = SwipeTracker()
            swallowing = false
        }
        // Once the gesture belongs to the scroll view, let AppKit handle
        // every remaining event, including its native momentum.
        guard tracker.verdict != .scrolling else { return false }
        if phase.contains(.changed) || phase.contains(.began) {
            tracker.add(dx: event.scrollingDeltaX, dy: event.scrollingDeltaY) { way in
                NSEvent.isSwipeTrackingFromScrollEventsEnabled
                    && (way < 0 ? Navigator.shared.canGoBack : Navigator.shared.canGoForward)
                    && !scrollsSideways(at: event.locationInWindow, in: window, way: way)
            }
        }
        guard case .swiping(let way) = tracker.verdict else { return false }
        let swipe = SwipeNavigation.shared
        swallowing = true
        if phase.contains(.ended) {
            let armed = tracker.armed
            tracker = SwipeTracker()
            swipe.direction = 0
            swipe.progress = 0
            if armed { go(way) }
        } else if phase.contains(.cancelled) {
            tracker = SwipeTracker()
            swipe.direction = 0
            swipe.progress = 0
        } else {
            if swipe.direction != way { swipe.direction = way }
            // The mark moves in steps: a published value per event would
            // redraw it more often than it can be seen to move.
            let shown = (tracker.progress * 50).rounded() / 50
            if swipe.progress != shown { swipe.progress = shown }
        }
        return true
    }

    /// Whether something under the pointer still scrolls the way the fingers
    /// go: a wide table or chart is scrolled to its edge before a swipe on it
    /// leaves the screen.
    private static func scrollsSideways(at point: NSPoint, in window: NSWindow, way: Int) -> Bool {
        guard let content = window.contentView else { return false }
        var view = content.hitTest(content.superview?.convert(point, from: nil) ?? point)
        while let current = view {
            if let scroll = current as? NSScrollView, let document = scroll.documentView {
                let visible = scroll.contentView.bounds
                let room = document.frame.width - visible.width
                if room > 1 {
                    let left = visible.minX - document.frame.minX
                    if way < 0 ? left > 0.5 : left < room - 0.5 { return true }
                }
            }
            view = current.superview
        }
        return false
    }
}

/// The mark that comes in from the edge of the page while a swipe is under
/// way: an arrow that fills once letting go will go back or forward.
struct SwipeIndicator: View {
    @ObservedObject private var swipe = SwipeNavigation.shared
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let back = swipe.direction < 0
        let armed = swipe.progress >= 1
        ZStack(alignment: back ? .leading : .trailing) {
            Color.clear
            if swipe.direction != 0 {
                Image(systemName: back ? "chevron.left" : "chevron.right")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(armed ? Theme.paper : Theme.ink)
                    .frame(width: 38, height: 38)
                    .background(Circle().fill(armed ? Theme.accent : Theme.canvas))
                    .overlay(Circle().stroke(armed ? Theme.accent : Theme.line))
                    .shadow(color: .black.opacity(0.12), radius: 8, y: 2)
                    .scaleEffect(armed ? 1.08 : 1)
                    .opacity(min(1, swipe.progress * 2.5))
                    .offset(x: (back ? 1 : -1) * (reduceMotion ? 16 : -42 + 58 * swipe.progress))
                    .animation(.easeOut(duration: 0.12), value: armed)
                    .accessibilityHidden(true)
            }
        }
        // It comes in from the edge of the page, not from over the sidebar.
        .clipped()
        .allowsHitTesting(false)
    }
}

/// The three live meters at the foot of the sidebar: SwiftUI draws the labels
/// and tracks, the surface's Metal layer the bars and percentages.
private struct SidebarMeters: View {
    var body: some View {
        LiveSurface {
            VStack(alignment: .leading, spacing: 8) {
                Hairline()
                MiniMeter(label: "CPU", tint: Theme.accent) { $0.s.cpu.total }
                MiniMeter(label: "RAM", tint: Theme.info) { $0.s.memory.usedFraction }
                MiniMeter(label: "DISK", tint: Theme.warning) { $0.s.disk.usedFraction }
            }
        }
    }
}

private struct MiniMeter: View {
    let label: String
    let tint: Color
    let value: LiveValue<Double>

    var body: some View {
        HStack(spacing: 8) {
            Text(label)
                .font(Type.mono(9, weight: .semibold))
                .foregroundStyle(Theme.faint)
                .frame(width: 32, alignment: .leading)
            Capsule().fill(Theme.line)
                .frame(height: 5)
                .overlay { LiveSlot(content: .meter(tint: { [tint] _ in tint }, value: value)) }
            LiveText(.mono(9), color: { _ in Theme.muted }, width: .fixed(34), align: .trailing, label: label) { [value] in
                String(format: "%3.0f%%", value($0) * 100)
            }
        }
    }
}

/// Bottom strip with live numbers on every screen. One slot: which readings
/// fit is decided when a frame is drawn, since it depends on their widths.
private struct LiveStatusStrip: View {
    @EnvironmentObject private var activity: ActivityLog

    var body: some View {
        LiveSurface {
            LiveSlot(content: .strip(LiveStripSpec(
                last: activity.entries.first.map { "LAST: \($0.title) · \(Format.bytes($0.bytes))" },
                freedLong: "FREED TOTAL \(Format.bytes(activity.totalFreed))",
                freedShort: "FREED \(Format.bytes(activity.totalFreed))"
            )))
        }
        .padding(.horizontal, 20)
        .frame(height: 28 * max(1, Type.scale))
        .background(Theme.canvas)
        .overlay(alignment: .top) { Hairline() }
    }
}

// MARK: - Toasts

@MainActor
final class ToastCenter: ObservableObject {
    static let shared = ToastCenter()

    struct Toast: Identifiable, Equatable {
        let id = UUID()
        let text: String
        let isError: Bool
    }

    @Published var current: Toast?

    func show(_ text: String, error: Bool = false) {
        let toast = Toast(text: text, isError: error)
        current = toast
        Task { @MainActor in
            try? await Task.sleep(nanoseconds: 3_500_000_000)
            if current == toast { current = nil }
        }
    }
}

private struct ToastOverlay: View {
    @ObservedObject private var toasts = ToastCenter.shared
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack(alignment: .top) {
            if let toast = toasts.current {
                HStack(spacing: 8) {
                    Image(systemName: toast.isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                        .foregroundStyle(toast.isError ? Theme.danger : Theme.success)
                    Text(toast.text)
                        .font(Type.text(12, weight: .medium))
                        .foregroundStyle(Theme.ink)
                        .lineLimit(2)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 9)
                .background(RoundedRectangle(cornerRadius: 9).fill(Theme.canvas).shadow(color: .black.opacity(0.15), radius: 10, y: 3))
                .overlay(RoundedRectangle(cornerRadius: 9).stroke(Theme.line))
                .padding(.top, 14)
                .transition(.move(edge: .top).combined(with: .opacity))
                .onTapGesture { toasts.current = nil }
            }
        }
        // The toast used to appear and vanish with the data change, unanimated.
        .animation(
            reduceMotion ? .easeOut(duration: 0.12) : .spring(response: 0.32, dampingFraction: 0.86),
            value: toasts.current
        )
    }
}
