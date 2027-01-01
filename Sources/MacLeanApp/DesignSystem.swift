import AppKit
import SwiftUI

/// Ink on paper, and three colours with one job each.
///
/// Red is an alarm, a failure, or what will be deleted. Green is healthy,
/// safe, free or done. Blue is activity, the place you are in, the thing to
/// press, and what is worth a look. Each has a second, softer shade for the
/// step below it. Red never names a line or a part of a chart.
enum Theme {
    static let paper = dynamic(light: 0xF4F5F7, dark: 0x0E0F12)
    /// The ground of tiles, cards and hovered rows.
    static let canvas = dynamic(light: 0xFFFFFF, dark: 0x1A1C21)
    static let ink = dynamic(light: 0x111317, dark: 0xF4F5F7)
    static let muted = dynamic(light: 0x575C66, dark: 0xA2A7B0)
    static let faint = dynamic(light: 0x5E636D, dark: 0x8D929C)
    static let line = dynamic(light: 0xE2E4E9, dark: 0x2C2F36)
    /// The ground of quiet buttons and fields, on the page or on a card.
    static let fill = ink.opacity(0.07)
    /// What lies under the pointer.
    static let hover = ink.opacity(0.05)
    static let lineStrong = dynamic(light: 0x8A8F99, dark: 0x6A6F79)
    /// The red of fills: checked boxes, the delete button, the lit part of a tile.
    static let red = dynamic(light: 0xE0061B, dark: 0xE0061B)
    /// Text and marks on `red` and `blue`.
    static let onRed = dynamic(light: 0xFFFFFF, dark: 0xFFFFFF)
    /// The same red for text, which needs more contrast with the page.
    static let danger = dynamic(light: 0xD00318, dark: 0xFF4450)
    /// Softer red: not in order, but no alarm yet.
    static let warning = dynamic(light: 0xC23B46, dark: 0xFF8A90)
    /// The blue of fills: the button a screen is for, the chosen section.
    static let blue = dynamic(light: 0x1F5FE0, dark: 0x2F6BF0)
    /// The same blue for text, icons and lines.
    static let accent = dynamic(light: 0x1F5FE0, dark: 0x5C94FF)
    /// Worth a look before you decide. Nothing is wrong.
    static let look = accent
    /// Softer blue, for what stands beside `accent`.
    static let info = dynamic(light: 0x3A6FB8, dark: 0x9DC0FF)
    static let success = dynamic(light: 0x0B7A3B, dark: 0x35C46F)
    /// The second line of a chart, beside a blue one.
    static let second = dynamic(light: 0x12914A, dark: 0x22B35E)

    /// A count of failures: red once there is one, quiet at zero.
    static func failures(_ count: Int) -> Color { count > 0 ? danger : muted }

    /// How full or busy something is, 0 to 1: green, blue from 60%, red from 85%.
    static func load(_ fraction: Double) -> Color {
        fraction >= 0.85 ? danger : (fraction >= 0.6 ? accent : success)
    }

    /// `load` at full strength, for the free space in the sidebar: one large
    /// figure and its bar on `raised`.
    static func vividLoad(_ fraction: Double) -> Color {
        fraction >= 0.85 ? vividRed : (fraction >= 0.6 ? vividBlue : vividGreen)
    }

    private static let vividRed = dynamic(light: 0xE8001C, dark: 0xFF3040)
    private static let vividBlue = dynamic(light: 0x1A5CFF, dark: 0x4D8DFF)
    private static let vividGreen = dynamic(light: 0x008A3E, dark: 0x1FE07A)
    /// A solid ground on the sidebar's glass, which would grey the colours on it.
    static let raised = dynamic(light: 0xFFFFFF, dark: 0x22252C)
    static let raisedLine = dynamic(light: 0xE2E4E9, dark: 0x3A3E48)

    /// macOS's own memory pressure level: 1 normal, 2 warning, 4 critical.
    static func pressure(_ level: Int) -> Color {
        level >= 4 ? danger : (level >= 2 ? warning : success)
    }

    /// A health score, 0 to 100: green from 80, blue from 55, red below.
    static func health(_ score: Int) -> Color {
        score >= 80 ? success : (score >= 55 ? accent : danger)
    }

    /// The colour a chart draws in: blue where it would have been plain ink.
    static func lead(_ tint: Color) -> Color { tint == ink ? accent : tint }

