import SwiftUI

/// A bug's face (docs/design/hive.md §3): a 9 × 9 dot matrix seen from above,
/// in the species' own hue, on a tile of that hue. The dots and tones come
/// from `crates/mobile-link`'s `hiveFace`, the desktop's own table, with
/// their own tones on dark and on light. Still: it never moves.
struct HiveFaceView: View {
    var species: String
    /// The tile's side.
    var side: CGFloat = 40
    /// A status dot on the tile's corner (the crew's need first); none when idle.
    var status: ChatIndicator? = nil

    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let face = Hive.face(species)
        let tones = scheme == .light ? face.light : face.dark
        RoundedRectangle(cornerRadius: (side * 0.25).rounded(), style: .continuous)
            .fill(Color(argb: tones.plate))
            .frame(width: side, height: side)
            .overlay {
                Canvas { context, size in
                    Self.paint(face, tones: tones, in: &context, size: size)
                }
                .frame(width: side * 0.75, height: side * 0.75)
            }
            .overlay(alignment: .bottomTrailing) {
                if let status, status != .idle {
                    Circle()
                        .fill(Self.statusColor(status))
                        .frame(width: max(7, side * 0.2), height: max(7, side * 0.2))
                        .overlay(Circle().strokeBorder(Palette.canvas, lineWidth: 1.5))
                        .offset(x: 2, y: 2)
                }
            }
            .accessibilityElement()
            .accessibilityLabel(face.label)
    }

    /// Dots at a whole-point pitch with a gap, as the desktop snaps them.
    static func paint(_ face: HiveFace, tones: HiveFaceTones, in context: inout GraphicsContext, size: CGSize) {
        let cells = Int(face.cells)
        let pitch = min(size.width, size.height) / CGFloat(cells)
        let dot = pitch * 0.75
        let inset = (pitch - dot) / 2
        for (index, cell) in face.dots.enumerated() {
            let color: UInt32
            switch cell {
            case .off: continue
            case .body: color = tones.body
            case .deep: color = tones.deep
            case .limb: color = tones.limb
            case .glow: color = tones.glow
            }
            let rect = CGRect(
                x: CGFloat(index % cells) * pitch + inset,
                y: CGFloat(index / cells) * pitch + inset,
                width: dot, height: dot
            )
            context.fill(Path(ellipseIn: rect), with: .color(Color(argb: color)))
        }
    }

    static func statusColor(_ indicator: ChatIndicator) -> Color {
        switch indicator {
        case .working: Palette.running
        case .awaitingInput: Palette.needsYou
        case .errored: Palette.danger
        case .completed: Palette.success
        case .idle: Palette.faint
        }
    }
}

extension Color {
    /// `0xAARRGGBB`.
    init(argb: UInt32) {
        self.init(hex: argb & 0xFF_FFFF, alpha: Double(argb >> 24) / 255)
    }
}
