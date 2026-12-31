// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The space the mic, the bar and the hold layer share (the composer), so
/// the hold circle can grow out of wherever the mic sits.
let dictationRowSpace = "dictation-row"

/// Where the recording is, as both halves of the bar draw it: the bar's
/// buttons and scope inside the composer, and the hold layer's circle and
/// lock target above the composer's glass.
struct DictationBarPose: Equatable {
    var live: DictationController.Live
    var drag = DictationDrag()
    var reducedMotion = false
    /// A sustained hold, not a tap: the circle has grown and the targets show.
    var showsHoldGuides = false
    var isLeaving = false

    static let spacing: CGFloat = 4

    var isLocked: Bool { live.hold.isLocked }
    /// Slid up and let go, rather than tapped.
    var lockedBySliding: Bool { isLocked && live.hold.armed == .lock }
    var isFinishing: Bool { !live.isRecording }
    var isSending: Bool {
        if case .finishing(send: .some) = live.phase { true } else { false }
    }

    var isHolding: Bool { !isLocked && !isFinishing && !isLeaving }
    /// Let go with nothing armed: the circle flies off with the message.
    var isSentFromHold: Bool { !isLocked && isSending }
    var cancelArmed: Bool { isHolding && live.hold.armed == .cancel }
    var lockArmed: Bool { isHolding && live.hold.armed == .lock }
    var guidesShown: Bool { isHolding && (showsHoldGuides || live.hold.armed != nil) }
    /// The circle under the finger at its full size, rather than the mic's.
    /// Locked, it keeps its size while it fades out where it was.
    var showsGrownCircle: Bool { showsHoldGuides && !isLeaving }

    /// Each target's feedback: its progress, blended by direction.
    var lockProgress: CGFloat { isHolding ? DictationHoldGeometry.lockProgress(drag.translation) : 0 }
    var cancelProgress: CGFloat { isHolding ? DictationHoldGeometry.cancelProgress(drag.translation) : 0 }

    /// How far the circle leans after the finger. Still under Reduce Motion.
    var follow: CGSize {
        guard isHolding, !reducedMotion else { return .zero }
        return DictationHoldGeometry.follow(drag.translation)
    }
}

/// Recording takes the composer's control row: × (the composer's own +,
/// turned, beneath) · the scope · ■ Stop, into the draft · ↑ Send. While the
/// mic is held only × and the scope show, and the bar takes no touches;
/// locked, Stop and Send fade and scale in in their own places.
struct DictationScopeBar: View {
    var pose: DictationBarPose
    /// A turn runs and can be steered: holding ↑ offers the choice.
    var steers: Bool
    /// The mic's centre, from the bar's leading edge.
    var micCenterX: CGFloat?
    var onStop: () -> Void
    var onSend: (DictationDelivery) -> Void

    @State private var lockedAt: Date?
    /// ↑ became the menu during a run. It stays one until the bar leaves, so
    /// a run ending never closes an open menu under the finger.
    @State private var offersSteering = false
    @State private var width: CGFloat = 0
    @ScaledMetric(relativeTo: .body) private var buttonDiameter: CGFloat = 34

    /// After a tap opens the bar, a quick second tap on the mic would land on
    /// a bar button; they ignore taps this long.
    private static let tapGuard: TimeInterval = 0.4

    private var slot: CGFloat { DictationHoldGeometry.slot }

