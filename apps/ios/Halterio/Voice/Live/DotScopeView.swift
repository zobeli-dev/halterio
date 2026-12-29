// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
import MetalKit
import SwiftUI

/// The dictation bar's visual: an LED dot-matrix oscilloscope where your
/// voice (warm pearl) runs as two braided traces leaving phosphor trails,
/// following `DictationLevels`. Under Reduce Motion it is the quiet state,
/// still; while the app isn't in front it stops drawing.
struct DotScopeView: View {
    /// Where the traces start and end, in points from each end.
    var leadingInset: Float
    var trailingInset: Float

    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        DotScopeMetalView(insets: [leadingInset, trailingInset], isStill: reduceMotion, isPaused: scenePhase != .active)
    }
}

private struct DotScopeMetalView: UIViewRepresentable {
    var insets: SIMD2<Float>
    var isStill: Bool
    var isPaused: Bool

    func makeUIView(context: Context) -> DotScopeMTKView { DotScopeMTKView(renderer: DotScopeRenderer.make()) }

    func updateUIView(_ view: DotScopeMTKView, context: Context) {
        view.show(insets: insets, isStill: isStill, isPaused: isPaused)
    }

    static func dismantleUIView(_ view: DotScopeMTKView, coordinator: ()) {
        view.show(insets: .zero, isStill: false, isPaused: true)
    }
}

/// Draws itself: on its display link while something moves, on demand while
/// still, and not at all while paused.
final class DotScopeMTKView: MTKView {
    private static let fullRate = 60
    /// Nothing on screen moves faster than a slow breath: half the frame
    /// rate draws the same picture.
    private static let quietRate = 30

    private let renderer: DotScopeRenderer?
    private var isHalted = false

    init(renderer: DotScopeRenderer?) {
        self.renderer = renderer
        super.init(frame: .zero, device: renderer?.device)
        isPaused = true
        enableSetNeedsDisplay = true
        isOpaque = false
        backgroundColor = .clear
        clearColor = MTLClearColor(red: 0, green: 0, blue: 0, alpha: 0)
        colorPixelFormat = .bgra8Unorm
        framebufferOnly = true
        preferredFramesPerSecond = Self.fullRate
        isUserInteractionEnabled = false
    }

    @available(*, unavailable) required init(coder: NSCoder) { fatalError("init(coder:) isn't used") }

    func show(insets: SIMD2<Float>, isStill: Bool, isPaused paused: Bool) {
        guard let renderer else { return }
        renderer.insets = insets
        renderer.isStill = isStill
        isHalted = paused
        let onDemand = isStill || paused
        if isPaused != onDemand {
            // After a pause it goes on where it was instead of fast-forwarding.
            renderer.resetClock()
            enableSetNeedsDisplay = onDemand
            isPaused = onDemand
        }
        if isStill, !paused { setNeedsDisplay() }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        // On demand, a new size needs a new frame.
        if isPaused, !isHalted { setNeedsDisplay() }
    }

    override func draw(_ rect: CGRect) {
        guard !isHalted, window != nil, let renderer else { return }
        renderer.draw(in: self)
        let rate = renderer.isQuiet ? Self.quietRate : Self.fullRate
        if preferredFramesPerSecond != rate { preferredFramesPerSecond = rate }
    }
}

/// The Metal setup every scope shares.
struct DotScopeMetalShared: @unchecked Sendable {
    let device: any MTLDevice
    let queue: any MTLCommandQueue
    let pipeline: any MTLRenderPipelineState
    /// `dotScopeBeam`, which lights the dots.
    let beam: any MTLComputePipelineState

    static func make() -> DotScopeMetalShared? {
        guard let device = MTLCreateSystemDefaultDevice(),
              let queue = device.makeCommandQueue(),
              let library = device.makeDefaultLibrary(),
              let kernel = library.makeFunction(name: "dotScopeBeam") else { return nil }
        let descriptor = MTLRenderPipelineDescriptor()
        descriptor.vertexFunction = library.makeFunction(name: "dotScopeVertex")
        descriptor.fragmentFunction = library.makeFunction(name: "dotScopeFragment")
        descriptor.colorAttachments[0].pixelFormat = .bgra8Unorm
        guard let pipeline = try? device.makeRenderPipelineState(descriptor: descriptor),
              let beam = try? device.makeComputePipelineState(function: kernel) else { return nil }
        return DotScopeMetalShared(device: device, queue: queue, pipeline: pipeline, beam: beam)
    }