    /// Parts of a chart, in this order: blue and green by turns, so that
    /// neighbours can be told apart without colour vision too. No red.
    static let ramp: [Color] = [
        dynamic(light: 0x1F5FE0, dark: 0x3D7BFF),
        dynamic(light: 0x12914A, dark: 0x22B35E),
        dynamic(light: 0x5B92F2, dark: 0x6795F5),
        dynamic(light: 0x43B071, dark: 0x1C8A4A),
        dynamic(light: 0x2B55B5, dark: 0x2F62D6),
        dynamic(light: 0x1D7F47, dark: 0x37A866),
    ]

    /// Ink or paper, whichever can be read on `color`.
    static func readable(on color: Color) -> Color {
        let ground = NSColor(color)
        return Color(nsColor: NSColor(name: nil) { appearance in
            var light = true
            appearance.performAsCurrentDrawingAppearance {
                guard let c = ground.usingColorSpace(.sRGB) else { return }
                light = 0.299 * c.redComponent + 0.587 * c.greenComponent + 0.114 * c.blueComponent > 0.52
            }
            return light ? Theme.color(0x0A0A0A) : Theme.color(0xFFFFFF)
        })
    }

    private static func color(_ hex: UInt32) -> NSColor {
        NSColor(
            srgbRed: CGFloat((hex >> 16) & 0xFF) / 255,
            green: CGFloat((hex >> 8) & 0xFF) / 255,
            blue: CGFloat(hex & 0xFF) / 255,
            alpha: 1
        )
    }

    private static func dynamic(light: UInt32, dark: UInt32) -> Color {
        Color(nsColor: NSColor(name: nil) { appearance in
            let isDark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            return color(isDark ? dark : light)
        })
    }
}

/// Host Grotesk, the one typeface of the interface, read from the app's own
/// resources. Where the file cannot be found the system font stands in.
enum Typeface {
    private static let bundleName = "maclean_MacLeanApp.bundle"

    static let available: Bool = {
        let places = [Bundle.main.resourceURL, Bundle.main.bundleURL, Bundle.main.executableURL?.deletingLastPathComponent()]
        for place in places.compactMap({ $0 }) {
            let file = place.appendingPathComponent(bundleName).appendingPathComponent("Resources/Fonts/HostGrotesk.ttf")
            guard FileManager.default.fileExists(atPath: file.path) else { continue }
            CTFontManagerRegisterFontsForURL(file as CFURL, .process, nil)
            return NSFont(name: "HostGrotesk-Regular", size: 12) != nil
        }
        return false
    }()

    private static func name(_ weight: NSFont.Weight) -> String {
        switch weight.rawValue {
        case ..<NSFont.Weight.medium.rawValue: return "HostGrotesk-Regular"
        case ..<NSFont.Weight.semibold.rawValue: return "HostGrotesk-Medium"
        case ..<NSFont.Weight.bold.rawValue: return "HostGrotesk-SemiBold"
        case ..<NSFont.Weight.heavy.rawValue: return "HostGrotesk-Bold"
        default: return "HostGrotesk-ExtraBold"
        }
    }

    static func nsFont(_ size: CGFloat, _ weight: NSFont.Weight) -> NSFont {
        (available ? NSFont(name: name(weight), size: size) : nil) ?? .systemFont(ofSize: size, weight: weight)
    }

    static func font(_ size: CGFloat, _ weight: Font.Weight) -> Font {
        available ? .custom(name(weight.nsWeight), fixedSize: size) : .system(size: size, weight: weight)
    }
}

private extension Font.Weight {
    var nsWeight: NSFont.Weight {
        switch self {
        case .medium: return .medium
        case .semibold: return .semibold
        case .bold: return .bold
        case .heavy, .black: return .heavy
        default: return .regular
        }
    }
}

enum Type {
    /// Interface size multiplier (Settings › General › Interface size).
    static var scale: CGFloat { InterfaceScale.current }
    /// Nothing is set smaller than this before the interface size is applied.
    static let smallest: CGFloat = 11

    static func display(_ size: CGFloat, weight: Font.Weight = .bold) -> Font {
        Typeface.font(size * scale, weight)
    }

    static func text(_ size: CGFloat = 14, weight: Font.Weight = .regular) -> Font {
        Typeface.font(max(smallest, size) * scale, weight)
    }

    /// Amounts, counts and times. The typeface's figures are all one width,
    /// so a changing number does not shuffle sideways.
    static func number(_ size: CGFloat = 12, weight: Font.Weight = .regular) -> Font {
        text(size, weight: weight)
    }

