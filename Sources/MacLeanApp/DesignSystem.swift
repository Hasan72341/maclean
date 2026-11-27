import AppKit
import SwiftUI

enum Theme {
    static let paper = dynamic(light: 0xF7F0E9, dark: 0x161112)
    static let canvas = dynamic(light: 0xFFFAF4, dark: 0x20191A)
    static let ink = dynamic(light: 0x241C1B, dark: 0xF5ECE6)
    static let muted = dynamic(light: 0x74635E, dark: 0xBAA9A4)
    static let faint = dynamic(light: 0xB8A49E, dark: 0x806F6B)
    static let line = dynamic(light: 0xE7D8D0, dark: 0x362B2C)
    static let lineStrong = dynamic(light: 0xCFBBB3, dark: 0x524445)
    static let accent = dynamic(light: 0x98515E, dark: 0xF1CCC6)
    static let success = dynamic(light: 0x4F6E59, dark: 0xA2C6AC)
    static let warning = dynamic(light: 0x845062, dark: 0xDDABC0)
    static let danger = dynamic(light: 0x8F2F43, dark: 0xEF8492)
    static let info = dynamic(light: 0x4F667D, dark: 0xA3BED4)
    static let plum = dynamic(light: 0x6F5377, dark: 0xC9AED6)
    static let sand = dynamic(light: 0xA88A74, dark: 0xD9C6B5)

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

enum Type {
    /// Interface size multiplier (Settings › General › Interface size).
    static var scale: CGFloat { InterfaceScale.current }

    static func display(_ size: CGFloat, weight: Font.Weight = .regular) -> Font {
        .system(size: size * scale, weight: weight, design: .serif)
    }

    static func text(_ size: CGFloat = 14, weight: Font.Weight = .regular) -> Font {
        .system(size: size * scale, weight: weight)
    }

    static func mono(_ size: CGFloat = 11, weight: Font.Weight = .regular) -> Font {
        .system(size: size * scale, weight: weight, design: .monospaced)
    }

    static var label: Font { .system(size: 10 * scale, weight: .semibold, design: .monospaced) }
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

    func makeBody(configuration: Configuration) -> some View {
        EditorialButtonBody(configuration: configuration, style: self)
    }

    fileprivate var isInline: Bool {
        kind == .inline || kind == .ghost || kind == .inlineDanger
    }

    fileprivate var foreground: Color {
        switch kind {
        case .primary: return Theme.paper
        case .destructive: return Theme.danger
        case .secondary: return Theme.ink
        case .ghost: return Theme.muted
        case .inline: return Theme.accent
        case .inlineDanger: return Theme.danger
        }
    }

    fileprivate var background: Color {
        switch kind {
        case .primary: return Theme.ink
        case .secondary, .destructive, .ghost, .inline, .inlineDanger: return .clear
        }
    }

    fileprivate var border: Color {
        switch kind {
        case .secondary: return Theme.lineStrong
        case .destructive: return Theme.danger
        case .primary, .ghost, .inline, .inlineDanger: return .clear
        }
    }

    fileprivate var showsBorder: Bool {
        kind == .secondary || kind == .destructive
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
            .font(Type.mono(10, weight: .semibold))
            .textCase(.uppercase)
            .tracking(1.1)
            .foregroundStyle(isEnabled ? style.foreground : Theme.faint)
            .padding(.horizontal, style.isInline ? 0 : 12)
            .padding(.vertical, style.isInline ? 2 : 8)
            .background(isEnabled ? style.background : .clear)
            .overlay {
                if !style.isInline, style.showsBorder || !isEnabled {
                    Rectangle().stroke(isEnabled ? style.border : Theme.line, lineWidth: 1)
                }
            }
            .opacity(configuration.isPressed ? 0.58 : 1)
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
                    Rectangle()
                        .stroke(Theme.lineStrong, lineWidth: 1)
                        .frame(width: 14, height: 14)
                    if configuration.isOn {
                        Rectangle()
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
            .background(Theme.paper)
            .overlay {
                Rectangle().stroke(Theme.line, lineWidth: 1)
            }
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
        Text(label.uppercased())
            .font(Type.label)
            .tracking(1.1)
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
            .background(RoundedRectangle(cornerRadius: 7).fill(hovering ? Theme.line.opacity(0.4) : Theme.paper))
            .overlay(RoundedRectangle(cornerRadius: 7).stroke(hovering ? Theme.lineStrong : Theme.line))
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
        .background(RoundedRectangle(cornerRadius: 8).fill(Theme.paper))
        .overlay(RoundedRectangle(cornerRadius: 8).stroke(focused ? Theme.accent.opacity(0.5) : Theme.line))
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
            withAnimation(.spring(response: 0.3, dampingFraction: 0.86)) { selection = option }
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
                        RoundedRectangle(cornerRadius: 6)
                            .fill(Theme.canvas)
                            .overlay(RoundedRectangle(cornerRadius: 6).stroke(Theme.line, lineWidth: 1))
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
        withAnimation(.spring(response: 0.28, dampingFraction: 0.88)) { selection = options[next] }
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
