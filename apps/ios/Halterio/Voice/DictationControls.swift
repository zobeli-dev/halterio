import SwiftUI

/// One composer's dictation, as its views share it: the composer owns it,
/// `dictates` connects it, and the fold, the row and the mic draw from it.
@MainActor
@Observable
final class DictationStage {
    /// A session's id, or `Dictation.newSession`.
    fileprivate(set) var key = ""
    fileprivate var controller: DictationController?
    fileprivate var steers = false
    fileprivate var drag = DictationDrag()
    fileprivate var showsHoldGuides = false
    /// The bar's last recording, drawn until it has faded out.
    fileprivate var leaving: DictationController.Live?
    /// In `dictationRowSpace`.
    fileprivate var micFrame = CGRect.zero
    fileprivate var barFrame = CGRect.zero
    fileprivate var height: CGFloat = 0

    /// What the composer's text and Send are now, whenever dictation asks.
    @ObservationIgnored fileprivate var draft = Binding.constant("")
    @ObservationIgnored fileprivate var takesAnother = true
    @ObservationIgnored fileprivate var onSend: (String, DictationDelivery) -> Bool = { _, _ in false }
    @ObservationIgnored fileprivate var composer: DictationComposer?
    @ObservationIgnored fileprivate var voice: VoiceModel?

    fileprivate var live: DictationController.Live? { controller?.live(key) }

    /// Recording, or finishing the last words: the composer is folded to the bar.
    var isUp: Bool { live != nil }

    /// What the composer's + does while recording: it's the ×.
    var cancel: (() -> Void)? { isUp ? { [controller] in controller?.cancel() } : nil }

    fileprivate func pose(reducedMotion: Bool) -> DictationBarPose? {
        guard let shown = live ?? leaving, shown.key == key else { return nil }
        return DictationBarPose(
            live: shown, drag: drag, reducedMotion: reducedMotion, showsHoldGuides: showsHoldGuides, isLeaving: live == nil
        )
    }

    fileprivate var callbacks: MicPressCallbacks {
        MicPressCallbacks(
            onBegan: { [self] in controller?.pressBegan(key) },
            onDrag: { [self] in drag = $0 },
            onArmed: { [self] in controller?.pressArmed($0) },
            onReleased: { [self] in controller?.pressReleased() },
            onLocked: { [self] in controller?.pressLocked() },
            onInterrupted: { [self] in controller?.pressInterrupted() }
        )
    }

    /// VoiceOver's double tap, which can't hold: hands-free at once.
    fileprivate func activate() {
        controller?.pressBegan(key)
        controller?.pressLocked()
    }

    fileprivate func attach(_ key: String, to voice: VoiceModel) {
        detach()
        self.key = key
        self.voice = voice
        controller = voice.dictation
        let composer = DictationComposer(
            key: key,
            draft: { [weak self] in self?.draft.wrappedValue ?? "" },
            setDraft: { [weak self] in self?.draft.wrappedValue = $0 },
            send: { [weak self] in self?.onSend($0, $1) ?? false },
            takesAnother: { [weak self] in self?.takesAnother ?? false },
            haptic: { DictationHaptics.play($0) }
        )
        self.composer = composer
        voice.attach(composer)
        DotScopeRenderer.prepare()
    }

    fileprivate func detach() {
        guard let composer else { return }
        self.composer = nil
        controller?.detach(composer)
        voice?.releaseHold(.left)
        leaving = nil
        showsHoldGuides = false
    }
}

@MainActor
private enum DictationHaptics {
    static func play(_ haptic: DictationHaptic) {
        switch haptic {
        case .tap: UIImpactFeedbackGenerator(style: .light).impactOccurred()
        case .threshold: UIImpactFeedbackGenerator(style: .medium).impactOccurred()
        case .selection: UISelectionFeedbackGenerator().selectionChanged()
        case .cancel: UINotificationFeedbackGenerator().notificationOccurred(.warning)
        case .error: UINotificationFeedbackGenerator().notificationOccurred(.error)
        }
    }
}

