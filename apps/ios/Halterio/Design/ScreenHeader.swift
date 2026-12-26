import SwiftUI
import UIKit

/// The header of pushed screens: a matte back button, the title, and optional
/// trailing controls. Replaces the system bar, whose iOS 26 Liquid Glass
/// buttons are glossy where the desktop is matte (mobile-app.md §5.1).
struct ScreenHeader<Trailing: View>: View {
    var title: String
    var subtitle: String?
    var centered = false
    @ViewBuilder var trailing: Trailing

    @Environment(\.dismiss) private var dismiss
    @Environment(\.isColumnRoot) private var isColumnRoot
    @Environment(AppModel.self) private var app

    var body: some View {
        HStack(spacing: 8) {
            if isColumnRoot {
                // The iPad's detail column root: nothing to go back to, so
                // the sidebar's switch (⌃⌘S).
                GlassIconButton(
                    systemImage: "sidebar.left", label: app.sidebarHidden ? "Show sidebar" : "Hide sidebar", tint: .panel,
                    shortcut: KeyboardShortcut("s", modifiers: [.command, .control])
                ) {
                    app.toggleSidebar()
                }
            } else {
                GlassIconButton(systemImage: "chevron.left", label: "Back", tint: .panel) { dismiss() }
            }
            VStack(alignment: centered ? .center : .leading, spacing: 2) {
                Text(title)
                    .font(.ui(16, .semibold))
                    .foregroundStyle(Palette.text)
                if let subtitle {
                    Text(subtitle)
                        .font(.uiMono(11.5))
                        .foregroundStyle(Palette.faint)
                }
            }
            .lineLimit(1)
            .frame(maxWidth: .infinity, alignment: centered ? .center : .leading)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier("screenTitle")
            HStack(spacing: 4) { trailing }
                .frame(minWidth: centered ? Metrics.minTarget : nil, alignment: .trailing)
        }
        .clearsWindowControls()
        .padding(.horizontal, 6)
        .padding(.bottom, 6)
        .background(Palette.canvas.ignoresSafeArea(edges: .top))
        .overlay(alignment: .bottom) { Rectangle().fill(Palette.hairline).frame(height: 1) }
    }
}

extension ScreenHeader where Trailing == EmptyView {
    init(title: String, subtitle: String? = nil, centered: Bool = false) {
        self.init(title: title, subtitle: subtitle, centered: centered) { EmptyView() }
    }
}

extension View {
    /// A pushed screen with `ScreenHeader` on top and no system bar.
    func screenHeader<Trailing: View>(_ header: ScreenHeader<Trailing>) -> some View {
        safeAreaInset(edge: .top, spacing: 0) { header }
            .toolbar(.hidden, for: .navigationBar)
    }
}

/// Hiding the system bar also disables the edge swipe back; this restores it
/// for every stack deeper than its root.
extension UINavigationController: @retroactive UIGestureRecognizerDelegate {
    override open func viewDidLoad() {
        super.viewDidLoad()
        interactivePopGestureRecognizer?.delegate = self
    }

    public func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        viewControllers.count > 1
    }
}
