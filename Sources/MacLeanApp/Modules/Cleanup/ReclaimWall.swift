import MacLeanCore
import SwiftUI

/// What a tile says: a category, what it holds and how much of it goes.
struct ReclaimTile: Identifiable, Equatable {
    let category: JunkCategory
    var bytes: Int64 = 0
    var selected: Int64 = 0
    /// Nil once scanned; otherwise what stands in place of the amount.
    var note: String?
    /// Waiting for its turn in a scan.
    var waiting = false
    /// Scanned, and nothing was found.
    var clear = false
    /// Before anything is chosen: red for what can usually go.
    var hint = false

    var id: String { category.rawValue }
    var lit: Double { hint ? (category.usuallyGoes ? 1 : 0) : bytes > 0 ? Double(selected) / Double(bytes) : 0 }
}

/// Where each tile stands on a wall four modules wide, largest first.
enum ReclaimLayout {
    struct Slot: Equatable {
        var x: Int, y: Int, width: Int, height: Int
    }

    static func slots(_ count: Int) -> [Slot] {
        func s(_ x: Int, _ y: Int, _ w: Int, _ h: Int) -> Slot { Slot(x: x, y: y, width: w, height: h) }
        switch count {
        case ..<1: return []
        case 1: return [s(0, 0, 4, 4)]
        case 2: return [s(0, 0, 4, 2), s(0, 2, 4, 2)]
        case 3: return [s(0, 0, 4, 2), s(0, 2, 2, 2), s(2, 2, 2, 2)]
        case 4: return [s(0, 0, 4, 2), s(0, 2, 2, 2), s(2, 2, 2, 1), s(2, 3, 2, 1)]
        case 5: return [s(0, 0, 4, 2), s(0, 2, 2, 2), s(2, 2, 2, 1), s(2, 3, 1, 1), s(3, 3, 1, 1)]
        case 6: return [s(0, 0, 4, 2), s(0, 2, 2, 2), s(2, 2, 1, 1), s(3, 2, 1, 1), s(2, 3, 1, 1), s(3, 3, 1, 1)]
        default: return [s(0, 0, 3, 2), s(0, 2, 2, 2), s(2, 2, 2, 1), s(3, 0, 1, 1), s(3, 1, 1, 1), s(2, 3, 1, 1), s(3, 3, 1, 1)]
        }
    }
}

/// The wall of tiles, square, as wide as it is told to be.
struct ReclaimWall: View {
    let tiles: [ReclaimTile]
    let side: CGFloat
    let open: (JunkCategory) -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private let gap: CGFloat = 10

    var body: some View {
        let module = (side - gap * 3) / 4
        let slots = ReclaimLayout.slots(tiles.count)
        ZStack(alignment: .topLeading) {
            Color.clear
            ForEach(Array(zip(tiles, slots)), id: \.0.id) { tile, slot in
                ReclaimTileView(tile: tile, slot: slot) { open(tile.category) }
                    .frame(
                        width: module * CGFloat(slot.width) + gap * CGFloat(slot.width - 1),
                        height: module * CGFloat(slot.height) + gap * CGFloat(slot.height - 1)
                    )
                    .offset(x: (module + gap) * CGFloat(slot.x), y: (module + gap) * CGFloat(slot.y))
            }
        }
        .frame(width: side, height: side)
        .animation(reduceMotion ? nil : .spring(response: 0.42, dampingFraction: 0.9), value: tiles.map(\.id))
        .accessibilityElement(children: .contain)
    }
}

private struct ReclaimTileView: View {
    let tile: ReclaimTile
    let slot: ReclaimLayout.Slot
    let action: () -> Void
    @State private var hovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// The colour most of the picture has, washed over the tile.
    private var tone: Color {
        if tile.waiting { return Theme.lineStrong }
        return tile.lit >= 0.5 ? Theme.red : (tile.clear ? Theme.success : Theme.blue)
    }

    private var cells: Int { slot.width * slot.height }
    private var titleSize: CGFloat { cells >= 6 ? 26 : (cells >= 2 ? 18 : 14) }
    private var amountSize: CGFloat { cells >= 6 ? 17 : (cells >= 2 ? 14 : 12.5) }
    private var pad: CGFloat { cells >= 6 ? 20 : 14 }

    var body: some View {
        Button(action: action) {
            GeometryReader { proxy in
                ZStack(alignment: .topLeading) {
                    CardGround(radius: 20)
                    Box(most: 20).fill(tone.opacity(0.1))
                    LitArtwork(category: tile.category, lit: tile.lit, unlit: tile.waiting ? Theme.line : (tile.clear ? Theme.success : Theme.blue))
                        .frame(width: art(proxy.size).width, height: art(proxy.size).height)
                        .padding(pad)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(CleanupText.shortName(tile.category))
                            .font(Type.display(titleSize, weight: .bold))
                            .tracking(titleSize * -0.018)
                            .foregroundStyle(Theme.ink)
                        Text(tile.note ?? Format.bytes(tile.bytes))
                            .font(Type.number(amountSize, weight: .medium))
                            .foregroundStyle(Theme.muted)
                    }
                    .lineLimit(1)
                    .minimumScaleFactor(0.75)
                    .padding(.leading, pad)
                    .padding(.top, pad - 3)
                    .padding(.trailing, 6)
                }
            }
            .overlay { if hovering { Box(most: 20).strokeBorder(tone.opacity(0.7), lineWidth: 2) } }
            .contentShape(Rectangle())
            .scaleEffect(hovering && !reduceMotion ? 1.012 : 1)
            .animation(.easeOut(duration: 0.16), value: hovering)
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help("Open \(tile.category.title)")
        .accessibilityLabel(tile.category.title)
        .accessibilityValue(spoken)
    }

    /// Beside the words in a wide tile, below them in a square one.
    private func art(_ size: CGSize) -> CGSize {
        if slot.width > slot.height {
            return CGSize(width: size.width * 0.52 - pad, height: size.height - pad * 2)
        }
        let words = (titleSize + amountSize) * 1.3 * Type.scale + pad + 8
        return CGSize(width: size.width - pad * 2, height: max(20, min(size.height * 0.66, size.height - words - pad)))
    }

    private var spoken: String {
        if let note = tile.note { return note }
        return "\(Format.bytes(tile.bytes)), \(tile.selected > 0 ? Format.bytes(tile.selected) + " selected" : "nothing selected")"
    }
}
