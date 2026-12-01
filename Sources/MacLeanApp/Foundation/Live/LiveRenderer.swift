import AppKit
import CoreText
import Metal
import SwiftUI

/// Draws `LiveOp`s with Metal: every operation becomes one instanced quad, and
/// a single fragment shader does the rest (a glyph from the atlas, a rounded
/// box, a ring, or a whole line graph worked out per pixel from its values).
/// A frame is one draw call whatever is on screen.
@MainActor
final class LiveRenderer {
    /// Nil on a Mac with no usable GPU; the SwiftUI fallback draws instead.
    static let shared: LiveRenderer? = LiveRenderer()

    let device: MTLDevice
    private let queue: MTLCommandQueue
    private var pipeline: MTLRenderPipelineState?
    private var atlas: GlyphAtlas
    /// Called once, when the shaders have been compiled.
    var onReady: (() -> Void)?
    var isReady: Bool { pipeline != nil }

    nonisolated static let pixelFormat = MTLPixelFormat.bgra8Unorm

    private init?() {
        guard let device = MTLCreateSystemDefaultDevice(), let queue = device.makeCommandQueue() else { return nil }
        self.device = device
        self.queue = queue
        self.atlas = GlyphAtlas(device: device, side: 1024)
        compile()
    }

    /// The shaders are compiled from source at launch, off the main thread:
    /// that keeps the package buildable with plain `swift build`, which has no
    /// Metal compile step. Surfaces draw their first frame when this finishes.
    private func compile() {
        let device = SendableBox(device)
        Task.detached(priority: .userInitiated) {
            let state: MTLRenderPipelineState?
            do {
                let library = try await device.value.makeLibrary(source: LiveShader.source, options: nil)
                let descriptor = MTLRenderPipelineDescriptor()
                descriptor.vertexFunction = library.makeFunction(name: "live_vertex")
                descriptor.fragmentFunction = library.makeFunction(name: "live_fragment")
                let color = descriptor.colorAttachments[0]!
                color.pixelFormat = LiveRenderer.pixelFormat
                // Premultiplied "over": the layer is composited on top of SwiftUI's.
                color.isBlendingEnabled = true
                color.sourceRGBBlendFactor = .one
                color.sourceAlphaBlendFactor = .one
                color.destinationRGBBlendFactor = .oneMinusSourceAlpha
                color.destinationAlphaBlendFactor = .oneMinusSourceAlpha
                state = try await device.value.makeRenderPipelineState(descriptor: descriptor)
            } catch {
                NSLog("MacLean: live renderer unavailable, using the SwiftUI fallback: \(error)")
                state = nil
            }
            let result = SendableBox(state)
            await MainActor.run {
                guard let renderer = LiveRenderer.shared else { return }
                renderer.pipeline = result.value
                if result.value == nil {
                    renderer.failed = true
                    LiveRendering.shared.refresh()
                } else {
                    renderer.onReady?()
                }
            }
        }
    }

    /// False once compiling has failed for good.
    private(set) var failed = false

    // MARK: Frames

    private struct Instance {
        var rect: SIMD4<Float>
        var color: SIMD4<Float>
        var a: SIMD4<Float> = .zero
        var b: SIMD4<Float> = .zero
        /// x: kind (0 glyph, 1 box, 2 ring, 3 graph). For a box, z set means
        /// "cut to the rounded box `b`, of corner radius y".
        var c: SIMD4<Float> = .zero
    }

    private struct Uniforms {
        var size: SIMD2<Float>
        var scale: Float
        var pad: Float = 0
    }

