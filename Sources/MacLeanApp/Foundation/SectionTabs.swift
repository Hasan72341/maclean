import SwiftUI

/// The main pages of a section, side by side under its title. The sidebar says
/// which part of the app is open, this row which page of it. All of them are
/// in sight: what does not fit in one line stands in the next.
struct SectionTabs: View {
    @EnvironmentObject private var nav: Navigator

    var body: some View {
        let section = nav.section
        let current = Self.current(in: nav.location)
        WrapRow(spacing: 2) {
            SectionTab(title: "Overview", selected: current == nil) { nav.popToRoot() }
            ForEach(NavCatalog.pinned(in: section)) { page in
                SectionTab(title: page.title, selected: current == page) { nav.open(page) }
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Pages of \(section.title)")
    }

    /// The tab that is open: the one the screen was reached from, else the one
    /// it belongs to. Nil for the section's own first screen.
    static func current(in location: Navigator.Location) -> NavDestination? {
        let pages = location.path.compactMap { NavCatalog.destination(for: $0) }.filter { $0.section == location.section }
        return pages.last(where: \.pinned)
            ?? pages.last(where: { $0.under != nil })?.under.flatMap { NavCatalog.destination(for: $0) }
    }
}

/// Views of their own width in a line that goes on below when it is full.
struct WrapRow: Layout {
    var spacing: CGFloat = 8
    var lineSpacing: CGFloat = 4

    /// Where each view stands, and how large the whole is.
    static func arrange(_ sizes: [CGSize], width: CGFloat, spacing: CGFloat, lineSpacing: CGFloat) -> (origins: [CGPoint], size: CGSize) {
        var origins: [CGPoint] = []
        var x: CGFloat = 0, y: CGFloat = 0, line: CGFloat = 0, widest: CGFloat = 0
        for size in sizes {
            if x > 0, x + size.width > width {
                x = 0
                y += line + lineSpacing
                line = 0
            }
            origins.append(CGPoint(x: x, y: y))
            widest = max(widest, x + size.width)
            x += size.width + spacing
            line = max(line, size.height)
        }
        return (origins, CGSize(width: widest, height: y + line))
    }

    private func arrange(_ subviews: Subviews, width: CGFloat?) -> (origins: [CGPoint], size: CGSize) {
        Self.arrange(subviews.map { $0.sizeThatFits(.unspecified) }, width: width ?? .infinity, spacing: spacing, lineSpacing: lineSpacing)
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(subviews, width: proposal.width).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (view, origin) in zip(subviews, arrange(subviews, width: bounds.width).origins) {
            view.place(at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y), proposal: .unspecified)
        }
    }
}

private struct SectionTab: View {
    static var height: CGFloat { 28 * max(1, Type.scale) }

    let title: String
    let selected: Bool
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Text(title)
                .font(Type.text(12.5, weight: selected ? .semibold : .medium))
                .foregroundStyle(selected || hovering ? Theme.ink : Theme.muted)
                .lineLimit(1)
                .padding(.horizontal, 11)
                .frame(height: Self.height)
                .background(Capsule().fill(selected ? Theme.accent.opacity(0.16) : (hovering ? Theme.hover : .clear)))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .fixedSize()
        .onHover { hovering = $0 }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