    var body: some View {
        HStack(spacing: 0) {
            // The composer's × beneath takes these touches.
            Color.clear
                .frame(width: slot, height: slot)
                .allowsHitTesting(false)
            Spacer(minLength: 0)
            stopButton
            sendButton
                .padding(.leading, DictationBarPose.spacing)
        }
        .frame(minHeight: slot)
        .overlay(alignment: .leading) {
            if pose.guidesShown {
                Image(systemName: "chevron.left")
                    .font(.system(size: 12, weight: .bold))
                    .foregroundStyle(Palette.muted)
                    .opacity(Double(1 - pose.cancelProgress * 0.6))
                    .offset(x: 50)
                    .transition(.opacity)
                    .accessibilityHidden(true)
            }
        }
        .background(alignment: .trailing) {
            // Locked, the bar owns every touch past the ×: a tap on a disabled
            // ■ or ↑, or between them, never falls through to the mic beneath.
            Color.clear
                .frame(width: max(0, width - slot))
                .contentShape(Rectangle())
                .onTapGesture {}
                .accessibilityHidden(true)
        }
        .background {
            DotScopeView(
                leadingInset: DictationHoldGeometry.scopeLeadingInset(holding: pose.isHolding),
                trailingInset: DictationHoldGeometry.scopeTrailingInset(
                    holding: pose.isHolding, micCenterX: micCenterX, barWidth: width, follow: pose.follow, spacing: DictationBarPose.spacing
                )
            )
            .opacity(pose.cancelArmed ? 0.28 : Double(1 - pose.cancelProgress * 0.35))
            // 6 pt past the bar on every side, as its insets count.
            .padding(-6)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
        .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { width = $0 }
        // While the finger is still down the mic underneath owns the touch.
        .allowsHitTesting(pose.isLocked && !pose.isLeaving)
        .accessibilityElement(children: .contain)
        .accessibilityHidden(pose.isLeaving)
        .animation(DictationMotion.micro(arriving: pose.guidesShown, reduced: pose.reducedMotion), value: pose.guidesShown)
        .animation(DictationMotion.micro(arriving: pose.live.hold.armed != nil, reduced: pose.reducedMotion), value: pose.live.hold.armed)
        // Initial too: VoiceOver opens the bar already locked, and the tap
        // guard still applies. By recording: one may start in the last bar's
        // fade.
        .onChange(of: pose.isLocked ? pose.live.id : nil, initial: true) { _, locked in
            if locked != nil { lockedAt = .now }
        }
        .onChange(of: steers, initial: true) { _, steers in
            if steers { offersSteering = true }
        }
        .onChange(of: pose.live.id) { offersSteering = steers }
    }

    private var stopButton: some View {
        let finishing = pose.isFinishing && !pose.isSending
        return Button { guarded(onStop) } label: {
            face("stop.fill", size: 12, weight: .bold, foreground: Palette.text, background: Palette.selected, showsProgress: finishing)
        }
        .buttonStyle(.plain)
        .disabled(pose.isFinishing)
        .modifier(DictationLockedReveal(isLocked: pose.isLocked, reducedMotion: pose.reducedMotion))
        .accessibilityHidden(!pose.isLocked)
        // Not "Stop": while a turn runs that's the composer's Stop agent.
        .accessibilityLabel(finishing ? "Finishing dictation" : "Stop recording")
        .accessibilityHint("Puts the words in your message")
        .accessibilitySortPriority(2)
    }

    /// As the composer's Send: a tap sends, or queues while a turn runs, and
    /// a long press offers steering it.
    private var sendButton: some View {
        let label = face("arrow.up", size: 15, weight: .bold, foreground: Palette.onPlate, background: Palette.plate, showsProgress: pose.isSending)
        return Group {
            if steers || offersSteering {
                Menu {
                    Button("Steer now", systemImage: "arrow.turn.down.right") { guarded { onSend(.steer) } }
                    Button("Queue", systemImage: "text.line.last.and.arrowtriangle.forward") { guarded { onSend(.standard) } }
                } label: {
                    label
                } primaryAction: {
                    guarded { onSend(.standard) }
                }
                .menuOrder(.fixed)
            } else {
                Button { guarded { onSend(.standard) } } label: { label }
            }
        }
        .buttonStyle(.plain)
        .disabled(pose.isSending)
        .modifier(DictationLockedReveal(isLocked: pose.isLocked, reducedMotion: pose.reducedMotion))
        .accessibilityHidden(!pose.isLocked)
        .accessibilityLabel(pose.isSending ? "Sending" : steers ? "Queue" : "Send")
        .accessibilityHint(steers ? "Touch and hold to steer now" : "")
        .accessibilitySortPriority(1)
    }

    private func guarded(_ action: () -> Void) {
        if !pose.lockedBySliding, let lockedAt, Date.now.timeIntervalSince(lockedAt) < Self.tapGuard { return }
        action()
    }

    private func face(
        _ symbol: String, size: CGFloat, weight: Font.Weight, foreground: Color, background: Color, showsProgress: Bool
    ) -> some View {
        let diameter = min(buttonDiameter, slot)
        return Group {
            if showsProgress {
                ProgressView().controlSize(.small).tint(foreground)
            } else {
                Image(systemName: symbol)
                    .font(.system(size: size, weight: weight))
                    .foregroundStyle(foreground)
            }
        }
        .frame(width: diameter, height: diameter)
        .background(background, in: Circle())
        .frame(width: slot, height: slot)
        .contentShape(Circle())
    }
}

/// Stop and Send appear in their own places once a recording locks: plain
/// opacity and scale, so however the change is interrupted they settle fully
/// drawn. Under Reduce Motion they only fade.
private struct DictationLockedReveal: ViewModifier {
    var isLocked: Bool
    var reducedMotion: Bool