    /// Encodes one frame into `pass`: the part of `ops` that falls in the
    /// rectangle of `size` points at `origin`. Operations outside it are left out.
    func encode(
        _ ops: [LiveOp], origin: CGPoint = .zero, size: CGSize, scale: CGFloat,
        color resolve: (Color) -> SIMD4<Float>,
        pass: MTLRenderPassDescriptor, into commands: MTLCommandBuffer
    ) {
        let frame = CGRect(origin: origin, size: size)
        let shift = CGSize(width: -origin.x, height: -origin.y)
        let ops = ops.compactMap { op -> LiveOp? in
            guard op.reach.intersects(frame) else { return nil }
            return origin == .zero ? op : op.moved(by: shift)
        }
        guard let pipeline else { return }
        // If the atlas had to start afresh half way through, glyphs placed
        // earlier point at the old one: build the frame again.
        var instances: [Instance] = []
        var values: [Float] = []
        for _ in 0..<3 {
            let generation = atlas.generation
            (instances, values) = build(ops, scale: scale, color: resolve)
            if atlas.generation == generation { break }
        }
        guard let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else { return }
        defer { encoder.endEncoding() }
        guard !instances.isEmpty else { return }
        if values.isEmpty { values = [0] }
        var uniforms = Uniforms(size: SIMD2(Float(size.width), Float(size.height)), scale: Float(scale))
        guard let (instanceBuffer, valueBuffer) = frameBuffers(instances: instances, values: values, commands: commands) else { return }
        encoder.setRenderPipelineState(pipeline)
        encoder.setVertexBuffer(instanceBuffer, offset: 0, index: 0)
        encoder.setVertexBytes(&uniforms, length: MemoryLayout<Uniforms>.stride, index: 1)
        encoder.setFragmentBuffer(instanceBuffer, offset: 0, index: 0)
        encoder.setFragmentBytes(&uniforms, length: MemoryLayout<Uniforms>.stride, index: 1)
        encoder.setFragmentBuffer(valueBuffer, offset: 0, index: 2)
        encoder.setFragmentTexture(atlas.texture, index: 0)
        encoder.drawPrimitives(type: .triangleStrip, vertexStart: 0, vertexCount: 4, instanceCount: instances.count)
    }

    // MARK: Reusable frame buffers

    /// A small ring of host-visible buffers so a frame still in flight is not
    /// overwritten. Allocating and copying fresh buffers every frame made the
    /// driver find new pages each time, which landed as a hitch whenever a
    /// sample or a SwiftUI update drew.
    private struct FrameBuffers {
        var instances: MTLBuffer?
        var instanceCapacity = 0
        var values: MTLBuffer?
        var valueCapacity = 0
        weak var commands: MTLCommandBuffer?

        var available: Bool {
            guard let commands else { return true }
            return commands.status == .completed || commands.status == .error
        }
    }

    /// More slots than surfaces that can draw in one turn of the run loop,
    /// with room for a couple of frames still being read by the GPU.
    private var buffers = [FrameBuffers](repeating: FrameBuffers(), count: 6)
    private func frameBuffers(instances: [Instance], values: [Float], commands: MTLCommandBuffer) -> (MTLBuffer, MTLBuffer)? {
        // Under load the GPU can still own all reusable buffers. A transient
        // allocation avoids both a main-thread wait and overwriting a frame.
        let index = buffers.firstIndex(where: \.available)
        var slot = index.map { buffers[$0] } ?? FrameBuffers()

        let instanceBytes = max(1, MemoryLayout<Instance>.stride * instances.count)
        if slot.instances == nil || slot.instanceCapacity < instanceBytes {
            let capacity = max(instanceBytes, slot.instanceCapacity * 2)
            guard let buffer = device.makeBuffer(length: capacity, options: .storageModeShared) else { return nil }
            slot.instances = buffer
            slot.instanceCapacity = capacity
        }
        let valueBytes = max(1, MemoryLayout<Float>.stride * values.count)
        if slot.values == nil || slot.valueCapacity < valueBytes {
            let capacity = max(valueBytes, slot.valueCapacity * 2)
            guard let buffer = device.makeBuffer(length: capacity, options: .storageModeShared) else { return nil }
            slot.values = buffer
            slot.valueCapacity = capacity
        }
        if let index {
            slot.commands = commands
            buffers[index] = slot
        }

        guard let instanceBuffer = slot.instances, let valueBuffer = slot.values else { return nil }
        instances.withUnsafeBytes { source in
            if let base = source.baseAddress, source.count > 0 {
                instanceBuffer.contents().copyMemory(from: base, byteCount: source.count)
            }
        }
        values.withUnsafeBytes { source in
            if let base = source.baseAddress, source.count > 0 {
                valueBuffer.contents().copyMemory(from: base, byteCount: source.count)
            }
        }
        return (instanceBuffer, valueBuffer)
    }

