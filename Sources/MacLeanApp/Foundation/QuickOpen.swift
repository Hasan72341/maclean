import AppKit
import SwiftUI

/// The search that opens any screen by name (⌘K).
///
/// Most of MacLean's screens are a row on a section's first screen or on a
/// page under it. Finding one meant knowing its section and scrolling for the
/// row; this finds it from a few letters, wherever it lives.
@MainActor
final class QuickOpen: ObservableObject {
    static let shared = QuickOpen()

    @Published private(set) var isOpen = false
    @Published var query = "" {
        didSet { if query != oldValue { refresh() } }
    }
    /// What is listed, and which row Return opens.
    @Published private(set) var results: [NavDestination] = []
    @Published private(set) var selected = 0
    /// How many of the first rows are places the window was at; the rest of
    /// an unfiltered list are the sections.
    @Published private(set) var recentCount = 0
    private var keys: Any?
    /// When an arrow key last moved the selection. The list scrolls under a
    /// pointer that has not moved, and that must not take the selection back.
    private var keyedAt: TimeInterval = 0

    /// Before anything is typed: where the window has been, then the
    /// sections. After: what matches.
    nonisolated static func rows(for query: String, recents: [NavDestination]) -> (rows: [NavDestination], recentCount: Int) {
        guard NavCatalog.words(query).isEmpty else { return (NavCatalog.search(query), 0) }
        let sections = NavCatalog.all.filter { $0.route == nil && !recents.contains($0) }
        return (recents + sections, recents.count)
    }

    /// A short spring, or a plain fade when the system asks for less motion.
    static var animation: Animation {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
            ? .easeOut(duration: 0.1)
            : .spring(response: 0.28, dampingFraction: 0.9)
    }

    func open(with text: String = "") {
        query = text
        refresh()
        guard !isOpen else { return }
        withAnimation(Self.animation) { isOpen = true }
        // The text field has the keyboard, and would use these keys itself.
        keys = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            let code = event.keyCode
            let handled = MainActor.assumeIsolated { self?.key(code) ?? false }
            return handled ? nil : event
        }
    }

    func close() {
        guard isOpen else { return }
        withAnimation(Self.animation) { isOpen = false }
        if let keys { NSEvent.removeMonitor(keys) }
        keys = nil
    }

    func toggle() {
        if isOpen { close() } else { open() }
    }

    func select(_ index: Int) {
        guard results.indices.contains(index), index != selected else { return }
        selected = index
    }

    /// The pointer came to rest on a row.
    func point(at index: Int) {
        guard ProcessInfo.processInfo.systemUptime - keyedAt > 0.25 else { return }
        select(index)
    }

    /// Opens the selected row, or the one given.
    func choose(_ destination: NavDestination? = nil) {
        guard let target = destination ?? (results.indices.contains(selected) ? results[selected] : nil) else { return }
        close()
        Navigator.shared.open(target)
    }

    /// Down, up, Return and Escape; anything else is the text field's.
    private func key(_ code: UInt16) -> Bool {
        guard isOpen else { return false }
        keyedAt = ProcessInfo.processInfo.systemUptime
        switch code {
        case 125: select(min(results.count - 1, selected + 1))
        case 126: select(max(0, selected - 1))
        case 36, 76: choose()
        case 53: close()
        default: return false
        }
        return true
    }

    private func refresh() {
        let listed = Self.rows(for: query, recents: Navigator.shared.recents())
        results = listed.rows
        recentCount = listed.recentCount
        selected = 0
    }
}

/// The search panel, over the whole window while it is open.
struct QuickOpenOverlay: View {
    @ObservedObject private var quick = QuickOpen.shared
    @FocusState private var typing: Bool

    private static let rowHeight: CGFloat = 38
    private static let headerHeight: CGFloat = 24

    var body: some View {
        ZStack(alignment: .top) {
            if quick.isOpen {
                // The dimming fades; the panel itself lifts in, so the eye
                // follows the place it will type rather than the whole window.
                Color.black.opacity(0.32)
                    .contentShape(Rectangle())
                    .onTapGesture { quick.close() }
                    .transition(.opacity)
                panel
                    .frame(maxWidth: 560)
                    .padding(.horizontal, 40)
                    .padding(.top, 76)
                    .transition(
                        .opacity
                            .combined(with: .scale(scale: 0.98, anchor: .top))
                            .combined(with: .offset(y: -8))
                    )
            }
        }
    }

