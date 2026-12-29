// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
@preconcurrency import Metal
import Foundation
import Testing
@testable import Halterio

/// The scope's picture, the same on the CPU and the GPU.
struct DotScopeTests {
    private let grid = DotScopeGrid(pixelWidth: 1248, pixelHeight: 168, scale: 3)

    private func field(_ simulation: inout DotScopeSimulation) -> [SIMD2<Float>] {
        var field = [SIMD4<Float>](repeating: .zero, count: grid.count)
        field.withUnsafeMutableBufferPointer { simulation.render(grid: grid, into: $0) }
        return field.map { SIMD2($0.x, $0.y) }
    }

    /// Summed light per voice over the left and right thirds of the bar.
    private func light(_ field: [SIMD2<Float>]) -> (left: SIMD2<Float>, right: SIMD2<Float>) {
        var left = SIMD2<Float>.zero, right = SIMD2<Float>.zero
        for j in 0..<grid.rows {
            for i in 0..<grid.columns {
                let value = field[j * grid.columns + i]
                if i < grid.columns / 3 { left += value } else if i >= grid.columns * 2 / 3 { right += value }
            }
        }
        return (left, right)
    }

    /// Rows away from the centre line that the brightest dot of each column sits, at most.
    private func swing(_ field: [SIMD2<Float>]) -> Float {
        let mid = Float(grid.rows - 1) / 2
        var widest: Float = 0
        for i in 0..<grid.columns {
            for k in 0..<2 {
                var best: Float = -1, row = 0
                for j in 0..<grid.rows where field[j * grid.columns + i][k] > best {
                    best = field[j * grid.columns + i][k]
                    row = j
                }
                widest = max(widest, abs(Float(row) - mid))
            }
        }
        return widest
    }

    @Test func gridMatchesThePrototypeAtBarSize() {
        #expect(grid.pitch == 11)
        #expect(grid.columns == 113)
        #expect(grid.rows == 13, "Odd, so a flat line sits on the centre row")
        #expect(grid.width == 416)
    }

    @Test func sameInputsGiveTheSamePicture() {
        var a = DotScopeSimulation(), b = DotScopeSimulation()
        // Different frame pacing, same total time.
        for _ in 0..<120 { a.advance(by: 1.0 / 60, you: 0.6, agent: 0.2, connected: true) }
        for _ in 0..<240 { b.advance(by: 1.0 / 120, you: 0.6, agent: 0.2, connected: true) }
        #expect(field(&a) == field(&b))
    }

    @Test func quietIsTwoNearFlatLines() {
        var simulation = DotScopeSimulation()
        for _ in 0..<240 { simulation.advance(by: 1.0 / 60, you: 0, agent: 0, connected: true) }
        #expect(swing(field(&simulation)) <= 1.5)
        var still = DotScopeSimulation.still(connected: true)
        #expect(swing(field(&still)) <= 1.5)
    }

    @Test func eachVoiceIsStrongestOnItsOwnSide() {
        var you = DotScopeSimulation()
        for n in 0..<90 {
            let syllable = Float(abs(sin(Double(n) / 60 * .pi * 4.4)))
            you.advance(by: 1.0 / 60, you: 0.3 + 0.6 * syllable, agent: 0, connected: true)
        }
        let field = field(&you)
        let lit = light(field)
        #expect(lit.left.x > lit.right.x * 1.5)
        #expect(swing(field) >= 3)
    }

    @Test func phosphorLeavesFadingTrails() {
        var simulation = DotScopeSimulation()
        _ = field(&simulation)
        for n in 0..<60 {
            let syllable = Float(abs(sin(Double(n) / 60 * .pi * 4.4)))
            simulation.advance(by: 1.0 / 60, you: 0.3 + 0.6 * syllable, agent: 0, connected: true)
        }
        var rendered = [SIMD4<Float>](repeating: .zero, count: grid.count)
        rendered.withUnsafeMutableBufferPointer { simulation.render(grid: grid, into: $0) }
        // Some dots are lit only by afterglow: bright, but not fresh.
        #expect(rendered.contains { $0.x > 0.3 && $0.z < 0.5 })
        #expect(rendered.contains { $0.x > 0.3 && $0.z > 0.95 })
    }