    private func build(_ ops: [LiveOp], scale: CGFloat, color resolve: (Color) -> SIMD4<Float>) -> ([Instance], [Float]) {
        var instances: [Instance] = []
        var values: [Float] = []
        instances.reserveCapacity(ops.count * 6)
        for op in ops {
            switch op {
            case .fill(let rect, let radius, let color):
                var instance = Instance(rect: Self.vector(rect), color: resolve(color))
                instance.a.x = Float(min(radius, rect.width / 2, rect.height / 2))
                instance.c.x = 1
                instances.append(instance)

            case .outline(let rect, let radius, let lineWidth, let color):
                var instance = Instance(rect: Self.vector(rect), color: resolve(color))
                instance.a.x = Float(min(radius, rect.width / 2, rect.height / 2))
                instance.a.y = Float(lineWidth)
                instance.c.x = 1
                instances.append(instance)

            case .segment(let rect, let color, let within, let radius):
                var instance = Instance(rect: Self.vector(rect), color: resolve(color))
                instance.b = SIMD4(Float(within.minX - rect.minX), Float(within.minY - rect.minY), Float(within.width), Float(within.height))
                instance.c = SIMD4(1, Float(min(radius, within.width / 2, within.height / 2)), 1, 0)
                instances.append(instance)

            case .arc(let rect, let lineWidth, let fraction, let color):
                // The stroke straddles the circle, so the quad is larger than the rectangle.
                var instance = Instance(rect: Self.vector(rect.insetBy(dx: -(lineWidth / 2 + 1), dy: -(lineWidth / 2 + 1))), color: resolve(color))
                instance.a = SIMD4(Float(min(rect.width, rect.height) / 2), Float(lineWidth), Float(fraction), 0)
                instance.c.x = 2
                instances.append(instance)

            case .plot(let series, let rect, let slots, let peak, let color, let lineWidth, let fillTop, let fillBottom, let cornerRadius):
                var instance = Instance(rect: Self.vector(rect), color: resolve(color))
                instance.a = SIMD4(Float(values.count), Float(series.count), Float(slots), Float(peak))
                instance.b = SIMD4(Float(lineWidth), Float(fillTop), Float(fillBottom), Float(cornerRadius))
                instance.c.x = 3
                values.append(contentsOf: series.map { Float($0) })
                instances.append(instance)

            case .text(let text, let font, let color, let rect, let align, let fit):
                let line = LiveTextLayout.shared.line(text, font: font, width: rect.width, fit: fit)
                let rgba = resolve(color)
                var x = rect.minX
                switch align {
                case .leading: break
                case .center: x += (rect.width - line.width) / 2
                case .trailing: x += rect.width - line.width
                }
                // The line box is centred in the slot and the baseline put on a
                // whole pixel, which is where Core Text puts it for SwiftUI too.
                let top: CGFloat = rect.midY - (line.ascent + line.descent) / 2
                let baseline: CGFloat = ((top + line.ascent) * scale).rounded() / scale
                for run in line.runs {
                    let font = atlas.index(of: run.font, scale: scale)
                    for (glyph, position) in zip(run.glyphs, run.positions) {
                        let pen: CGFloat = (x + position.x) * scale
                        var whole: CGFloat = pen.rounded(.down)
                        let part: CGFloat = (pen - whole) * CGFloat(GlyphAtlas.steps)
                        var step = Int(part.rounded())
                        if step == GlyphAtlas.steps {
                            step = 0
                            whole += 1
                        }
                        guard let spot = atlas.spot(font: font, glyph: glyph, step: step), spot.width > 0 else { continue }
                        let left: CGFloat = whole + CGFloat(spot.left)
                        let above: CGFloat = ((baseline - position.y) * scale).rounded() - CGFloat(spot.top)
                        let quad = SIMD4<Float>(
                            Float(left / scale), Float(above / scale),
                            Float(CGFloat(spot.width) / scale), Float(CGFloat(spot.height) / scale)
                        )
                        var instance = Instance(rect: quad, color: rgba)
                        instance.a = SIMD4(Float(spot.x), Float(spot.y), 0, 0)
                        instances.append(instance)
                    }
                }
            }
        }
        return (instances, values)
    }

    private static func vector(_ rect: CGRect) -> SIMD4<Float> {
        SIMD4(Float(rect.minX), Float(rect.minY), Float(rect.width), Float(rect.height))
    }

    func makeCommandBuffer() -> MTLCommandBuffer? { queue.makeCommandBuffer() }

