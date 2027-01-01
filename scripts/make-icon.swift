// Draws MacLean's app icon (a white "m" and one red square, the part that goes,
// on black) at every size an .icns needs.
// Usage: swift scripts/make-icon.swift <output.iconset>, from the repository root.
import AppKit
import CoreText

let out = URL(fileURLWithPath: CommandLine.arguments.dropFirst().first ?? "AppIcon.iconset")
try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)

let fontFile = URL(fileURLWithPath: "Sources/MacLeanApp/Resources/Fonts/HostGrotesk.ttf")
CTFontManagerRegisterFontsForURL(fontFile as CFURL, .process, nil)

/// The outline of the "m" in the app's own typeface, at its heaviest.
func letter(size: CGFloat) -> CGPath {
    let weight = NSNumber(value: 0x77676874) // 'wght'
    let descriptor = CTFontDescriptorCreateWithAttributes([
        kCTFontFamilyNameAttribute: "Host Grotesk",
        kCTFontVariationAttribute: [weight: NSNumber(value: 800)],
    ] as CFDictionary)
    let font = CTFontCreateWithFontDescriptor(descriptor, size, nil)
    guard CTFontCopyFamilyName(font) as String == "Host Grotesk" else { fatalError("Host Grotesk is missing: \(fontFile.path)") }
    var character: UniChar = 109 // m
    var glyph = CGGlyph()
    CTFontGetGlyphsForCharacters(font, &character, &glyph, 1)
    return CTFontCreatePathForGlyph(font, glyph, nil)!
}

func draw(_ px: Int) -> Data {
    let s = CGFloat(px)
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                               bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let ctx = NSGraphicsContext.current!.cgContext

    // macOS icon grid: 824/1024 body with a soft shadow.
    let inset = s * 100 / 1024
    let body = NSRect(x: inset, y: inset * 1.1, width: s - inset * 2, height: s - inset * 2)
    let radius = body.width * 0.225
    let shape = NSBezierPath(roundedRect: body, xRadius: radius, yRadius: radius)

    ctx.saveGState()
    ctx.setShadow(offset: CGSize(width: 0, height: -s * 0.012), blur: s * 0.03, color: NSColor.black.withAlphaComponent(0.35).cgColor)
    NSColor(white: 0.04, alpha: 1).setFill()
    shape.fill()
    ctx.restoreGState()

    // The letter and the square stand on one line, centred together.
    let m = letter(size: body.width * 0.70)
    let bounds = m.boundingBoxOfPath
    let dot = body.width * 0.125
    let gap = body.width * 0.04
    let x = body.midX - (bounds.width + gap + dot) / 2
    let y = body.midY - bounds.height / 2
    ctx.saveGState()
    ctx.translateBy(x: x - bounds.minX, y: y - bounds.minY)
    ctx.addPath(m)
    ctx.setFillColor(NSColor(white: 0.98, alpha: 1).cgColor)
    ctx.fillPath()
    ctx.restoreGState()
    NSColor(red: 0.878, green: 0.024, blue: 0.106, alpha: 1).setFill()
    NSRect(x: x + bounds.width + gap, y: y, width: dot, height: dot).fill()

    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}

for (name, px) in [("16x16", 16), ("16x16@2x", 32), ("32x32", 32), ("32x32@2x", 64), ("128x128", 128),
                   ("128x128@2x", 256), ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    try draw(px).write(to: out.appendingPathComponent("icon_\(name).png"))
}
print("wrote \(out.path)")
