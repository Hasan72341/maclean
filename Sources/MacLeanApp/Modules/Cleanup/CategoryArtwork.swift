import MacLeanCore
import SwiftUI

/// The flat picture of what a category holds: a network of nodes for AI models,
/// a terminal for developer junk, a bin for the Trash. Every one is a solid,
/// soft-cornered shape with its detail cut out, so it stays sharp at any size
/// and the same picture serves the wall and the sidebar.
struct CategoryArtwork: Shape {
    let category: JunkCategory
    /// Where it stands in the space it is given.
    var anchor = UnitPoint.center

    func path(in rect: CGRect) -> Path {
        guard let art = Self.drawings[category] else { return Path() }
        let bounds = art.boundingRect
        guard bounds.width > 0, bounds.height > 0 else { return Path() }
        let scale = min(rect.width / bounds.width, rect.height / bounds.height)
        return art.applying(
            CGAffineTransform(
                translationX: rect.minX + (rect.width - bounds.width * scale) * anchor.x,
                y: rect.minY + (rect.height - bounds.height * scale) * anchor.y
            )
            .scaledBy(x: scale, y: scale)
            .translatedBy(x: -bounds.minX, y: -bounds.minY)
        )
    }

    private static let drawings: [JunkCategory: Path] = Dictionary(
        uniqueKeysWithValues: JunkCategory.allCases.map { ($0, Path(outline($0))) }
    )

    static func outline(_ category: JunkCategory) -> CGPath {
        switch category {
        case .dev: return terminal
        case .ai: return network
        case .system: return laptop
        case .browser: return browserWindow
        case .updates: return downloadDisc
        case .trash: return bin
        case .large: return largeDocument
        }
    }

    // MARK: Drawings, on a grid about 100 high

    /// A window with a prompt in it.
    private static var terminal: CGPath {
        Draw.box(0, 0, 122, 100, corner: 22)
            .subtracting(Draw.line([(28, 31), (48, 50), (28, 69)], width: 12))
            .subtracting(Draw.line([(62, 69), (90, 69)], width: 12))
    }

    /// Layers of nodes, each joined to the next: what a model file holds.
    private static var network: CGPath {
        let layers: [(x: Double, ys: [Double])] = [(15, [29, 71]), (71, [14, 50, 86]), (127, [29, 71])]
        var net = CGMutablePath() as CGPath
        for (from, to) in zip(layers, layers.dropFirst()) {
            for a in from.ys { for b in to.ys { net = net.union(Draw.line([(from.x, a), (to.x, b)], width: 5)) } }
        }
        for layer in layers { for y in layer.ys { net = net.union(Draw.circle(layer.x, y, 14)) } }
        return net
    }

    /// This Mac, open.
    private static var laptop: CGPath {
        Draw.box(17, 0, 116, 78, corner: 12)
            .subtracting(Draw.box(63, 7, 24, 6, corner: 3))
            .union(Draw.box(0, 84, 150, 14, corner: 7))
            .subtracting(Draw.box(60, 80, 30, 9, corner: 4))
    }

    /// A window with its three buttons and the address being typed.
    private static var browserWindow: CGPath {
        var window = Draw.box(0, 0, 122, 100, corner: 22).subtracting(Draw.box(0, 33, 122, 6, corner: 0))
        for x in [20.0, 34.0, 48.0] { window = window.subtracting(Draw.circle(x, 17, 4.5)) }
        return window.subtracting(Draw.box(62, 11.5, 44, 11, corner: 5.5))
    }

    /// The round arrow of a download that came in.
    private static var downloadDisc: CGPath {
        Draw.circle(50, 50, 50)
            .subtracting(Draw.line([(50, 24), (50, 73)], width: 12))
            .subtracting(Draw.line([(29, 53), (50, 74), (71, 53)], width: 12))
    }

    static var bin: CGPath {
        Draw.solid([(8, 31), (78, 31), (71, 100), (15, 100)], corner: 9)
            .subtracting(Draw.line([(34, 50), (36, 81)], width: 7))
            .subtracting(Draw.line([(52, 50), (50, 81)], width: 7))
            .union(Draw.box(0, 11, 86, 13, corner: 6.5))
            .union(Draw.box(27, 0, 32, 18, corner: 7))
    }