    /// Draws `ops` off screen and hands back the picture (premultiplied, sRGB).
    /// For screenshots and tests; the window is drawn by `LiveSurfaceView`.
    func image(of ops: [LiveOp], origin: CGPoint = .zero, size: CGSize, scale: CGFloat, color resolve: (Color) -> SIMD4<Float>) -> CGImage? {
        let width = Int((size.width * scale).rounded()), height = Int((size.height * scale).rounded())
        guard isReady, width > 0, height > 0 else { return nil }
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: Self.pixelFormat, width: width, height: height, mipmapped: false)
        descriptor.usage = [.renderTarget, .shaderRead]
        #if arch(arm64)
        descriptor.storageMode = .shared
        #else
        descriptor.storageMode = .managed
        #endif
        guard let texture = device.makeTexture(descriptor: descriptor), let commands = queue.makeCommandBuffer() else { return nil }
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        pass.colorAttachments[0].storeAction = .store
        encode(ops, origin: origin, size: size, scale: scale, color: resolve, pass: pass, into: commands)
        #if !arch(arm64)
        if let blit = commands.makeBlitCommandEncoder() {
            blit.synchronize(resource: texture)
            blit.endEncoding()
        }
        #endif
        commands.commit()
        commands.waitUntilCompleted()
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        texture.getBytes(&bytes, bytesPerRow: width * 4, from: MTLRegionMake2D(0, 0, width, height), mipmapLevel: 0)
        guard let provider = CGDataProvider(data: Data(bytes) as CFData) else { return nil }
        return CGImage(
            width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedFirst.rawValue | CGBitmapInfo.byteOrder32Little.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent
        )
    }
}

/// Carries a Metal object across to the compile task and back. Metal's
/// objects are safe to use from any thread; they are just not marked so.
private struct SendableBox<Value>: @unchecked Sendable {
    let value: Value
    init(_ value: Value) { self.value = value }
}

// MARK: - Glyph atlas

/// One texture holding every glyph drawn so far, as coverage. Core Text
/// rasterises a glyph the first time it is needed, at the display's pixel
/// size, in a few horizontal sub-pixel positions so that letter spacing stays
/// as even as in ordinary text.
@MainActor
final class GlyphAtlas {
    /// Horizontal sub-pixel positions a glyph is kept in.
    static let steps = 4

    struct Spot {
        /// Place in the atlas, in pixels.
        var x = 0, y = 0, width = 0, height = 0
        /// Left edge relative to the pen's pixel, and top edge above the baseline.
        var left = 0, top = 0
    }

    private struct FontKey: Hashable {
        let font: CTFont
        let scale: CGFloat
        static func == (a: FontKey, b: FontKey) -> Bool { a.scale == b.scale && CFEqual(a.font, b.font) }
        func hash(into hasher: inout Hasher) {
            hasher.combine(CFHash(font))
            hasher.combine(scale)
        }
    }

    private struct GlyphKey: Hashable {
        var font: Int
        var glyph: CGGlyph
        var step: Int
    }

    private let device: MTLDevice
    private(set) var texture: MTLTexture
    private(set) var side: Int
    /// Goes up each time the atlas is emptied; placements from before are void.
    private(set) var generation = 0
    private var fonts: [FontKey: Int] = [:]
    private var fontList: [FontKey] = []
    private var spots: [GlyphKey: Spot] = [:]
    private var packer: ShelfPacker

    init(device: MTLDevice, side: Int) {
        self.device = device
        self.side = side
        self.texture = Self.makeTexture(device: device, side: side)
        self.packer = ShelfPacker(side: side)
    }

    private static func makeTexture(device: MTLDevice, side: Int) -> MTLTexture {
        let descriptor = MTLTextureDescriptor.texture2DDescriptor(pixelFormat: .r8Unorm, width: side, height: side, mipmapped: false)
        descriptor.usage = .shaderRead
        return device.makeTexture(descriptor: descriptor)!
    }

    func index(of font: CTFont, scale: CGFloat) -> Int {
        let key = FontKey(font: font, scale: scale)
        if let index = fonts[key] { return index }
        fontList.append(key)
        fonts[key] = fontList.count - 1
        return fontList.count - 1
    }

    func spot(font: Int, glyph: CGGlyph, step: Int) -> Spot? {
        let key = GlyphKey(font: font, glyph: glyph, step: step)
        if let spot = spots[key] { return spot }
        guard fontList.indices.contains(font) else { return nil }
        let (font, scale) = (fontList[font].font, fontList[font].scale)
        guard let bitmap = Self.rasterise(glyph, font: font, scale: scale, offset: CGFloat(step) / CGFloat(Self.steps)) else {
            spots[key] = Spot()
            return spots[key]
        }
        guard let place = packer.place(width: bitmap.width, height: bitmap.height) else {
            // Full: start again, twice the size if that is still allowed.
            reset(side: min(side * 2, 4096))
            return nil
        }
        bitmap.pixels.withUnsafeBytes { bytes in
            texture.replace(
                region: MTLRegionMake2D(place.x, place.y, bitmap.width, bitmap.height),
                mipmapLevel: 0, withBytes: bytes.baseAddress!, bytesPerRow: bitmap.width
            )
        }
        let spot = Spot(x: place.x, y: place.y, width: bitmap.width, height: bitmap.height, left: bitmap.left, top: bitmap.top)
        spots[key] = spot
        return spot
    }