extension View {
    /// Dictation into this composer (its glass), whose text is `draft`.
    /// `send` sends a dictated message and says whether it could; `steers`: a
    /// turn runs and Send can steer it. `takesAnother`: a press may record the
    /// next message while the last one's words are still coming.
    func dictates(
        _ stage: DictationStage,
        key: String,
        draft: Binding<String>,
        steers: Bool = false,
        takesAnother: Bool = true,
        send: @escaping (_ text: String, _ delivery: DictationDelivery) -> Bool
    ) -> some View {
        // Read by presses and by words landing later, never by a view.
        stage.draft = draft
        stage.takesAnother = takesAnother
        stage.onSend = send
        return modifier(Dictates(stage: stage, key: key, steers: steers))
    }

    /// The bar takes the place of the composer's own controls.
    func hiddenWhileDictating(_ stage: DictationStage) -> some View { modifier(HiddenWhileDictating(stage: stage)) }
}

private struct Dictates: ViewModifier {
    var stage: DictationStage
    var key: String
    var steers: Bool

    @Environment(AppModel.self) private var app
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        content
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { stage.height = $0 }
            // Over the glass, so its rim never crosses the circle.
            .overlay(alignment: .bottom) {
                if let pose = stage.pose(reducedMotion: reduceMotion) {
                    DictationHoldLayer(pose: pose, micFrame: stage.micFrame, composerHeight: stage.height)
                        .modifier(DictationBarPresence(isLeaving: pose.isLeaving, reducedMotion: reduceMotion))
                        .transition(DictationBarTransition.appearing(reducedMotion: reduceMotion))
                }
            }
            .coordinateSpace(.named(dictationRowSpace))
            .onAppear {
                stage.steers = steers
                stage.attach(key, to: app.voice)
            }
            .onChange(of: key) { _, key in stage.attach(key, to: app.voice) }
            .onChange(of: steers) { _, steers in stage.steers = steers }
            .onDisappear { stage.detach() }
            .onChange(of: scenePhase, initial: true) { _, phase in
                app.voice.dictation.isActive = phase == .active
                if phase == .background { app.voice.dictation.enteredBackground() }
            }
            .onChange(of: stage.live) { _, live in
                if let live { stage.leaving = live }
            }
            // A hold grows the circle and offers the lock target about 0.1 s
            // in; a quick tap locks before then and never shows them.
            .task(id: stage.live?.id) {
                stage.showsHoldGuides = false
                guard stage.live != nil else { return }
                try? await Task.sleep(for: .milliseconds(90))
                guard !Task.isCancelled, let live = stage.live else { return }
                stage.showsHoldGuides = !live.hold.isLocked && live.isRecording
            }
    }
}

private struct HiddenWhileDictating: ViewModifier {
    var stage: DictationStage
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        let up = stage.isUp
        content
            .opacity(up ? 0 : 1)
            .animation(DictationMotion.swap(arriving: !up, reduced: reduceMotion), value: up)
            .allowsHitTesting(!up)
            .accessibilityHidden(up)
    }
}

/// What recording folds away: everything over the composer's control row. It
/// stays mounted, so the draft, files and focus are there when it opens again.
struct DictationFold<Content: View>: View {
    var stage: DictationStage
    @ViewBuilder var content: Content

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        let up = stage.isUp
        DictationFoldLayout(fold: up ? 1 : 0) {
            VStack(alignment: .leading, spacing: DictationFoldLayout.gap) { content }
                .hiddenWhileDictating(stage)
        }
        .clipShape(DictationFoldClip(fold: up ? 1 : 0))
        .animation(DictationMotion.fold(folding: up, reduced: reduceMotion), value: up)
    }
}