    /// A sheet of paper that towers over an ordinary one.
    static var largeDocument: CGPath {
        sheet(x: 37, y: 0, width: 74, height: 100, fold: 27, corner: 11, gap: 6)
            .union(sheet(x: 0, y: 62, width: 29, height: 38, fold: 11, corner: 5, gap: 3.5))
    }

    private static func sheet(
        x: Double, y: Double, width: Double, height: Double, fold: Double, corner: Double, gap: Double
    ) -> CGPath {
        let right = x + width, bottom = y + height, notch = right - fold - gap, step = y + fold + gap
        // The corner is taken out of the page, and the folded flap stands in its place.
        let page = Draw.solid(
            [(x, y), (notch, y), (notch, step), (right, step), (right, bottom), (x, bottom)],
            corners: [corner, corner * 0.4, corner * 0.5, corner * 0.4, corner, corner]
        )
        return page.union(Draw.solid([(right - fold, y), (right, y + fold), (right - fold, y + fold)], corner: corner * 0.3))
    }
}

/// Shapes for MacLean's own pictures: round ends, soft corners.
enum Draw {
    static func box(_ x: Double, _ y: Double, _ width: Double, _ height: Double, corner: Double) -> CGPath {
        CGPath(roundedRect: CGRect(x: x, y: y, width: width, height: height), cornerWidth: corner, cornerHeight: corner, transform: nil)
    }

    static func circle(_ x: Double, _ y: Double, _ radius: Double) -> CGPath {
        CGPath(ellipseIn: CGRect(x: x - radius, y: y - radius, width: radius * 2, height: radius * 2), transform: nil)
    }

    static func line(_ points: [(Double, Double)], width: Double) -> CGPath {
        let path = CGMutablePath()
        path.addLines(between: points.map { CGPoint(x: $0.0, y: $0.1) })
        return outline(path, width: width)
    }

    static func outline(_ path: CGPath, width: Double) -> CGPath {
        path.copy(strokingWithWidth: width, lineCap: .round, lineJoin: .round, miterLimit: 10).normalized()
    }

    /// A filled polygon with every corner rounded.
    static func solid(_ points: [(Double, Double)], corner: Double) -> CGPath {
        solid(points, corners: points.map { _ in corner })
    }

    static func solid(_ points: [(Double, Double)], corners radii: [Double]) -> CGPath {
        let corners = points.map { CGPoint(x: $0.0, y: $0.1) }
        guard let first = corners.first, let last = corners.last else { return CGMutablePath() }
        let path = CGMutablePath()
        path.move(to: CGPoint(x: (first.x + last.x) / 2, y: (first.y + last.y) / 2))
        for (index, point) in corners.enumerated() {
            path.addArc(tangent1End: point, tangent2End: corners[(index + 1) % corners.count], radius: radii[index])
        }
        path.closeSubpath()
        return path
    }
}

extension JunkCategory {
    /// Whether what it holds mostly comes back by itself. AI models have to be
    /// downloaded again and large files are the person's own.
    var usuallyGoes: Bool {
        switch self {
        case .system, .dev, .browser, .updates, .trash: return true
        case .ai, .large: return false
        }
    }
}

/// The artwork filled from the bottom with red, as far up as the share of the
/// category that will be deleted.
struct LitArtwork: View {
    let category: JunkCategory
    /// 0 to 1.
    let lit: Double
    var unlit: Color = Theme.blue
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// A sliver stays visible at either end, so "almost all" never reads as "all".
    private var shown: CGFloat {
        if lit <= 0 { return 0 }
        if lit >= 1 { return 1 }
        return CGFloat(min(0.93, max(0.07, lit)))
    }

    var body: some View {
        ZStack {
            CategoryArtwork(category: category, anchor: .bottomTrailing).fill(unlit)
            CategoryArtwork(category: category, anchor: .bottomTrailing).fill(Theme.red)
                .mask(alignment: .bottom) {
                    Rectangle().scaleEffect(y: shown, anchor: .bottom)
                }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.32), value: shown)
        .accessibilityHidden(true)
    }
}
