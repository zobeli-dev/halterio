import Observation
import SwiftUI
import UIKit

/// The device-local background image and how it's treated, persisted like the
/// desktop's `newThreadComposerBackground` (mobile-app.md §5.2).
@MainActor
@Observable
final class WallpaperStore {
    /// The desktop's `SurfacePreference`, minus "Theme default" (Halterio Dark
    /// recommends frost, so default and Frosted are the same here).
    enum Glass: String, Codable, CaseIterable, Identifiable {
        case frosted = "Frosted"
        case opaque = "Opaque"
        var id: String { rawValue }
    }

    private struct Settings: Codable {
        var hasImage = false
        var effect = WallpaperEffect.none
        var adjustment = WallpaperAdjustment()
        var tintGlass = false
        var glass = Glass.frosted
    }

    /// Long side of the rasterized hero. The desktop sizes effect cells in image
    /// pixels; this keeps a halftone cell about 5 device pixels on a 3× phone.
    nonisolated static let heroPixels = 1500
    nonisolated static let thumbnailPixels = 360

    private(set) var rendered: UIImage?
    private(set) var thumbnails: [WallpaperEffect: UIImage] = [:]
    /// Bumped whenever `rendered` changes, so the hero crossfades.
    private(set) var version = 0
    private(set) var glassWash: Color?

    var hasImage: Bool { settings.hasImage }
    var effect: WallpaperEffect {
        get { settings.effect }
        set { settings.effect = newValue; save(); Task { await rerender() } }
    }
    var adjustment: WallpaperAdjustment {
        get { settings.adjustment }
        set { settings.adjustment = newValue.normalized; save() }
    }
    var tintGlass: Bool {
        get { settings.tintGlass }
        set { settings.tintGlass = newValue; save(); updateWash() }
    }
    var glass: Glass {
        get { settings.glass }
        set { settings.glass = newValue; save() }
    }

    private var settings: Settings
    private var raster: WallpaperRaster?
    private var thumbnailRaster: WallpaperRaster?
    private let directory: URL?

    private var imageURL: URL? { directory?.appending(path: "background.jpg") }
    private var settingsURL: URL? { directory?.appending(path: "settings.json") }

    /// `directory` nil keeps everything in memory (previews, tests).
    init(directory: URL?, sample: UIImage? = UIImage(named: "SampleWallpaper")) {
        self.directory = directory
        if let url = directory?.appending(path: "settings.json"),
           let data = try? Data(contentsOf: url),
           let saved = try? JSONDecoder().decode(Settings.self, from: data) {
            settings = saved
        } else {
            settings = Settings()
        }
        let firstLaunch = directory.map { !FileManager.default.fileExists(atPath: $0.appending(path: "settings.json").path) } ?? true
        if settings.hasImage, let url = imageURL, let image = UIImage(contentsOfFile: url.path) {
            load(image)
        } else if firstLaunch, let sample {
            // A fresh install shows the Halterio artwork; Remove turns it off for good.
            settings.hasImage = true
            if let data = sample.jpegData(compressionQuality: 0.9), let url = imageURL {
                try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
                try? data.write(to: url, options: .atomic)
            }
            save()
            load(sample)
        }
    }

    static func appSupportDirectory() -> URL {
        URL.applicationSupportDirectory.appending(path: "Wallpaper", directoryHint: .isDirectory)
    }

    // MARK: Changes

    func setImage(data: Data) async throws {
        guard let image = UIImage(data: data) else { throw WallpaperError.unreadable }
        // Store a bounded JPEG: the hero never needs more than ~2k pixels.
        let bounded = image.preparingThumbnail(of: Self.fit(image.size, max: 2400)) ?? image
        if let url = imageURL, let jpeg = bounded.jpegData(compressionQuality: 0.9) {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            try jpeg.write(to: url, options: .atomic)
        }
        settings.hasImage = true
        settings.adjustment = WallpaperAdjustment()
        save()
        load(bounded)
    }

    func remove() {
        settings.hasImage = false
        save()
        if let url = imageURL { try? FileManager.default.removeItem(at: url) }
        raster = nil
        thumbnailRaster = nil
        rendered = nil
        thumbnails = [:]
        glassWash = nil
        version += 1
    }

    var sourceSize: CGSize? {
        raster.map { CGSize(width: $0.width, height: $0.height) }
    }

    // MARK: Rendering

    private func load(_ image: UIImage) {
        guard let cgImage = image.normalizedCGImage else { return }
        let heroPixels = Self.heroPixels, thumbnailPixels = Self.thumbnailPixels
        Task {
            let (hero, thumb) = await Task.detached(priority: .userInitiated) {
                (WallpaperRaster(image: cgImage, maxPixel: heroPixels),
                 WallpaperRaster(image: cgImage, maxPixel: thumbnailPixels))
            }.value
            raster = hero
            thumbnailRaster = thumb
            updateWash()
            await rerender()
            await renderThumbnails()
        }
    }

    private func rerender() async {
        guard let raster else { return }
        let effect = settings.effect
        let pixels = await Task.detached(priority: .userInitiated) { raster.render(effect) }.value
        guard effect == settings.effect, let image = UIImage(rgba: pixels, width: raster.width, height: raster.height) else { return }
        rendered = image
        version += 1
    }

    private func renderThumbnails() async {
        guard let raster = thumbnailRaster else { return }
        let rendered = await Task.detached(priority: .utility) {
            WallpaperEffect.allCases.map { ($0, raster.render($0)) }
        }.value
        thumbnails = Dictionary(uniqueKeysWithValues: rendered.compactMap { effect, pixels in
            UIImage(rgba: pixels, width: raster.width, height: raster.height).map { (effect, $0) }
        })
    }

    private func updateWash() {
        guard settings.tintGlass, let raster = thumbnailRaster else {
            glassWash = nil
            return
        }
        let color = raster.averageColor()
        glassWash = Color(.sRGB, red: color.red, green: color.green, blue: color.blue)
    }

    private func save() {
        guard let url = settingsURL, let data = try? JSONEncoder().encode(settings) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }

    private static func fit(_ size: CGSize, max side: CGFloat) -> CGSize {
        let scale = min(1, side / max(size.width, size.height))
        return CGSize(width: (size.width * scale).rounded(), height: (size.height * scale).rounded())
    }
}

enum WallpaperError: LocalizedError {
    case unreadable
    var errorDescription: String? { "That image can’t be opened. Try a JPEG, PNG or HEIC." }
}

extension UIImage {
    /// Pixels in the orientation people see (photos often carry EXIF rotation).
    var normalizedCGImage: CGImage? {
        if imageOrientation == .up, let cgImage { return cgImage }
        let renderer = UIGraphicsImageRenderer(size: size, format: { let f = UIGraphicsImageRendererFormat(); f.scale = 1; return f }())
        return renderer.image { _ in draw(in: CGRect(origin: .zero, size: size)) }.cgImage
    }

    convenience init?(rgba: [UInt8], width: Int, height: Int) {
        guard let provider = CGDataProvider(data: Data(rgba) as CFData),
              let image = CGImage(
                width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: width * 4,
                space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.premultipliedLast.rawValue),
                provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent
              ) else { return nil }
        self.init(cgImage: image)
    }
}