/// Its content at full height, kept in place above the row while the top edge
/// glides down over it.
private struct DictationFoldLayout: Layout {
    /// Under the content too, before the row.
    static let gap: CGFloat = 12

    /// 0 open, 1 folded away.
    var fold: CGFloat

    var animatableData: CGFloat {
        get { fold }
        set { fold = newValue }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let size = subviews.first?.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil)) ?? .zero
        return CGSize(width: proposal.width ?? size.width, height: (size.height + Self.gap) * (1 - min(1, max(0, fold))))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(
            at: CGPoint(x: bounds.minX, y: bounds.maxY - Self.gap), anchor: .bottomLeading,
            proposal: ProposedViewSize(width: bounds.width, height: nil)
        )
    }
}

/// Clips only while folding: open, a file's × may reach past the edge.
private struct DictationFoldClip: Shape {
    var fold: CGFloat

    var animatableData: CGFloat {
        get { fold }
        set { fold = newValue }
    }

    func path(in rect: CGRect) -> Path {
        Path(fold > 0.001 ? rect : rect.insetBy(dx: -40, dy: -40))
    }
}

/// The composer's control row, with the recording bar over it.
struct DictationRow<Content: View>: View {
    var stage: DictationStage
    var spacing: CGFloat
    @ViewBuilder var content: Content

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        HStack(spacing: spacing) { content }
            .overlay {
                if let pose = stage.pose(reducedMotion: reduceMotion) {
                    DictationScopeBar(
                        pose: pose, steers: stage.steers,
                        micCenterX: stage.micFrame == .zero || stage.barFrame == .zero ? nil : stage.micFrame.midX - stage.barFrame.minX,
                        onStop: { stage.controller?.stop() },
                        onSend: { stage.controller?.send($0) }
                    )
                    .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(dictationRowSpace)) } action: { stage.barFrame = $0 }
                    .modifier(DictationBarPresence(isLeaving: pose.isLeaving, reducedMotion: reduceMotion) { stage.leaving = nil })
                    .transition(DictationBarTransition.appearing(reducedMotion: reduceMotion))
                }
            }
    }
}

/// The mic beside Send. Recording starts as the finger lands: let go to
/// send, tap or slide up to record hands-free, slide left to cancel. It stays
/// mounted under the bar, because it owns the finger until it lifts.
struct DictationButton: View {
    var stage: DictationStage

    var body: some View {
        // A button that does nothing claims the mic's touches, which SwiftUI's
        // hit testing would otherwise share with Send beside it. The press
        // itself is the recognizer's.
        Button {} label: {
            Image(systemName: "mic")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(Palette.text)
                .frame(width: 34, height: 34)
                .background(Color.white.opacity(0.08), in: Circle())
                .hiddenWhileDictating(stage)
                .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                .contentShape(Circle())
                .gesture(MicPressGesture(isEnabled: stage.live?.hold.isLocked != true, callbacks: stage.callbacks))
        }
        .buttonStyle(ClaimsTouch())
        .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(dictationRowSpace)) } action: { stage.micFrame = $0 }
        .accessibilityElement()
        .accessibilityLabel("Dictate")
        .accessibilityHint("Records hands-free")
        .accessibilityAddTraits(.isButton)
        .accessibilityAction { stage.activate() }
        .accessibilityHidden(stage.isUp)
    }
}

private struct ClaimsTouch: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View { configuration.label }
}

/// What went wrong with the last dictation into this composer; × or the next
/// recording clears it.
struct DictationNotice: View {
    var composer: String

    @Environment(AppModel.self) private var app

    var body: some View {
        if let notice = app.voice.notices[composer] {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "mic.slash").font(.system(size: 11, weight: .semibold))
                Text(notice)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                Button { app.voice.dismissNotice(composer) } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .bold))
                        .frame(width: 28, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss")
            }
            .font(.ui(12.5))
            .foregroundStyle(Palette.muted)
            .accessibilityElement(children: .contain)
        }
    }
}
