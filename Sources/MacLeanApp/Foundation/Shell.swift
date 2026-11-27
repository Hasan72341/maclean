import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Window chrome: sidebar + routed detail + live status strip.
struct RootShell: View {
    var smoke = false
    @StateObject private var nav = Navigator.shared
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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.openWindow) private var openWindow

    /// Screens enter with a short rise and fade rather than a full-width
    /// slide: moving the whole screen dragged its Metal surfaces along and
    /// made navigation feel heavy. Only opacity and translation animate, so
    /// the transition stays on the GPU and the layout is left alone.
    private var routeTransition: AnyTransition {
        guard !reduceMotion else { return .opacity }
        return .asymmetric(
            insertion: .opacity.combined(with: .offset(y: 6)),
            removal: .opacity
        )
    }

    private var routeAnimation: Animation {
        reduceMotion ? .easeOut(duration: 0.1) : .spring(response: 0.24, dampingFraction: 0.92)
    }

    private var sectionAnimation: Animation {
        reduceMotion ? .easeOut(duration: 0.12) : .easeOut(duration: 0.16)
    }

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
                ZStack {
                    if let top = nav.path.last {
                        // A view of its own for every place: two screens at
                        // the same depth (two pages picked in the sidebar)
                        // must not share one's state.
                        RouteView(route: top)
                            .id(nav.path)
                            .transition(routeTransition)
                    } else {
                        SectionRootView(section: nav.section)
                            .id(nav.section)
                            .transition(.opacity)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .bottom) { SelectionDockView() }
                .animation(routeAnimation, value: nav.path)
                .animation(sectionAnimation, value: nav.section)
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
        .onDrop(of: [UTType.fileURL], isTargeted: $dropActive, perform: handleDrop)
        .overlay { if dropActive { DropOverlay() } }
    }

    /// A dropped app bundle opens the same review screen as the Finder
    /// service and the maclean:// link. Nothing is removed here.
    private func handleDrop(_ providers: [NSItemProvider]) -> Bool {
        guard let provider = providers.first(where: {
            $0.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier)
        }) else { return false }
        provider.loadItem(forTypeIdentifier: UTType.fileURL.identifier, options: nil) { item, _ in
            var url: URL?
            if let data = item as? Data, let text = String(data: data, encoding: .utf8) {
                url = URL(string: text)
            } else if let nsurl = item as? NSURL {
                url = nsurl as URL
            } else if let text = item as? String {
                url = URL(string: text)
            }
            guard let url else { return }
            Task { @MainActor in
                let appURL = url.standardizedFileURL
                guard MacLeanAppDelegate.isApplication(appURL) else {
                    ToastCenter.shared.show("Drop an application bundle to uninstall.", error: true)
                    return
                }
                Navigator.shared.go(.apps, .apps(.uninstallPlan(appURL.path)))
                MenuBarPanel.showMainWindow()
            }
        }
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
                Text("Review every file and size before anything moves to the Trash.")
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
                .animation(.spring(response: 0.32, dampingFraction: 0.86), value: nav.section)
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

/// Back and forward from a mouse's side buttons. Trackpad swipes are not
/// intercepted: the system gesture fought the app's own transition and felt
/// laggy. The buttons, ⌘[ / ⌘], and the trail remain.
@MainActor
enum NavigationGestures {
    private static var monitor: Any?

    /// Which way a mouse button goes: -1 back, 1 forward, 0 neither.
    nonisolated static func direction(button: Int) -> Int {
        button == 3 ? -1 : (button == 4 ? 1 : 0)
    }

    static func install() {
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: [.otherMouseDown]) { event in
            let inMain = event.window?.identifier?.rawValue.hasPrefix("main") == true
            let way = direction(button: event.buttonNumber)
            guard inMain, way != 0 else { return event }
            MainActor.assumeIsolated {
                if way < 0 { Navigator.shared.back() } else { Navigator.shared.forward() }
            }
            return nil
        }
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