    private func reset(side: Int) {
        if side != self.side { texture = Self.makeTexture(device: device, side: side) }
        self.side = side
        packer = ShelfPacker(side: side)
        spots.removeAll(keepingCapacity: true)
        fonts.removeAll(keepingCapacity: true)
        fontList.removeAll(keepingCapacity: true)
        generation += 1
    }

    struct Bitmap {
        var pixels: [UInt8]
        var width: Int, height: Int
        var left: Int, top: Int
    }

    /// Coverage of one glyph at `scale` pixels per point, its origin `offset` of a pixel right of a pixel edge.
    static func rasterise(_ glyph: CGGlyph, font: CTFont, scale: CGFloat, offset: CGFloat) -> Bitmap? {
        var glyph = glyph
        var box = CGRect.zero
        CTFontGetBoundingRectsForGlyphs(font, .horizontal, &glyph, &box, 1)
        guard box.width > 0, box.height > 0 else { return nil }
        // Two pixels to spare all round: antialiasing and the slight
        // thickening macOS gives text both reach past the outline.
        let minX = Int((box.minX * scale + offset).rounded(.down)) - 2
        let maxX = Int((box.maxX * scale + offset).rounded(.up)) + 2
        let minY = Int((box.minY * scale).rounded(.down)) - 2
        let maxY = Int((box.maxY * scale).rounded(.up)) + 2
        let width = maxX - minX, height = maxY - minY
        guard width > 0, height > 0, width <= 512, height <= 512 else { return nil }
        var pixels = [UInt8](repeating: 0, count: width * height)
        let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8, bytesPerRow: width,
                space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGImageAlphaInfo.alphaOnly.rawValue
            ) else { return false }
            context.setAllowsAntialiasing(true)
            context.setShouldAntialias(true)
            context.setAllowsFontSubpixelPositioning(true)
            context.setShouldSubpixelPositionFonts(true)
            // The glyph must land exactly where it was asked to.
            context.setAllowsFontSubpixelQuantization(false)
            context.setShouldSubpixelQuantizeFonts(false)
            context.setAllowsFontSmoothing(true)
            context.setShouldSmoothFonts(true)
            context.setFillColor(gray: 0, alpha: 1)
            context.translateBy(x: CGFloat(-minX) + offset, y: CGFloat(-minY))
            context.scaleBy(x: scale, y: scale)
            var origin = CGPoint.zero
            CTFontDrawGlyphs(font, &glyph, &origin, 1, context)
            return true
        }
        // The first row of a bitmap context is the top of the picture, as in a texture.
        return drawn ? Bitmap(pixels: pixels, width: width, height: height, left: minX, top: maxY) : nil
    }
}

/// Packs rectangles in rows, left to right, each row as tall as its tallest.
struct ShelfPacker {
    let side: Int
    private var x = 1, y = 1, rowHeight = 0

    init(side: Int) { self.side = side }

    mutating func place(width: Int, height: Int) -> (x: Int, y: Int)? {
        guard width + 2 <= side, height + 2 <= side else { return nil }
        if x + width + 1 > side {
            x = 1
            y += rowHeight + 1
            rowHeight = 0
        }
        guard y + height + 1 <= side else { return nil }
        let place = (x, y)
        x += width + 1
        rowHeight = max(rowHeight, height)
        return place
    }
}

// MARK: - Shaders