    /// Paths, commands and their output. Nothing else.
    static func mono(_ size: CGFloat = 11, weight: Font.Weight = .regular) -> Font {
        .system(size: max(10.5, size) * scale, weight: weight, design: .monospaced)
    }

    static var label: Font { text(12, weight: .semibold) }
}

enum Metric {
    static let sidebarWidth: CGFloat = 252
    static let pagePadding: CGFloat = 40
    static let contentMaxWidth: CGFloat = 1_180
    static let panelPadding: CGFloat = 24
    static let sectionGap: CGFloat = 28
}

struct EditorialButtonStyle: ButtonStyle {
    enum Kind {
        case primary
        case secondary
        case ghost
        case destructive
        case inline
        case inlineDanger
    }

    var kind: Kind = .secondary
    /// The one action a screen is for.
    var large = false

    func makeBody(configuration: Configuration) -> some View {
        EditorialButtonBody(configuration: configuration, style: self)
    }

    fileprivate var isInline: Bool {
        kind == .inline || kind == .ghost || kind == .inlineDanger
    }

    fileprivate var foreground: Color {
        switch kind {
        case .primary: return Theme.onRed
        case .destructive: return Theme.onRed
        case .secondary: return Theme.ink
        case .ghost: return Theme.muted
        case .inline: return Theme.accent
        case .inlineDanger: return Theme.danger
        }
    }

    fileprivate var background: Color {
        switch kind {
        case .primary: return Theme.blue
        case .destructive: return Theme.red
        case .secondary: return Theme.fill
        case .ghost, .inline, .inlineDanger: return .clear
        }
    }

}

/// Disabled buttons drop their fill and fall back to a faint outline, so an
/// unavailable primary action never reads as the call to action.
private struct EditorialButtonBody: View {
    let configuration: ButtonStyleConfiguration
    let style: EditorialButtonStyle
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        configuration.label
            .font(Type.text(style.large ? 16 : 13, weight: .semibold))
            .lineLimit(1)
            .foregroundStyle(isEnabled ? style.foreground : Theme.faint)
            .padding(.horizontal, style.isInline ? 0 : (style.large ? 24 : 14))
            .padding(.vertical, style.isInline ? 2 : (style.large ? 13 : 7))
            .background {
                if !style.isInline {
                    Capsule().fill(isEnabled ? style.background : Theme.hover)
                }
            }
            .opacity(configuration.isPressed ? 0.7 : 1)
            .scaleEffect(configuration.isPressed && !style.isInline ? 0.98 : 1)
            .contentShape(Rectangle())
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
            .animation(.easeOut(duration: 0.15), value: isEnabled)
    }
}

struct EditorialToggleStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack(spacing: 9) {
                ZStack {
                    Box()
                        .stroke(Theme.lineStrong, lineWidth: 1)
                        .frame(width: 14, height: 14)
                    if configuration.isOn {
                        Box()
                            .fill(Theme.accent)
                            .frame(width: 8, height: 8)
                    }
                }
                configuration.label
                    .font(Type.text(12))
                    .foregroundStyle(Theme.ink)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityValue(configuration.isOn ? "On" : "Off")
    }
}

struct EditorialTextFieldStyle: TextFieldStyle {
    func _body(configuration: TextField<Self._Label>) -> some View {
        configuration
            .textFieldStyle(.plain)
            .font(Type.text(13))
            .foregroundStyle(Theme.ink)
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
            .background(Box().fill(Theme.fill))
    }
}

/// The app's menu selector: the current value in the same hand as the rest of
/// the interface, with a check on the chosen row and a hover that says it can
/// be opened. Label and control sit side by side where they fit and stack in
/// a narrow window.
struct EditorialPicker<T: Hashable>: View {
    let label: String
    @Binding var selection: T
    let options: [T]
    let title: (T) -> String
    @State private var hovering = false

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 10) { labelView; selector }
            VStack(alignment: .leading, spacing: 6) { labelView; selector }
        }
    }

    private var labelView: some View {
        Text(label)
            .font(Type.label)
            .foregroundStyle(Theme.faint)
            .lineLimit(1)
    }

    private var selector: some View {
        Menu {
            ForEach(options, id: \.self) { option in
                Button {
                    selection = option
                } label: {
                    if option == selection {
                        Label(title(option), systemImage: "checkmark")
                    } else {
                        Text(title(option))
                    }
                }
            }
        } label: {
            HStack(spacing: 7) {
                Text(title(selection))
                    .font(Type.text(12, weight: .medium))
                    .monospacedDigit()
                    .foregroundStyle(Theme.ink)
                    .lineLimit(1)
                Image(systemName: "chevron.up.chevron.down")
                    .font(.system(size: 8, weight: .semibold))
                    .foregroundStyle(hovering ? Theme.accent : Theme.faint)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Box().fill(hovering ? Theme.line.opacity(0.4) : Theme.paper))
            .overlay(Box().stroke(hovering ? Theme.lineStrong : Theme.line))
            .contentShape(Rectangle())
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .onHover { hovering = $0 }
        .animation(.easeOut(duration: 0.14), value: hovering)
        .help("\(label): \(title(selection))")
    }
}

