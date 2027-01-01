import AppKit
import SwiftUI

/// The one shape of the app: a smooth rounded box whose corners follow its
/// size, so a badge, a button and a card belong together and nothing nested
/// looks rounder than what holds it. Bars come out with round ends.
struct Box: InsettableShape {
    /// The largest radius, which cards have.
    var most: CGFloat = 16
    var inset: CGFloat = 0

    static func radius(_ size: CGSize, most: CGFloat = 16) -> CGFloat {
        let side = min(size.width, size.height)
        return side <= 10 ? side / 2 : min(most, side * 0.3)
    }

    func path(in rect: CGRect) -> Path {
        let radius = max(0, Self.radius(rect.size, most: most) - inset)
        return RoundedRectangle(cornerRadius: radius, style: .continuous).path(in: rect.insetBy(dx: inset, dy: inset))
    }

    func inset(by amount: CGFloat) -> Box { Box(most: most, inset: inset + amount) }
}

/// The ground of a card: lifted off the page by a soft shadow in light, by a
/// lighter face with a lit edge in dark.
struct CardGround: View {
    var radius: CGFloat = 16
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let dark = scheme == .dark
        Box(most: radius)
            .fill(Theme.canvas)
            .shadow(color: .black.opacity(dark ? 0 : 0.06), radius: 10, y: 3)
            .overlay {
                Box(most: radius).strokeBorder(
                    LinearGradient(
                        colors: dark ? [.white.opacity(0.11), .white.opacity(0.03)] : [.black.opacity(0.05), .black.opacity(0.08)],
                        startPoint: .top, endPoint: .bottom
                    ),
                    lineWidth: 1
                )
            }
    }
}

/// What floats over the page: Liquid Glass where the system has it, a blurred
/// material where it does not.
struct Floating: ViewModifier {
    var radius: CGFloat = 18

    func body(content: Content) -> some View {
        if #available(macOS 26.0, *) {
            // Glass alone lets text below show through the text on it.
            content
                .background(RoundedRectangle(cornerRadius: radius, style: .continuous).fill(Theme.canvas.opacity(0.84)))
                .glassEffect(.regular, in: RoundedRectangle(cornerRadius: radius, style: .continuous))
                .shadow(color: .black.opacity(0.12), radius: 16, y: 5)
        } else {
            content
                .background(RoundedRectangle(cornerRadius: radius, style: .continuous).fill(.thickMaterial))
                .overlay(RoundedRectangle(cornerRadius: radius, style: .continuous).strokeBorder(Theme.line))
                .shadow(color: .black.opacity(0.18), radius: 18, y: 6)
        }
    }
}

/// The system's own sidebar material, with the desktop behind it showing through.
struct SidebarMaterial: NSViewRepresentable {
    func makeNSView(context: Context) -> NSVisualEffectView {
        let view = NSVisualEffectView()
        view.material = .sidebar
        view.blendingMode = .behindWindow
        view.state = .followsWindowActiveState
        return view
    }

    func updateNSView(_ view: NSVisualEffectView, context: Context) {}
}