    func body(content: Content) -> some View {
        content
            .scaleEffect(isLocked || reducedMotion ? 1 : 0.6)
            .opacity(isLocked ? 1 : 0)
            .animation(DictationMotion.micro(arriving: isLocked, reduced: reducedMotion), value: isLocked)
    }
}

/// The parts of a held recording that leave the bar's row, drawn above the
/// composer's glass: the circle that grows out of the mic under the finger
/// and the lock target above it. Locking fades both out where they are.
/// Purely visual; the bar owns the buttons.
struct DictationHoldLayer: View {
    var pose: DictationBarPose
    /// In `dictationRowSpace`.
    var micFrame: CGRect
    /// The composer's height: the layer measures up from its bottom edge,
    /// which stays put while the composer folds and unfolds above it.
    var composerHeight: CGFloat

    /// Tall enough for the lock target above the mic.
    private static let canvasHeight: CGFloat = 400

    @State private var level = DictationLevelFollower()
    @Environment(\.scenePhase) private var scenePhase
    @ScaledMetric(relativeTo: .body) private var buttonDiameter: CGFloat = 34

    /// In the canvas, measured up from the composer's bottom.
    private var micCenter: CGPoint {
        CGPoint(x: micFrame.midX, y: Self.canvasHeight - (composerHeight - micFrame.midY))
    }

    var body: some View {
        ZStack(alignment: .topLeading) {
            Color.clear
            // Before the mic is measured there's nowhere to draw.
            if micFrame != .zero {
                if pose.guidesShown {
                    Image(systemName: "chevron.up")
                        .font(.system(size: 12, weight: .bold))
                        .foregroundStyle(Palette.muted)
                        .opacity(Double(1 - pose.lockProgress * 0.6))
                        .position(DictationHoldGeometry.lockChevronCenter(aboveMic: micCenter, follow: pose.follow))
                        .transition(.opacity)
                    lockTarget
                        .transition(.opacity)
                }
                circle
            }
        }
        .frame(height: Self.canvasHeight)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        // Locked or sent, the circle and the target leave where they are.
        .animation(DictationMotion.micro(arriving: !pose.isLocked, reduced: pose.reducedMotion), value: pose.isLocked)
        .animation(DictationMotion.swap(arriving: false, reduced: pose.reducedMotion), value: pose.live.phase)
        .animation(DictationMotion.micro(arriving: pose.guidesShown, reduced: pose.reducedMotion), value: pose.guidesShown)
        .animation(DictationMotion.micro(arriving: pose.live.hold.armed != nil, reduced: pose.reducedMotion), value: pose.live.hold.armed)
        .animation(DictationMotion.follow, value: pose.drag)
    }