enum LiveShader {
    static let source = """
    #include <metal_stdlib>
    using namespace metal;

    struct Uniforms { float2 size; float scale; float pad; };
    struct Instance { float4 rect; float4 color; float4 a; float4 b; float4 c; };
    struct Varying { float4 position [[position]]; float2 local; uint index [[flat]]; };

    vertex Varying live_vertex(uint vid [[vertex_id]], uint iid [[instance_id]],
                               const device Instance *instances [[buffer(0)]],
                               constant Uniforms &u [[buffer(1)]]) {
        Instance i = instances[iid];
        float2 unit = float2(float(vid & 1), float((vid >> 1) & 1));
        float2 p = i.rect.xy + unit * i.rect.zw;
        Varying out;
        out.position = float4(p.x / u.size.x * 2.0 - 1.0, 1.0 - p.y / u.size.y * 2.0, 0.0, 1.0);
        out.local = unit * i.rect.zw;
        out.index = iid;
        return out;
    }

    // Signed distance to a box with rounded corners filling `size`.
    static float box(float2 p, float2 size, float r) {
        float2 q = abs(p - size * 0.5) - (size * 0.5 - r);
        return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
    }

    static float segment(float2 p, float2 a, float2 b) {
        float2 pa = p - a, ba = b - a;
        float h = clamp(dot(pa, ba) / max(dot(ba, ba), 1e-6), 0.0, 1.0);
        return length(pa - ba * h);
    }

    static float height(const device float *values, int index, float peak, float h) {
        return h - clamp(values[index] / peak, 0.0, 1.0) * h;
    }

    fragment float4 live_fragment(Varying in [[stage_in]],
                                  const device Instance *instances [[buffer(0)]],
                                  constant Uniforms &u [[buffer(1)]],
                                  const device float *values [[buffer(2)]],
                                  texture2d<float> atlas [[texture(0)]]) {
        Instance i = instances[in.index];
        float px = 1.0 / u.scale;
        float2 p = in.local;
        float2 size = i.rect.zw;
        int kind = int(i.c.x + 0.5);
        float alpha = 0.0;
        if (kind == 0) {
            // A glyph: the quad is exactly its bitmap, pixel for pixel.
            alpha = atlas.read(uint2(i.a.xy + floor(p * u.scale))).r;
        } else if (kind == 1) {
            // A box, or with a line width only its edge.
            float d = box(p, size, i.a.x);
            if (i.a.y > 0.0) d = abs(d + i.a.y * 0.5) - i.a.y * 0.5;
            alpha = clamp(0.5 - d / px, 0.0, 1.0);
            if (i.c.z > 0.5) alpha *= clamp(0.5 - box(p - i.b.xy, i.b.zw, i.c.y) / px, 0.0, 1.0);
        } else if (kind == 2) {
            // A ring from twelve o'clock, clockwise, with round ends.
            float radius = i.a.x, halfWidth = i.a.y * 0.5, turn = i.a.z * 6.2831853;
            float2 v = p - size * 0.5;
            float d = abs(length(v) - radius) - halfWidth;
            if (i.a.z < 1.0) {
                float angle = atan2(v.x, -v.y);
                if (angle < 0.0) angle += 6.2831853;
                if (angle > turn) {
                    float2 end = float2(sin(turn), -cos(turn)) * radius;
                    d = min(length(v - float2(0.0, -radius)), length(v - end)) - halfWidth;
                }
            }
            alpha = clamp(0.5 - d / px, 0.0, 1.0);
        } else {
            // A line graph: distance to the nearest stretch of the line, and
            // the tinted area beneath it.
            int first = int(i.a.x + 0.5), count = int(i.a.y + 0.5);
            float slots = i.a.z, peak = i.a.w, halfWidth = i.b.x * 0.5;
            if (count > 1) {
                float stride = size.x / max(1.0, slots - 1.0);
                float x0 = (slots - float(count)) * stride;
                float t = (p.x - x0) / stride;
                int slot = int(floor(t));
                float under = 0.0;
                if (i.b.y > 0.0 || i.b.z > 0.0) {
                    int k = clamp(slot, 0, count - 2);
                    float y = mix(height(values, first + k, peak, size.y), height(values, first + k + 1, peak, size.y),
                                  clamp(t - float(k), 0.0, 1.0));
                    under = clamp((p.y - y) / px + 0.5, 0.0, 1.0) * clamp((p.x - x0) / px + 0.5, 0.0, 1.0)
                          * mix(i.b.y, i.b.z, clamp(p.y / size.y, 0.0, 1.0));
                }
                int reach = min(int(ceil((halfWidth + px) / stride)) + 1, 16);
                float d = 1e6;
                for (int k = slot - reach; k <= slot + reach; k++) {
                    if (k < 0 || k > count - 2) continue;
                    d = min(d, segment(p,
                        float2(x0 + float(k) * stride, height(values, first + k, peak, size.y)),
                        float2(x0 + float(k + 1) * stride, height(values, first + k + 1, peak, size.y))));
                }
                float line = clamp((halfWidth - d) / px + 0.5, 0.0, 1.0);
                alpha = line + under * (1.0 - line);
                if (i.b.w > 0.0) alpha *= clamp(0.5 - box(p, size, i.b.w) / px, 0.0, 1.0);
            }
        }
        float a = alpha * i.color.a;
        return float4(i.color.rgb * a, a);
    }
    """
}
