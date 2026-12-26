import SwiftUI

/// Hanken Grotesk (UI) and JetBrains Mono NL (code), the desktop's default faces
/// (`crates/ui/assets/fonts`, docs/design/halterio-identity.md §3), scaled with
/// Dynamic Type.
extension Font {
    static func ui(_ size: CGFloat, _ weight: Font.Weight = .regular, relativeTo style: Font.TextStyle = .body) -> Font {
        .custom(uiName(weight), size: size, relativeTo: style)
    }

    static func uiMono(_ size: CGFloat, _ weight: Font.Weight = .regular, relativeTo style: Font.TextStyle = .body) -> Font {
        .custom(weight == .regular ? "JetBrainsMonoNL-Regular" : "JetBrainsMonoNL-Medium", size: size, relativeTo: style)
    }

    /// PostScript names of the bundled UI faces (also for UIKit's bars).
    static func uiName(_ weight: Font.Weight) -> String {
        switch weight {
        case .medium: "HankenGrotesk-Medium"
        case .semibold: "HankenGrotesk-SemiBold"
        case .bold, .heavy, .black: "HankenGrotesk-Bold"
        default: "HankenGrotesk-Regular"
        }
    }

    /// Screen titles on tab roots.
    static let largeTitle = ui(32, .bold, relativeTo: .largeTitle)
    /// Thread transcript body.
    static let chatBody = ui(16, relativeTo: .body)
    /// Row titles (sidebar spec §3.5, line 2).
    static let rowTitle = ui(16.5, .medium, relativeTo: .body)
    /// Row metadata (line 1).
    static let rowMeta = ui(13, .medium, relativeTo: .subheadline)
    /// Branches, paths and commands (line 3).
    static let rowMono = uiMono(12.5, relativeTo: .footnote)
    /// Uppercase group headers.
    static let sectionLabel = ui(11.5, .semibold, relativeTo: .caption)
}
