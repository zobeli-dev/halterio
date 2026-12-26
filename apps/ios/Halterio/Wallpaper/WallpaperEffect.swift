import CoreGraphics
import Foundation

/// The desktop's background treatments (`NewThreadBackgroundEffect`).
enum WallpaperEffect: String, Codable, Sendable, CaseIterable, Identifiable {
    case none, dither, ascii, halftone, scanlines

    var id: String { rawValue }

    var label: String {
        switch self {
        case .none: "None"
        case .dither: "Dither"
        case .ascii: "ASCII"
        case .halftone: "Halftone"
        case .scanlines: "Scanlines"
        }
    }
}

/// An RGBA8 copy of the source, thumbnailed, plus its luma. Effects are pixel
/// operations on it, ported line for line from
/// `crates/ui/src/new_thread_background_effects.rs`. iOS-2 replaces this file
/// with the Rust originals through `halterio-wallpaper` (mobile-app.md §6.3).
struct WallpaperRaster: Sendable {
    let width: Int
    let height: Int
    /// RGBA, row-major.
    let rgba: [UInt8]
    let luma: [UInt8]

    init(width: Int, height: Int, rgba: [UInt8]) {
        precondition(rgba.count == width * height * 4)
        self.width = width
        self.height = height
        self.rgba = rgba
        // `image::DynamicImage::to_luma8` weights (Rec. 709).
        var luma = [UInt8](repeating: 0, count: width * height)
        for i in 0 ..< width * height {
            let r = Double(rgba[i * 4]), g = Double(rgba[i * 4 + 1]), b = Double(rgba[i * 4 + 2])
            luma[i] = UInt8(min(255, (0.2126 * r + 0.7152 * g + 0.0722 * b).rounded()))
        }
        self.luma = luma
    }

    /// Draw `image` into an RGBA buffer no larger than `maxPixel` on its long side.
    init?(image: CGImage, maxPixel: Int) {
        let scale = min(1, Double(maxPixel) / Double(max(image.width, image.height)))
        let width = max(1, Int((Double(image.width) * scale).rounded()))
        let height = max(1, Int((Double(image.height) * scale).rounded()))
        var bytes = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = bytes.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
            ) else { return false }
            context.interpolationQuality = .high
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard drawn else { return nil }
        self.init(width: width, height: height, rgba: bytes)
    }

    private func pixel(_ x: Int, _ y: Int) -> (UInt8, UInt8, UInt8, UInt8) {
        let i = (y * width + x) * 4
        return (rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3])
    }

    /// The treatment's pixels, same size as the raster.
    func render(_ effect: WallpaperEffect, light: Bool = false) -> [UInt8] {
        // Dither and None ignore the appearance on the desktop too.
        switch effect {
        case .none: rgba
        case .dither: dither()
        case .halftone: halftone(light: light)
        case .ascii: ascii(light: light)
        case .scanlines: scanlines(light: light)
        }
    }

    /// Every third row at 52%, toward white in light mode.
    func scanlines(light: Bool) -> [UInt8] {
        var out = rgba
        for y in stride(from: 0, to: height, by: 3) {
            for x in 0 ..< width {
                let i = (y * width + x) * 4
                for c in 0 ..< 3 {
                    let value = Double(rgba[i + c])
                    out[i + c] = UInt8(light ? value + (255 - value) * (1 - 0.52) : value * 0.52)
                }
            }
        }
        return out
    }

    /// 2×2 dots against a 4×4 Bayer threshold on peak brightness: bright dots go
    /// to full saturation of their hue, dark ones to 8%.
    func dither() -> [UInt8] {
        let bayer: [[Double]] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]]
        var out = [UInt8](repeating: 0, count: rgba.count)
        for y in stride(from: 0, to: height, by: 2) {
            for x in stride(from: 0, to: width, by: 2) {
                let (r, g, b, a) = pixel(min(x + 1, width - 1), min(y + 1, height - 1))
                let peak = Double(max(r, g, b))
                let threshold = bayer[(y / 2) % 4][(x / 2) % 4]
                let bright = peak / 255 > (threshold + 0.5) / 16
                let gain = bright ? 255 / max(peak, 1) : 0.08
                let dot = [r, g, b].map { UInt8(min(255, (Double($0) * gain).rounded())) }
                for dy in 0 ..< min(2, height - y) {
                    for dx in 0 ..< min(2, width - x) {
                        let i = ((y + dy) * width + x + dx) * 4
                        out[i] = dot[0]; out[i + 1] = dot[1]; out[i + 2] = dot[2]; out[i + 3] = a
                    }
                }
            }
        }
        return out
    }

    /// 4px cells; each dot's radius follows the cell's luma. 60% source under
    /// 40% dots on black (white in light mode) paper.
    func halftone(light: Bool) -> [UInt8] {
        let paper: Double = light ? 255 : 0
        var out = [UInt8](repeating: UInt8(paper), count: rgba.count)
        for y in stride(from: 0, to: height, by: 4) {
            for x in stride(from: 0, to: width, by: 4) {
                var luma = Double(self.luma[y * width + x])
                if light { luma = 255 - luma }
                let radius = 2 * (0.3 + 0.7 * (luma / 255).squareRoot())
                let (dr, dg, db, da) = pixel(min(x + 2, width - 1), min(y + 2, height - 1))
                for dy in 0 ..< min(4, height - y) {
                    for dx in 0 ..< min(4, width - x) {
                        let distance = ((Double(dx) - 1.5) * (Double(dx) - 1.5) + (Double(dy) - 1.5) * (Double(dy) - 1.5)).squareRoot()
                        let coverage = min(1, max(0, radius + 0.5 - distance)) * Double(da) / 255
                        let (sr, sg, sb, sa) = pixel(x + dx, y + dy)
                        func blend(_ source: UInt8, _ dot: UInt8) -> UInt8 {
                            UInt8(Double(source) * 0.6 + (Double(dot) * coverage + paper * (1 - coverage)) * 0.4)
                        }
                        let i = ((y + dy) * width + x + dx) * 4
                        out[i] = blend(sr, dr); out[i + 1] = blend(sg, dg); out[i + 2] = blend(sb, db); out[i + 3] = sa
                    }
                }
            }
        }
        return out
    }

    /// 6×8 cells of five-column bitmap glyphs picked by density; 60% image under
    /// 40% glyph (or paper).
    func ascii(light: Bool) -> [UInt8] {
        let glyphs: [[UInt8]] = [
            [0, 0, 0, 0, 0, 0, 0],
            [0, 0, 0, 0, 0, 4, 0],
            [0, 4, 0, 0, 4, 0, 0],
            [0, 0, 0, 14, 0, 0, 0],
            [0, 0, 14, 0, 14, 0, 0],
            [0, 4, 4, 31, 4, 4, 0],
            [0, 21, 14, 31, 14, 21, 0],
            [10, 10, 31, 10, 31, 10, 10],
            [17, 2, 4, 4, 8, 16, 17],
            [14, 17, 23, 21, 23, 16, 14],
        ]
        let paper: Double = light ? 255 : 0
        var out = rgba
        for y in 0 ..< height {
            for x in 0 ..< width {
                let sx = min(x / 6 * 6 + 3, width - 1)
                let sy = min(y / 8 * 8 + 4, height - 1)
                let sample = sy * width + sx
                let density = light ? 255 - Double(luma[sample]) : Double(luma[sample])
                let index = Int((density / 255).squareRoot() * 9)
                let ink = x % 6 < 5 && y % 8 < 7 && (glyphs[index][y % 8] & (1 << (4 - x % 6))) != 0
                let i = (y * width + x) * 4
                let s = sample * 4
                for c in 0 ..< 3 {
                    out[i + c] = UInt8(Double(rgba[i + c]) * 0.6 + (ink ? Double(rgba[s + c]) * 0.4 : paper * 0.4))
                }
            }
        }
        return out
    }

    /// The average color, for "Tint glass from image".
    func averageColor() -> (red: Double, green: Double, blue: Double) {
        var sum = (0.0, 0.0, 0.0)
        let step = max(1, (width * height) / 4096)
        var count = 0.0
        for i in stride(from: 0, to: width * height, by: step) {
            sum.0 += Double(rgba[i * 4]); sum.1 += Double(rgba[i * 4 + 1]); sum.2 += Double(rgba[i * 4 + 2])
            count += 1
        }
        return (sum.0 / count / 255, sum.1 / count / 255, sum.2 / count / 255)
    }
}