    @MainActor
    func encodeTriangle<Uniforms>(in view: MTKView, commands: any MTLCommandBuffer, uniforms: Uniforms, buffer: (any MTLBuffer)?) {
        guard let pass = view.currentRenderPassDescriptor,
              let drawable = view.currentDrawable,
              let encoder = commands.makeRenderCommandEncoder(descriptor: pass) else {
            commands.commit()
            return
        }
        var uniforms = uniforms
        encoder.setRenderPipelineState(pipeline)
        encoder.setFragmentBytes(&uniforms, length: MemoryLayout<Uniforms>.stride, index: 0)
        if let buffer { encoder.setFragmentBuffer(buffer, offset: 0, index: 1) }
        encoder.drawPrimitives(type: .triangle, vertexStart: 0, vertexCount: 3)
        encoder.endEncoding()
        commands.present(drawable)
        commands.commit()
    }
}

/// Steps the scope's simulation at a fixed rate and draws the lit grid.
@MainActor
final class DotScopeRenderer {
    /// `DotScopeUniforms` in DotScopeShaders.metal.
    private struct Uniforms {
        var grid: SIMD4<Float>
        var origin: SIMD4<Float>
        var state: SIMD4<Float>
        var window: SIMD4<Float>
        var glow: SIMD4<Float>
        var you: SIMD4<Float>, youCore: SIMD4<Float>, agent: SIMD4<Float>, agentCore: SIMD4<Float>
        var bar: SIMD4<Float>
        var shape: SIMD4<Float>
    }

    /// Warm pearl; the core is where a trace burns brightest.
    private static let pearl: SIMD4<Float> = [0.86, 0.83, 0.77, 1]
    private static let pearlCore: SIMD4<Float> = [0.98, 0.96, 0.92, 1]
    private static let quietLevel: Float = 0.02
    /// Long enough for the last syllable's trails to fade.
    private static let quietAfter: CFTimeInterval = 1.5

    /// Building these compiles the shaders, hundreds of milliseconds the
    /// first press would wait for: once a launch, ahead of time by `prepare`.
    private nonisolated static let shared = DotScopeMetalShared.make()
    private static let usedKey = "voice.scopeUsed"
    private static var prepared = false

    /// Builds the shared pipelines off the main thread, only on a phone that
    /// has dictated before.
    static func prepare() {
        guard !prepared, UserDefaults.standard.bool(forKey: usedKey) else { return }
        prepared = true
        Task.detached(priority: .userInitiated) { _ = shared }
    }

    static func make() -> DotScopeRenderer? {
        guard let shared else { return nil }
        if !UserDefaults.standard.bool(forKey: usedKey) { UserDefaults.standard.set(true, forKey: usedKey) }
        return DotScopeRenderer(shared)
    }

    var device: any MTLDevice { field.shared.device }
    /// Where the traces should start and end; what's drawn eases there as the
    /// bar's buttons come and go.
    var insets: SIMD2<Float> = .zero
    var isStill = false
    private(set) var isQuiet = false

    private let field: DotScopeBeamField
    private var simulation = DotScopeSimulation.lightingOnGPU()
    private var easedInsets: SIMD2<Float>?
    private var lastFrame: CFTimeInterval?
    private var lastHeard: CFTimeInterval = -.infinity

    private init(_ shared: DotScopeMetalShared) {
        field = DotScopeBeamField(shared, pipeline: shared.beam)
    }

    func resetClock() { lastFrame = nil }

    func draw(in view: MTKView) {
        guard let grid = field.prepareGrid(in: view) else { return }
        if isStill {
            simulation = .still(connected: true)
            simulation.beamsOnGPU = true
            easedInsets = insets
            simulation.windowInsets = insets
            isQuiet = true
        } else {
            let now = CACurrentMediaTime()
            let elapsed = min(0.1, now - (lastFrame ?? now))
            lastFrame = now
            let eased = easedInsets.map { $0 + (insets - $0) * min(1, Float(elapsed) * 12) } ?? insets
            easedInsets = eased
            simulation.windowInsets = eased
            let level = DictationLevels.shared.level
            simulation.advance(by: elapsed, you: level, agent: level * 0.85, connected: true)
            if level > Self.quietLevel { lastHeard = now }
            isQuiet = now - lastHeard > Self.quietAfter
        }
        field.draw(in: view, grid: grid, beams: simulation.takeBeams(grid: grid), uniforms: uniforms(grid))
    }

    private func uniforms(_ grid: DotScopeGrid) -> Uniforms {
        let window = easedInsets ?? insets
        return Uniforms(
            grid: [grid.pitch, Float(grid.columns), Float(grid.rows), grid.scale],
            origin: [grid.originX, grid.originY, grid.width, grid.height],
            // The app is dark only.
            state: [simulation.live, 1, 1, 1],
            window: [window.x, 24, window.y, 0],
            glow: [simulation.glow.x, simulation.glow.y, simulation.breath, simulation.live],
            you: Self.pearl, youCore: Self.pearlCore, agent: Self.pearl, agentCore: Self.pearlCore,
            bar: [0, grid.width, 0, 0],
            shape: [grid.height / 2, 0, 0, 0]
        )
    }
}