    private var panel: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "magnifyingglass")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(Theme.muted)
                TextField("Search every screen and tool", text: $quick.query)
                    .textFieldStyle(.plain)
                    .font(Type.text(15))
                    .foregroundStyle(Theme.ink)
                    .focused($typing)
                KeyCap("esc")
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 13)
            Hairline()
            if quick.results.isEmpty {
                Text("No screen matches “\(quick.query)”")
                    .font(Type.text(12))
                    .foregroundStyle(Theme.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
            } else {
                list
            }
            Hairline()
            HStack(spacing: 14) {
                hint("↑ ↓", "move")
                hint("↩", "open")
                Spacer()
                Text("\(NavCatalog.all.count) screens")
                    .font(Type.mono(9))
                    .foregroundStyle(Theme.faint)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
        }
        .background(RoundedRectangle(cornerRadius: 12).fill(Theme.canvas))
        .overlay(RoundedRectangle(cornerRadius: 12).stroke(Theme.lineStrong))
        .shadow(color: .black.opacity(0.35), radius: 28, y: 12)
        .onAppear { DispatchQueue.main.async { typing = true } }
    }

    private var list: some View {
        let unfiltered = NavCatalog.words(quick.query).isEmpty
        let headers = unfiltered ? (quick.recentCount > 0 ? 2 : 1) : 0
        let height = CGFloat(quick.results.count) * (Self.rowHeight + 2) + CGFloat(headers) * Self.headerHeight + 12
        return ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 2) {
                    ForEach(Array(quick.results.enumerated()), id: \.element.id) { index, destination in
                        if unfiltered, index == 0, quick.recentCount > 0 { header("Recent") }
                        if unfiltered, index == quick.recentCount { header("Sections") }
                        QuickOpenRow(destination: destination, selected: index == quick.selected) {
                            quick.choose(destination)
                        } hover: {
                            quick.point(at: index)
                        }
                        .frame(height: Self.rowHeight)
                        .id(index)
                    }
                }
                .padding(6)
            }
            .frame(height: min(398, height))
            .onChange(of: quick.selected) { index in proxy.scrollTo(index) }
        }
    }

    private func header(_ text: String) -> some View {
        Text(text.uppercased())
            .font(Type.label)
            .tracking(1.1)
            .foregroundStyle(Theme.faint)
            .padding(.horizontal, 10)
            .frame(height: Self.headerHeight - 2, alignment: .bottomLeading)
    }

    private func hint(_ key: String, _ what: String) -> some View {
        HStack(spacing: 5) {
            Text(key).font(Type.mono(10, weight: .semibold)).foregroundStyle(Theme.muted)
            Text(what).font(Type.text(10)).foregroundStyle(Theme.faint)
        }
    }
}

private struct QuickOpenRow: View {
    let destination: NavDestination
    let selected: Bool
    let action: () -> Void
    let hover: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: destination.icon)
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(selected ? Theme.accent : Theme.muted)
                    .frame(width: 26, height: 26)
                    .background(RoundedRectangle(cornerRadius: 6).fill(selected ? Theme.accent.opacity(0.14) : Theme.line.opacity(0.5)))
                Text(destination.title)
                    .font(Type.text(13, weight: selected ? .semibold : .regular))
                    .foregroundStyle(Theme.ink)
                    .lineLimit(1)
                Spacer(minLength: 8)
                Text(destination.place.uppercased())
                    .font(Type.mono(9, weight: .semibold))
                    .tracking(0.8)
                    .foregroundStyle(Theme.faint)
                    .lineLimit(1)
                if selected {
                    Text("↩").font(Type.mono(11, weight: .semibold)).foregroundStyle(Theme.accent)
                }
            }
            .padding(.horizontal, 8)
            .frame(maxHeight: .infinity)
            .background(RoundedRectangle(cornerRadius: 8).fill(selected ? Theme.accent.opacity(0.12) : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { if $0 { hover() } }
        .accessibilityLabel("\(destination.title), \(destination.place)")
    }
}

/// A key as it is printed on the keyboard.
struct KeyCap: View {
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(Type.mono(9, weight: .semibold))
            .foregroundStyle(Theme.muted)
            .padding(.horizontal, 5)
            .padding(.vertical, 2)
            .background(RoundedRectangle(cornerRadius: 4).fill(Theme.paper))
            .overlay(RoundedRectangle(cornerRadius: 4).stroke(Theme.line))
    }
}