/// Viewport-independent framing (`NewThreadBackgroundAdjustment`), stored with
/// the image.
struct WallpaperAdjustment: Codable, Sendable, Hashable {
    static let minZoom = 1.0
    static let maxZoom = 4.0

    /// 0 left … 1 right, when the cover crop overflows horizontally.
    var focalX = 0.5
    /// 0 top … 1 bottom.
    var focalY = 0.5
    /// Applied after the image has been scaled to cover the viewport.
    var zoom = 1.0

    var normalized: Self {
        func clamp(_ value: Double, _ low: Double, _ high: Double, _ fallback: Double) -> Double {
            value.isFinite ? min(high, max(low, value)) : fallback
        }
        return Self(
            focalX: clamp(focalX, 0, 1, 0.5),
            focalY: clamp(focalY, 0, 1, 0.5),
            zoom: clamp(zoom, Self.minZoom, Self.maxZoom, 1)
        )
    }
}

enum WallpaperFraming {
    /// Where the image lands (`new_thread_background_mask::fitted_geometry`):
    /// scaled to cover `bounds`, then zoomed, then shifted by the focal point
    /// across whatever overflows.
    static func fitted(source: CGSize, bounds: CGSize, adjustment: WallpaperAdjustment) -> CGRect? {
        guard bounds.width > 0, bounds.height > 0, source.width > 0, source.height > 0 else { return nil }
        let adjustment = adjustment.normalized
        let cover = max(bounds.width / source.width, bounds.height / source.height)
        let width = max(source.width * cover * adjustment.zoom, bounds.width)
        let height = max(source.height * cover * adjustment.zoom, bounds.height)
        let overflowX = max(0, width - bounds.width)
        let overflowY = max(0, height - bounds.height)
        return CGRect(x: -overflowX * adjustment.focalX, y: -overflowY * adjustment.focalY, width: width, height: height)
    }

    /// A drag of `delta` points (`pan_adjustment`).
    static func panned(_ adjustment: WallpaperAdjustment, by delta: CGSize, source: CGSize, bounds: CGSize) -> WallpaperAdjustment {
        guard let fitted = fitted(source: source, bounds: bounds, adjustment: adjustment) else { return adjustment }
        var next = adjustment.normalized
        let overflowX = fitted.width - bounds.width
        let overflowY = fitted.height - bounds.height
        if overflowX > 0 { next.focalX -= delta.width / overflowX }
        if overflowY > 0 { next.focalY -= delta.height / overflowY }
        return next.normalized
    }
}
