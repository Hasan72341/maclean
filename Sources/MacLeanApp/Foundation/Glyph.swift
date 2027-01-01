import AppKit
import MacLeanCore
import SwiftUI

/// The pictures SF Symbols does not have on every macOS version MacLean runs
/// on, drawn here and named like a symbol, so a screen's icon stays one word.
enum Glyph: String, CaseIterable {
    case broom = "maclean.broom"
    case largeFile = "maclean.file.large"
    case largeApp = "maclean.app.large"
    case phone = "maclean.phone"
    case diskImage = "maclean.disk.image"
    // What the categories of junk hold, as on the wall of the first screen.
    case developer = "maclean.developer"
    case models = "maclean.models"
    case system = "maclean.system"
    case browser = "maclean.browser"
    case update = "maclean.update"
    case bin = "maclean.bin"

    init(_ category: JunkCategory) {
        switch category {
        case .dev: self = .developer
        case .ai: self = .models
        case .system: self = .system
        case .browser: self = .browser
        case .updates: self = .update
        case .trash: self = .bin
        case .large: self = .largeFile
        }
    }

    /// Whether a name can be drawn: one of ours, or a symbol of the system.
    static func exists(_ name: String) -> Bool {
        Glyph(rawValue: name) != nil || NSImage(systemSymbolName: name, accessibilityDescription: nil) != nil
    }

    /// Names the icon of an installed app, for `Image(icon:)`.
    static func app(_ bundleID: String) -> String { "app:" + bundleID }

    @MainActor fileprivate static func appImage(_ name: String, size: CGFloat) -> NSImage? {
        guard name.hasPrefix("app:") else { return nil }
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: String(name.dropFirst(4))) else {
            return Glyph.browser.image(size: size)
        }
        let image = NSWorkspace.shared.icon(forFile: url.path)
        image.size = NSSize(width: size * 1.5, height: size * 1.5)
        return image
    }

    /// The solid version of a system symbol where there is one, so that all
    /// icons carry the same weight as MacLean's own.
    @MainActor static func solid(_ symbol: String) -> String {
        if let known = solids[symbol] { return known }
        // "trash.fill", but "folder.fill.badge.gearshape".
        let words = symbol.components(separatedBy: ".")
        let candidates = (1...words.count).reversed().map { (words[..<$0] + ["fill"] + words[$0...]).joined(separator: ".") }
        let name = candidates.first { NSImage(systemSymbolName: $0, accessibilityDescription: nil) != nil } ?? symbol
        solids[symbol] = name
        return name
    }

    @MainActor private static var solids: [String: String] = [:]

    /// A template image about as tall as a symbol at this font size.
    func image(size: CGFloat) -> NSImage {
        let path = outline
        let bounds = path.boundingBoxOfPath
        let scale = size * 1.12 / max(bounds.width, bounds.height)
        let canvas = NSSize(width: ceil(bounds.width * scale), height: ceil(bounds.height * scale))
        // Flipped: the drawings count down from the top.
        let image = NSImage(size: canvas, flipped: true) { rect in
            guard let context = NSGraphicsContext.current?.cgContext else { return false }
            context.translateBy(x: (rect.width - bounds.width * scale) / 2, y: (rect.height - bounds.height * scale) / 2)
            context.scaleBy(x: scale, y: scale)
            context.translateBy(x: -bounds.minX, y: -bounds.minY)
            context.addPath(path)
            context.setFillColor(.black)
            context.fillPath()
            return true
        }
        image.isTemplate = true
        return image
    }

    // MARK: Drawings, on a grid about 100 high

    private var outline: CGPath {
        switch self {
        case .developer: return CategoryArtwork.outline(.dev)
        case .models: return CategoryArtwork.outline(.ai)
        case .system: return CategoryArtwork.outline(.system)
        case .browser: return CategoryArtwork.outline(.browser)
        case .update: return CategoryArtwork.outline(.updates)
        case .bin: return CategoryArtwork.outline(.trash)
        case .largeFile: return CategoryArtwork.outline(.large)
        case .broom:
            // Leaning as if against a wall, the bristles down to the left.
            let upright = Draw.line([(0, -58), (0, 0)], width: 12)
                .union(Draw.box(-19, -4, 38, 15, corner: 6))
                .union(Draw.solid([(-19, 18), (19, 18), (32, 58), (-32, 58)], corner: 6))
                .subtracting(Draw.line([(-7, 36), (-10, 62)], width: 6))
                .subtracting(Draw.line([(9, 36), (12, 62)], width: 6))
            var lean = CGAffineTransform(rotationAngle: .pi / 5)
            return upright.copy(using: &lean) ?? upright
        case .largeApp:
            return Draw.box(36, 0, 72, 72, corner: 18).union(Draw.box(0, 44, 28, 28, corner: 8))
        case .phone:
            return Draw.box(22, 0, 56, 100, corner: 14).subtracting(Draw.line([(42, 86), (58, 86)], width: 7))
        case .diskImage:
            // A file with a drive in it.
            return Draw.solid([(12, 0), (62, 0), (88, 26), (88, 100), (12, 100)], corner: 12)
                .subtracting(Draw.box(25, 50, 50, 32, corner: 8))
                .union(Draw.circle(64, 66, 5))
        }
    }
}

extension Image {
    /// An icon by name: one of MacLean's own drawings, or a system symbol.
    /// `size` is the font size a symbol would have; ours cannot read the font.
    @MainActor init(icon name: String, size: CGFloat = 13) {
        if let own = Glyph(rawValue: name) {
            self.init(nsImage: own.image(size: size))
        } else if let app = Glyph.appImage(name, size: size) {
            self.init(nsImage: app)
        } else {
            self.init(systemName: Glyph.solid(name))
        }
    }
}

extension Label where Title == Text, Icon == Image {
    @MainActor init(_ title: String, icon: String, size: CGFloat = 13) {
        self.init { Text(title) } icon: { Image(icon: icon, size: size) }
    }
}

extension Text {
    /// The small line under a row's title, its parts separated by " · ". A
    /// path is set in the monospaced face, so it can be checked letter by letter.
    static func rowDetail(_ line: String, size: CGFloat = 11) -> Text {
        guard line.contains("/") || line.contains("~") else { return Text(line).font(Type.number(size)) }
        var text = Text("")
        for (index, part) in line.components(separatedBy: " · ").enumerated() {
            let isPath = part == "~" || part.hasPrefix("~/") || part.hasPrefix("/")
            if index > 0 { text = text + Text(" · ").font(Type.number(size)) }
            text = text + Text(part).font(isPath ? Type.mono(size) : Type.number(size))
        }
        return text
    }
}
