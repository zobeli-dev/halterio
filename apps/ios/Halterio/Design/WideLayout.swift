import SwiftUI

// Helpers for the iPad (docs/design/mobile-app.md §3): wide columns, sheets
// and a hardware keyboard. On a phone they change nothing.

extension View {
    /// At most `width` wide, centered in what's offered: a transcript or a
    /// settings column in an iPad's detail column. A phone is narrower.
    func readableWidth(_ width: CGFloat = Metrics.readableWidth) -> some View {
        frame(maxWidth: width).frame(maxWidth: .infinity)
    }
}

/// An iPad sheet's Close (✕; it carries Esc, which UIKit hasn't delivered in
/// the simulator, docs/design/mobile-app.md §3.1), for sheets that
/// on a phone only have the drag indicator. Nothing on a phone.
struct SheetCloseButton: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        if UIDevice.current.userInterfaceIdiom == .pad {
            GlassIconButton(systemImage: "xmark", label: "Close", tint: .panel, shortcut: .cancelAction) { dismiss() }
        }
    }
}

extension View {
    /// A card in the iPad's sidebar marked as what the detail column shows.
    func sidebarSelection(_ selected: Bool, cornerRadius: CGFloat) -> some View {
        overlay {
            if selected {
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .strokeBorder(Palette.text.opacity(0.55), lineWidth: 1.5)
            }
        }
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

extension View {
    /// Moves a top bar's leading controls clear of an iPad window's own
    /// controls (iPadOS 26 windows in Stage Manager and windowed apps put
    /// them in the window's top-leading corner, over the app).
    func clearsWindowControls() -> some View {
        modifier(WindowControlsClearance())
    }
}

private struct WindowControlsClearance: ViewModifier {
    @State private var inset: CGFloat = 0

    func body(content: Content) -> some View {
        content
            .padding(.leading, inset)
            .onGeometryChange(for: CGFloat.self) { proxy in
                if #available(iOS 26.0, *) { proxy.containerCornerInsets.topLeading.width } else { 0 }
            } action: { inset = $0 }
    }
}
