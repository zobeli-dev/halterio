import CoreGraphics
import Testing
@testable import Halterio

/// The Swift port must keep the desktop's pixel rules
/// (`new_thread_background_effects.rs`).
struct WallpaperEffectTests {
    /// A horizontal ramp, 0 → 255 across `width`, in a warm hue.
    private func ramp(width: Int = 48, height: Int = 32) -> WallpaperRaster {
        var rgba = [UInt8]()
        for _ in 0 ..< height {
            for x in 0 ..< width {
                let v = UInt8(x * 255 / (width - 1))
                rgba += [v, UInt8(Double(v) * 0.6), UInt8(Double(v) * 0.4), 255]
            }
        }
        return WallpaperRaster(width: width, height: height, rgba: rgba)
    }

    @Test func everyEffectKeepsTheRasterSize() {
        let raster = ramp()
        for effect in WallpaperEffect.allCases {
            #expect(raster.render(effect).count == raster.rgba.count, "\(effect)")
        }
    }

    @Test func scanlinesDarkenEveryThirdRowTo52Percent() {
        let raster = ramp()
        let out = raster.scanlines(light: false)
        let x = 40, w = raster.width
        let source = raster.rgba[(0 * w + x) * 4]
        #expect(out[(0 * w + x) * 4] == UInt8(Double(source) * 0.52))
        #expect(out[(1 * w + x) * 4] == raster.rgba[(1 * w + x) * 4])
        #expect(out[(3 * w + x) * 4] == UInt8(Double(source) * 0.52))
    }

    @Test func ditherDotsAreTwoByTwoAndEitherFullPeakOrEightPercent() {
        let raster = ramp()
        let out = raster.dither()
        let w = raster.width
        for y in stride(from: 0, to: raster.height, by: 2) {
            for x in stride(from: 0, to: w, by: 2) {
                let i = (y * w + x) * 4
                // One color per 2×2 dot.
                #expect(out[i] == out[i + 4] && out[i] == out[i + w * 4])
                // Bright dots are scaled so the peak channel is 255.
                let peak = max(out[i], out[i + 1], out[i + 2])
                #expect(peak == 255 || peak <= UInt8(255 * 0.08 + 1))
            }
        }
    }

    @Test func halftoneOnBlackPaperKeepsSixtyPercentOfTheSource() {
        // Fully black source: dots have zero coverage color, so 60% of 0 + 0.
        let black = WallpaperRaster(width: 8, height: 8, rgba: [UInt8](repeating: 0, count: 8 * 8 * 4).enumerated().map { $0.offset % 4 == 3 ? 255 : 0 })
        #expect(black.halftone(light: false).enumerated().allSatisfy { $0.offset % 4 == 3 || $0.element == 0 })
        // Light paper lifts the same source toward white.
        #expect(black.halftone(light: true)[0] > 0)
    }

    @Test func asciiCellsAreSixByEight() {
        let raster = ramp(width: 60, height: 32)
        let out = raster.ascii(light: false)
        // Column 5 and row 7 of every cell are spacing: never ink, so 60% of the source.
        for y in 0 ..< raster.height {
            let i = (y * raster.width + 5) * 4
            #expect(out[i] == UInt8(Double(raster.rgba[i]) * 0.6))
        }
    }
}

struct WallpaperFramingTests {
    @Test func coverFillsTheBoundsAndTheFocalPointPicksTheCrop() {
        let source = CGSize(width: 2000, height: 1000)
        let bounds = CGSize(width: 400, height: 600)
        let centered = WallpaperFraming.fitted(source: source, bounds: bounds, adjustment: WallpaperAdjustment())!
        #expect(centered.height == 600)
        #expect(centered.width == 1200)
        #expect(centered.minX == -400)
        let left = WallpaperFraming.fitted(source: source, bounds: bounds, adjustment: WallpaperAdjustment(focalX: 0))!
        #expect(left.minX == 0)
        let zoomed = WallpaperFraming.fitted(source: source, bounds: bounds, adjustment: WallpaperAdjustment(zoom: 2))!
        #expect(zoomed.height == 1200)
    }

    @Test func adjustmentsAreClamped() {
        let wild = WallpaperAdjustment(focalX: -3, focalY: .nan, zoom: 9).normalized
        #expect(wild == WallpaperAdjustment(focalX: 0, focalY: 0.5, zoom: 4))
    }

    @Test func panningMovesTheFocalPointAgainstTheDrag() {
        let source = CGSize(width: 2000, height: 1000)
        let bounds = CGSize(width: 400, height: 600)
        // 800 px of horizontal overflow: dragging right by 80 moves 10% left.
        let next = WallpaperFraming.panned(WallpaperAdjustment(), by: CGSize(width: 80, height: 0), source: source, bounds: bounds)
        #expect(abs(next.focalX - 0.4) < 0.0001)
        #expect(next.focalY == 0.5)
    }
}
