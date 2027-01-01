import SwiftUI

/// The background image as the desktop paints it behind the new-session
/// composer (`shell.rs::new_thread_background`, `new_thread_background_mask.rs`):
/// cover-cropped with the stored framing, faded over its full height, at 84%
/// under frost, and feathered out behind the composer when `cutout` is set.
struct WallpaperHero: View {
    /// `NEW_THREAD_BACKGROUND_VIEWPORT_RATIO`.
    static let canvasRatio: CGFloat = 0.72
    /// `NEW_THREAD_BACKGROUND_FROSTED_OPACITY`.
    static let frostedOpacity = 0.84
    /// `CUTOUT_REVEAL_OPACITY`: the unmasked underlay that softens the cutout.
    static let cutoutReveal = 0.5

    var height: CGFloat
    /// The composer's frame in the hero's coordinate space.
    var cutout: CGRect?
    /// Preview overrides (Appearance, framing editor).
    var image: UIImage?
    var adjustment: WallpaperAdjustment?
    /// Tab titles and group labels sit directly on the wallpaper.
    var tabHeader = false

    @Environment(WallpaperStore.self) private var store
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack(alignment: .top) {
            if let art = image ?? store.rendered {
                HeroLayers(
                    image: art,
                    adjustment: adjustment ?? store.adjustment,
                    cutout: cutout,
                    tabHeader: tabHeader,
                    opacity: store.glass == .opaque ? 1 : Self.frostedOpacity
                )
                .id(image == nil ? store.version : -1)
                .transition(.opacity)
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: height, alignment: .top)
        .clipped()
        .animation(reduceMotion ? nil : .easeInOut(duration: 0.45), value: store.version)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

private struct HeroLayers: View {
    var image: UIImage
    var adjustment: WallpaperAdjustment
    var cutout: CGRect?
    var tabHeader: Bool
    var opacity: Double

    var body: some View {
        GeometryReader { proxy in
            let art = FramedImage(image: image, adjustment: adjustment, size: proxy.size)
            ZStack(alignment: .topLeading) {
                if cutout != nil {
                    art.opacity(WallpaperHero.cutoutReveal).mask(HeroFade())
                }
                art.mask(HeroMask(cutout: cutout, size: proxy.size, tabHeader: tabHeader))
            }
            .opacity(opacity)
        }
    }
}

/// The image placed by `WallpaperFraming.fitted`, clipped to `size`.
struct FramedImage: View {
    var image: UIImage
    var adjustment: WallpaperAdjustment
    var size: CGSize

    var body: some View {
        let source = CGSize(width: image.size.width * image.scale, height: image.size.height * image.scale)
        let frame = WallpaperFraming.fitted(source: source, bounds: size, adjustment: adjustment)
            ?? CGRect(origin: .zero, size: size)
        Image(uiImage: image)
            .resizable()
            .interpolation(.medium)
            .frame(width: frame.width, height: frame.height)
            .offset(x: frame.minX, y: frame.minY)
            .frame(width: size.width, height: size.height, alignment: .topLeading)
            .clipped()
    }
}

/// Alpha falls from the top to nothing at the bottom across the full height
/// (the desktop's `bottom_fade`), steepest in the middle.
struct HeroFade: View {
    var tabHeader = false

    var body: some View {
        LinearGradient(
            stops: tabHeader ? [
                // Finish the steep part before the first group label. Only the image fades.
                .init(color: .black, location: 0),
                .init(color: .black.opacity(0.39), location: 0.21),
                .init(color: .black.opacity(0.25), location: 0.36),
                .init(color: .black.opacity(0.14), location: 0.72),
                .init(color: .clear, location: 1),
            ] : [
                .init(color: .black, location: 0),
                .init(color: .black.opacity(0.72), location: 0.38),
                .init(color: .black.opacity(0.22), location: 0.72),
                .init(color: .clear, location: 1),
            ],
            startPoint: .top,
            endPoint: .bottom
        )
    }
}

/// The fade minus a feathered hole from the composer's top through the hero's
/// bottom, so the image never fades back in under the composer.
private struct HeroMask: View {
    var cutout: CGRect?
    var size: CGSize
    var tabHeader: Bool

    var body: some View {
        ZStack(alignment: .topLeading) {
            HeroFade(tabHeader: tabHeader)
            if let cutout {
                let clearance: CGFloat = 8
                let cleared = CGRect(
                    x: cutout.minX - clearance,
                    y: cutout.minY - clearance,
                    width: cutout.width + clearance * 2,
                    height: max(cutout.maxY, size.height) - cutout.minY + clearance * 2
                )
                // Desktop feather: 52% of the hero height, clamped 120–280 px.
                // A Gaussian ramps over ~3σ, scaled down for a phone-width canvas.
                let feather = min(280, max(120, size.height * 0.52)) / 5
                RoundedRectangle(cornerRadius: Metrics.composerRadius + clearance, style: .continuous)
                    .frame(width: cleared.width, height: cleared.height)
                    .position(x: cleared.midX, y: cleared.midY)
                    .blur(radius: feather)
                    .blendMode(.destinationOut)
            }
        }
        .compositingGroup()
    }
}

/// Keeps the status bar, large titles and header pills legible where they sit
/// on the image's bright top. The desktop has nothing there, so it needs none.
struct HeroScrim: View {
    var height: CGFloat = 170

    var body: some View {
        LinearGradient(colors: [Color(hex: 0x21222C, alpha: 0.48), Color(hex: 0x21222C, alpha: 0)], startPoint: .top, endPoint: .bottom)
            .frame(height: height)
            .frame(maxWidth: .infinity)
            .allowsHitTesting(false)
    }
}