    @Test func glowSwellsWithItsVoiceAndSettles() {
        var simulation = DotScopeSimulation()
        for _ in 0..<60 { simulation.advance(by: 1.0 / 60, you: 0.8, agent: 0, connected: true) }
        #expect(simulation.glow.x > 0.4)
        #expect(simulation.glow.y < 0.05)
        for _ in 0..<360 { simulation.advance(by: 1.0 / 60, you: 0, agent: 0, connected: true) }
        #expect(simulation.glow.x < 0.1)
    }

    @Test func providedBandsReplaceTheStandIn() {
        var lows = DotScopeSimulation(), highs = DotScopeSimulation()
        let low = (0..<16).map { $0 < 4 ? Float(0.9) : 0.1 }, high = (0..<16).map { $0 >= 12 ? Float(0.9) : 0.1 }
        for _ in 0..<60 {
            lows.advance(by: 1.0 / 60, you: 0.7, agent: 0, youBands: low, connected: true)
            highs.advance(by: 1.0 / 60, you: 0.7, agent: 0, youBands: high, connected: true)
        }
        #expect(lows.you.bands[0] > 0.8)
        #expect(field(&lows) != field(&highs))
    }

    /// The renderer lights the grid on the GPU from the simulation's beam
    /// samples: the picture must match the CPU's, frame for frame.
    @Test @MainActor func gpuLightsTheGridLikeTheCPU() throws {
        let shared = try #require(DotScopeMetalShared.make())
        let field = DotScopeBeamField(shared, pipeline: shared.beam)
        #expect(field.prepare(grid) == grid)
        var cpu = DotScopeSimulation(), gpu = DotScopeSimulation.lightingOnGPU()
        var reference = [SIMD4<Float>](repeating: .zero, count: grid.count)
        var worst: Float = 0, total: Float = 0, beams = 0, lit: Float = 0, outliers = 0
        for n in 0..<120 {
            let syllable = Float(abs(sin(Double(n) / 60 * .pi * 4.4)))
            let you = n < 80 ? 0.3 + 0.6 * syllable : 0, agent: Float = n > 40 ? 0.5 * syllable : 0
            // Uneven frames, as a busy main thread gives.
            let frame = n % 7 == 3 ? 3.0 / 60 : 1.0 / 60
            cpu.advance(by: frame, you: you, agent: agent, connected: true)
            gpu.advance(by: frame, you: you, agent: agent, connected: true)
            reference.withUnsafeMutableBufferPointer { cpu.render(grid: grid, into: $0) }
            let batch = gpu.takeBeams(grid: grid)
            beams += batch.count
            let commands = try #require(field.encode(batch, grid: grid))
            commands.commit()
            commands.waitUntilCompleted()
            let drawn = try #require(field.lit).contents().assumingMemoryBound(to: SIMD4<Float>.self)
            for index in 0..<grid.count {
                let a = drawn[index], b = reference[index]
                let difference = max(abs(a.x - b.x), abs(a.y - b.y), abs(a.z - b.z), abs(a.w - b.w))
                worst = max(worst, difference)
                total += difference
                if difference > 0.01 { outliers += 1 }
                lit += b.x + b.y
            }
        }
        let compared = 120 * grid.count, mean = total / Float(compared)
        #expect(beams > 120 * 2, "Sampled at 120 Hz, primed once")
        #expect(lit > 1000, "Something lit to compare")
        // The GPU's fused multiply-adds can flip a dot's nearest trace sample on
        // a near tie, lighting it from its neighbour for a while: rare and small.
        #expect(mean < 1e-4, "\(mean)")
        #expect(outliers * 1_000 < compared, "\(outliers) of \(compared) dot-frames off by over 0.01")
        #expect(worst < 0.35, "\(worst)")
    }
}
