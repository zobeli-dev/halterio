import SwiftUI

/// Keep the mic mounted beside Send throughout a press. Only the settings
/// move to a separate line when the model and access no longer fit.
struct ComposerControls<Add: View, Settings: View, Actions: View>: View {
    var stage: DictationStage
    var newSession = false
    @ViewBuilder var add: Add
    @ViewBuilder var settings: Settings
    @ViewBuilder var actions: Actions

    var body: some View {
        let gap: CGFloat = newSession ? 8 : 6
        DictationRow(stage: stage, spacing: 0) {
            ComposerControlsLayout(gap: gap, alignEnd: newSession, recording: stage.isUp) {
                add
                HStack(spacing: gap) { settings }
                    .hiddenWhileDictating(stage)
                HStack(spacing: gap) { actions }
            }
        }
    }
}

private struct ComposerControlsLayout: Layout {
    var gap: CGFloat
    var alignEnd: Bool
    var recording: Bool

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        frames(proposal.width, subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for (view, frame) in zip(subviews, frames(bounds.width, subviews).positions) {
            view.place(at: CGPoint(x: bounds.minX + frame.minX, y: bounds.minY + frame.minY),
                       anchor: .topLeading, proposal: ProposedViewSize(frame.size))
        }
    }

    private func frames(_ proposed: CGFloat?, _ views: Subviews) -> (size: CGSize, positions: [CGRect]) {
        let add = views[0].sizeThatFits(.unspecified)
        let actions = views[2].sizeThatFits(.unspecified)
        let ideal = views[1].sizeThatFits(.unspecified)
        let required = add.width + actions.width + ideal.width + 2 * gap
        let width = proposed.flatMap { $0.isFinite ? $0 : nil } ?? required
        let separate = required > width
        let settings = separate ? views[1].sizeThatFits(ProposedViewSize(width: width, height: nil)) : ideal
        let actionsX = width - actions.width
        let rowHeight = max(add.height, actions.height, separate ? 0 : settings.height)
        let top = separate && !recording ? settings.height + 4 : 0
        let settingsX = alignEnd
            ? (separate ? width : actionsX - gap) - settings.width
            : (separate ? 0 : add.width + gap)
        let settingsY = separate ? top - settings.height - 4 : (rowHeight - settings.height) / 2
        return (CGSize(width: width, height: top + rowHeight), [
            CGRect(origin: CGPoint(x: 0, y: top + (rowHeight - add.height) / 2), size: add),
            CGRect(origin: CGPoint(x: settingsX, y: settingsY), size: settings),
            CGRect(origin: CGPoint(x: actionsX, y: top + (rowHeight - actions.height) / 2), size: actions),
        ])
    }
}