    /// The mic's size at first, swelling under a sustained hold. Locked, it
    /// fades out where it is and never travels to Send. Let go with nothing
    /// armed, it flies off with the message.
    private var circle: some View {
        let shown = !pose.isLocked && !pose.isSentFromHold && !pose.isLeaving
        let grown = pose.showsGrownCircle
        let diameter = grown ? DictationHoldGeometry.holdDiameter : min(buttonDiameter, DictationHoldGeometry.slot)
        let swells = pose.isHolding && pose.showsHoldGuides && !pose.reducedMotion
        return TimelineView(.animation(minimumInterval: nil, paused: !swells || scenePhase != .active)) { context in
            let swell = swells ? level.step(to: DictationLevels.shared.level, at: context.date) : 0
            ZStack {
                Circle().fill(Palette.plate)
                Image(systemName: "mic.fill")
                    .font(.system(size: grown ? 24 : 16, weight: .semibold))
                    .foregroundStyle(Palette.onPlate)
            }
            .frame(width: diameter, height: diameter)
            .scaleEffect(1 + CGFloat(swell) * 0.1)
        }
        .scaleEffect(pose.reducedMotion || shown ? 1 : pose.isSentFromHold ? 0.5 : 0.8)
        .offset(y: pose.isSentFromHold && !pose.reducedMotion ? -36 : 0)
        .opacity(shown ? 1 : 0)
        .offset(pose.follow)
        .position(micCenter)
    }

    /// Filled when armed.
    private var lockTarget: some View {
        ZStack {
            Circle().fill(Palette.selected)
            Circle().fill(Palette.plate).opacity(pose.lockArmed ? 1 : 0)
            // Apart from whatever it floats over, an amber button too.
            Circle().strokeBorder(Palette.canvas, lineWidth: 2)
            Image(systemName: pose.lockArmed ? "lock.fill" : "lock.open.fill")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(pose.lockArmed ? Palette.onPlate : Palette.muted)
                .contentTransition(.symbolEffect(.replace))
        }
        .frame(width: DictationHoldGeometry.targetDiameter, height: DictationHoldGeometry.targetDiameter)
        .scaleEffect(pose.lockArmed && !pose.reducedMotion ? 1.1 : 1)
        .position(DictationHoldGeometry.lockCenter(aboveMic: micCenter))
    }
}

/// The bar and its hold layer fade in where they sit, as the composer folds;
/// they go by `DictationBarPresence`, so the removal itself is invisible.
struct DictationBarTransition: Transition {
    var reducedMotion: Bool

    func body(content: Content, phase: TransitionPhase) -> some View {
        content
            .opacity(phase.isIdentity ? 1 : 0)
            .scaleEffect(phase.isIdentity || reducedMotion ? 1 : 0.98)
    }

    static func appearing(reducedMotion: Bool) -> AnyTransition {
        .asymmetric(
            insertion: AnyTransition(Self(reducedMotion: reducedMotion))
                .animation(DictationMotion.fold(folding: true, reduced: reducedMotion)),
            removal: .identity
        )
    }
}

/// Leaving is state, not a removal transition: a removed view would ride the
/// composer's moving edge while it faded. Kept mounted, it fades out in
/// place, and `onLeft` runs once that has finished. Recording again
/// mid-fade, it comes back from where it is and stays.
struct DictationBarPresence: ViewModifier {
    var isLeaving: Bool
    var reducedMotion: Bool
    var onLeft: () -> Void = {}

    @State private var faded = false
    @State private var generation = 0

    func body(content: Content) -> some View {
        content
            .opacity(faded ? 0 : 1)
            .scaleEffect(faded && !reducedMotion ? 0.96 : 1)
            .allowsHitTesting(!isLeaving)
            .onChange(of: isLeaving, initial: true) { _, leaving in fade(out: leaving) }
    }

    private func fade(out leaving: Bool) {
        guard leaving || faded else { return }
        generation += 1
        let token = generation
        withAnimation(DictationMotion.micro(arriving: !leaving, reduced: reducedMotion), completionCriteria: .removed) {
            faded = leaving
        } completion: {
            if token == generation, leaving { onLeft() }
        }
    }
}