/// A segmented selector in the app's own hand: the chosen segment is a card
/// that slides to the new choice, the labels keep tabular figures so numbers
/// do not jitter, and the whole row shrinks before it overflows.
struct EditorialSegmented<Option: Hashable>: View {
    let options: [Option]
    let title: (Option) -> String
    @Binding var selection: Option
    @Namespace private var namespace
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 2) {
            ForEach(options, id: \.self) { option in
                segment(option)
            }
        }
        .padding(2)
        .background(Box().fill(Theme.paper))
        .overlay(Box().stroke(focused ? Theme.accent.opacity(0.5) : Theme.line))
        .focusable()
        .focused($focused)
        .onMoveCommand { direction in
            switch direction {
            case .left: step(-1)
            case .right: step(+1)
            default: break
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityValue(title(selection))
    }

    private func segment(_ option: Option) -> some View {
        let selected = option == selection
        return Button {
            guard !selected else { return }
            withAnimation(.calm(.spring(response: 0.3, dampingFraction: 0.86))) { selection = option }
            focused = true
        } label: {
            Text(title(option))
                .font(Type.text(12, weight: selected ? .semibold : .regular))
                .monospacedDigit()
                .foregroundStyle(selected ? Theme.ink : Theme.muted)
                .lineLimit(1)
                .minimumScaleFactor(0.8)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .frame(maxWidth: .infinity)
                .background {
                    if selected {
                        Box()
                            .fill(Theme.canvas)
                            .overlay(Box().stroke(Theme.line, lineWidth: 1))
                            .matchedGeometryEffect(id: "segment", in: namespace)
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    private func step(_ delta: Int) {
        guard let index = options.firstIndex(of: selection) else { return }
        let next = min(max(index + delta, 0), options.count - 1)
        guard next != index else { return }
        withAnimation(.calm(.spring(response: 0.28, dampingFraction: 0.88))) { selection = options[next] }
    }
}

extension View {
    func screenContent() -> some View {
        self
            .frame(maxWidth: Metric.contentMaxWidth, alignment: .leading)
            .padding(.horizontal, Metric.pagePadding)
            .padding(.vertical, 36)
            .frame(maxWidth: .infinity, alignment: .topLeading)
    }
}

enum CountFormat {
    static let formatter: NumberFormatter = {
        let formatter = NumberFormatter()
        formatter.numberStyle = .decimal
        formatter.locale = Locale(identifier: "en_US_POSIX")
        return formatter
    }()

    static func string(_ value: Int) -> String {
        formatter.string(from: NSNumber(value: value)) ?? "\(value)"
    }

    static func string(_ value: Int64) -> String {
        formatter.string(from: NSNumber(value: value)) ?? "\(value)"
    }
}

struct Hairline: View {
    var inset: CGFloat = 0

    var body: some View {
        Rectangle()
            .fill(Theme.line)
            .frame(height: 1)
            .padding(.leading, inset)
    }
}

/// A button that is only a small icon: the area that takes the click is larger
/// than the picture, and lights up under the pointer.
struct IconButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { Face(configuration: configuration) }

    private struct Face: View {
        let configuration: ButtonStyleConfiguration
        @State private var hovering = false

        var body: some View {
            configuration.label
                .frame(minWidth: 24, minHeight: 24)
                .background(Box().fill(hovering ? Theme.fill : .clear))
                .opacity(configuration.isPressed ? 0.6 : 1)
                .contentShape(Rectangle())
                .onHover { hovering = $0 }
        }
    }
}

extension Animation {
    /// This movement, or a short fade for somebody who asked macOS for less of it.
    @MainActor
    static func calm(_ movement: Animation) -> Animation {
        NSWorkspace.shared.accessibilityDisplayShouldReduceMotion ? .easeOut(duration: 0.12) : movement
    }
}
