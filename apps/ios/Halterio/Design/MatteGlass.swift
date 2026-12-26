import SwiftUI
import UIKit

/// The desktop's frosted material, matte: a blur under a flat tint and a 1px
/// cool edge. No specular highlight, gradient or inner shadow (§5.1).
enum GlassTint {
    /// Panels and bars on the canvas.
    case panel
    /// Controls that sit on the wallpaper (composer, header pills).
    case overArt
    /// The composer on the plain canvas.
    case flat

    var color: Color {
        switch self {
        case .panel: Palette.glassPanel
        case .overArt: Palette.glassOverArt
        case .flat: Palette.glassFlat
        }
    }

    /// The color used when transparency is reduced or the user picked Opaque.
    var opaque: Color {
        switch self {
        case .panel: Palette.panel
        case .overArt: Palette.popover
        case .flat: Palette.input
        }
    }
}

struct MatteGlass<S: InsettableShape>: ViewModifier {
    var tint: GlassTint
    var shape: S
    var edge: Bool

    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(WallpaperStore.self) private var wallpaper

    func body(content: Content) -> some View {
        content
            .background {
                if reduceTransparency || wallpaper.glass == .opaque {
                    shape.fill(tint.opaque)
                } else {
                    ZStack {
                        BlurView(style: .systemUltraThinMaterialDark)
                        tint.color
                        if let wash = wallpaper.glassWash {
                            wash.opacity(0.06)
                        }
                    }
                    .clipShape(shape)
                }
            }
            .overlay {
                if edge {
                    shape.strokeBorder(Palette.edge, lineWidth: 1)
                }
            }
    }
}

extension View {
    func matteGlass<S: InsettableShape>(_ tint: GlassTint = .panel, in shape: S, edge: Bool = true) -> some View {
        modifier(MatteGlass(tint: tint, shape: shape, edge: edge))
    }

    func matteGlass(_ tint: GlassTint = .panel, cornerRadius: CGFloat, edge: Bool = true) -> some View {
        modifier(MatteGlass(tint: tint, shape: RoundedRectangle(cornerRadius: cornerRadius, style: .continuous), edge: edge))
    }
}

/// A plain UIKit blur. SwiftUI materials add vibrancy and a system tint that
/// would fight the measured panel colors.
struct BlurView: UIViewRepresentable {
    var style: UIBlurEffect.Style

    func makeUIView(context: Context) -> UIVisualEffectView {
        UIVisualEffectView(effect: UIBlurEffect(style: style))
    }

    func updateUIView(_ view: UIVisualEffectView, context: Context) {
        view.effect = UIBlurEffect(style: style)
    }
}
