import SwiftUI

/// Halterio Dark, "Wings" (docs/design/halterio-identity.md §2; the desktop's
/// `crates/theme/src/builtins/halterio.rs`). A calm Dracula-like gray, not indigo
/// (the owner's call, 2026-11-12); amber is the accent, one flat amber plate with
/// Ink is the primary action (never a gradient), periwinkle means running and amber
/// means "Needs you". The app is dark only, so Halterio Light's values are not used
/// here. Same table as the Android app's `Palette`.
enum Palette {
    /// The conversation canvas: the desktop's shell, the gray plane people read on.
    static let canvas = Color(hex: 0x282A36)
    /// Sidebar, settings cards and sheets: the desktop's card.
    static let panel = Color(hex: 0x2E303D)
    /// Selected rows, secondary buttons, user bubbles: the desktop's raised.
    static let selected = Color(hex: 0x3B3E4F)
    /// Menus and popovers: the desktop's popover.
    static let popover = Color(hex: 0x323543)
    /// The desktop's input plate (raised at 64%) flattened on its background.
    static let input = Color(hex: 0x323442)
    /// The desktop's border: white at 10%.
    static let edge = Color.white.opacity(0.10)
    static let hairline = Color.white.opacity(0.07)

    /// The panel at `Theme::GLASS_ALPHA` (0.80) over a blur.
    static let glassPanel = Color(hex: 0x2E303D, alpha: 0.80)
    /// The composer's tint where it sits on artwork: the desktop's input plate.
    static let glassOverArt = Color(hex: 0x323442, alpha: 0.52)
    /// The composer on the plain canvas: the input plate (raised at 64% over background).
    static let glassFlat = Color(hex: 0x323442, alpha: 0.86)

    static let text = Color(hex: 0xF4F5FA)
    static let muted = Color(hex: 0xC3C6D8)
    static let faint = Color(hex: 0xA7AAC1)

    /// Toggles, caret, selection, focus. Ink on it.
    static let accent = Color(hex: 0xFF9F23)
    static let onAccent = Color(hex: 0x0D0F3A)
    /// Busy, "Running", the streaming caret: periwinkle, the second brand hue.
    static let running = Color(hex: 0xA5B4FC)
    /// "Needs you": amber from the mark.
    static let needsYou = Color(hex: 0xFDBA0C)
    static let warning = Color(hex: 0xFACC15)
    /// Lifted from #F87171 so error text clears 4.5:1 on the gray planes.
    static let danger = Color(hex: 0xFC8888)
    static let success = Color(hex: 0x34D399)

    /// Primary actions ("Start pairing", send, **+**, Merge): one flat amber plate
    /// with Ink on it, as on the desktop (`Theme::primary_plate`); never a gradient.
    static let plate = Color(hex: 0xFF9F23)
    /// The plate while pressed (`Theme::primary_plate_pressed`, HSL lightness −8%).
    static let platePressed = Color(hex: 0xF98C00)
    static let onPlate = Color(hex: 0x0D0F3A)

    static let claude = Color(hex: 0xD97757)

    /// Inline code: the text colour on a neutral wash (white at 7%), never the accent.
    static let codeWash = Color.white.opacity(0.07)

    /// "Needs you" cards: the panel warmed toward amber (10%).
    static let requestFill = Color(hex: 0x433E38)
    static let requestEdge = Color(hex: 0xFDBA0C, alpha: 0.22)

    static let diffAddFill = Color(hex: 0x34D399, alpha: 0.12)
    static let diffDelFill = Color(hex: 0xFC8888, alpha: 0.12)
    /// Diff text: added and removed lines tinted toward their fill, hunk headers quiet.
    static let diffAddText = Color(hex: 0xC6F5E2)
    static let diffDelText = Color(hex: 0xFFD6D6)
    static let diffHunkText = Color(hex: 0x9A9AB4)
    static let diffHunkFill = Color.white.opacity(0.03)
    /// The words that changed inside an edited line, over the line's fill.
    static let diffAddWord = Color(hex: 0x34D399, alpha: 0.26)
    static let diffDelWord = Color(hex: 0xFC8888, alpha: 0.26)
    /// The bar at the leading edge of an added or removed line.
    static let diffAddBar = Color(hex: 0x34D399, alpha: 0.55)
    static let diffDelBar = Color(hex: 0xFC8888, alpha: 0.55)

    /// Code blocks and a permission prompt's command: the panel darkened (black at 22%).
    static let codeBlock = Color.black.opacity(0.22)
    /// A tool step's output under the activity rail (black at 20%).
    static let toolOutput = Color.black.opacity(0.2)
}

/// Stable project monogram colors (desktop: a hash of the repository id into an
/// eight-color palette).
enum ProjectPalette {
    static let pairs: [(background: Color, foreground: Color)] = [
        (Color(hex: 0x4A3D78), Color(hex: 0xD6CCFF)),
        (Color(hex: 0x1F5245), Color(hex: 0xA6F3D8)),
        (Color(hex: 0x5A3418), Color(hex: 0xFFCF9F)),
        (Color(hex: 0x1E4466), Color(hex: 0xA8D4FF)),
        (Color(hex: 0x5E2440), Color(hex: 0xFFB3D4)),
        (Color(hex: 0x4D4A1A), Color(hex: 0xF2EA9C)),
        (Color(hex: 0x3B3F46), Color(hex: 0xD5DAE2)),
        (Color(hex: 0x24484D), Color(hex: 0xA3EEF5)),
    ]

    static func index(for key: String) -> Int {
        // FNV-1a: stable across launches, unlike `hashValue`.
        var hash: UInt32 = 2_166_136_261
        for byte in key.utf8 {
            hash = (hash ^ UInt32(byte)) &* 16_777_619
        }
        return Int(hash % UInt32(pairs.count))
    }
}

enum Metrics {
    static let rowRadius: CGFloat = 16
    static let cardRadius: CGFloat = 18
    static let composerRadius: CGFloat = 22
    static let sheetRadius: CGFloat = 34
    static let minTarget: CGFloat = 44
    /// The widest a transcript, composer or settings column gets (an iPad's
    /// detail column), so lines stay a readable length.
    static let readableWidth: CGFloat = 760
}

extension Color {
    init(hex: UInt32, alpha: Double = 1) {
        self.init(
            .sRGB,
            red: Double((hex >> 16) & 0xFF) / 255,
            green: Double((hex >> 8) & 0xFF) / 255,
            blue: Double(hex & 0xFF) / 255,
            opacity: alpha
        )
    }
}
