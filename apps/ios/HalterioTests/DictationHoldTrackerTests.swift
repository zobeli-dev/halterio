// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
import CoreGraphics
import Foundation
import Testing
@testable import Halterio

/// Holding the mic: progress toward lock (up) and cancel (left) follows the
/// finger wherever it goes; the leading target arms at its line, with
/// hysteresis on the way back and no axis latch.
struct DictationHoldTrackerTests {
    private func track(_ points: [(CGFloat, CGFloat)]) -> DictationHoldTracker {
        var tracker = DictationHoldTracker()
        for (x, y) in points { tracker.update(CGSize(width: x, height: y)) }
        return tracker
    }

    /// Every armed state along a path, in order, without repeats.
    private func arms(_ points: [(CGFloat, CGFloat)]) -> [DictationHoldTracker.Arm?] {
        var tracker = DictationHoldTracker()
        var seen: [DictationHoldTracker.Arm?] = [nil]
        for (x, y) in points {
            tracker.update(CGSize(width: x, height: y))
            if seen.last! != tracker.armed { seen.append(tracker.armed) }
        }
        return seen
    }

    @Test func slidingUpArmsLockAt56Points() {
        #expect(track([(0, -20), (0, -55)]).armed == nil)
        #expect(track([(0, -20), (0, -56)]).armed == .lock)
    }

    @Test func slidingLeftArmsCancelAt96Points() {
        #expect(track([(-20, 0), (-95, 0)]).armed == nil)
        #expect(track([(-20, 0), (-96, 0)]).armed == .cancel)
    }

    @Test func eachDisarmsNinePointsShortOfItsLine() {
        #expect(track([(0, -60), (0, -48)]).armed == .lock)
        #expect(track([(0, -60), (0, -46)]).armed == nil)
        #expect(track([(-100, 0), (-88, 0)]).armed == .cancel)
        #expect(track([(-100, 0), (-86, 0)]).armed == nil)
    }

    /// One drag: past cancel, then up past lock, without returning to the start.
    @Test func oneDragSwingsFromCancelToLock() {
        let path = [(-40, 0), (-100, 0), (-100, -20), (-90, -50), (-70, -80), (-40, -100)].map { (CGFloat($0.0), CGFloat($0.1)) }
        #expect(arms(path) == [nil, .cancel, .lock], "Cancel hands straight over to lock")
        #expect(track(path).armed == .lock)
    }

    @Test func andBackFromLockToCancel() {
        let path = [(0, -70), (-40, -70), (-90, -40), (-110, -10)].map { (CGFloat($0.0), CGFloat($0.1)) }
        #expect(arms(path).last! == .cancel)
        #expect(arms(path).contains(.lock))
    }

    /// Reversing toward the start disarms; coming back out re-arms.
    @Test func reversingDisarmsAndReArms() {
        #expect(arms([(0, -60), (0, -20), (0, -60)]) == [nil, .lock, nil, .lock])
        #expect(arms([(-100, 0), (-40, 0), (-100, 0)]) == [nil, .cancel, nil, .cancel])
    }

    /// The leading target wins a diagonal; none arms until one reaches its line.
    @Test func theLeadingTargetWinsADiagonal() {
        #expect(track([(-60, -60)]).armed == .lock)
        #expect(track([(-120, -40)]).armed == .cancel)
        #expect(track([(-40, -40)]).armed == nil)
    }

    /// A finger trembling on a line or on the boundary between the two arms
    /// once and stays put.
    @Test func jitterAtABoundaryNeverFlickers() {
        let onTheLockLine = (0..<20).map { (CGFloat(0), CGFloat($0 % 2 == 0 ? -56 : -52)) }
        #expect(arms(onTheLockLine) == [nil, .lock])
        // Both past their lines, near equal progress (lock 1.43, cancel 1.40–1.50).
        let betweenThem = (0..<20).map { (CGFloat($0 % 2 == 0 ? -134 : -144), CGFloat(-80)) }
        #expect(arms(betweenThem).count == 2)
    }

    /// Feedback blends between the targets near 45° instead of switching.
    @Test func feedbackBlendsAroundTheDiagonal() {
        #expect(DictationHoldTracker.weights(CGSize(width: 0, height: -50)).lock == 1)
        #expect(DictationHoldTracker.weights(CGSize(width: -50, height: 0)).cancel == 1)
        let diagonal = DictationHoldTracker.weights(CGSize(width: -50, height: -50))
        #expect(abs(diagonal.lock - 0.5) < 0.01)
        let nearUp = DictationHoldTracker.weights(CGSize(width: -30, height: -50)).lock
        #expect(nearUp > 0.5 && nearUp < 1)
    }

    @Test func onlyShortStillPressesAreTaps() {
        #expect(track([(2, 3)]).isTap(after: 0.2))
        #expect(!track([(2, 3)]).isTap(after: 0.31))
        #expect(!track([(12, 0), (2, 0)]).isTap(after: 0.2))
        #expect(!track([(0, -20), (0, -60)]).isTap(after: 0.2))
    }

    /// The system taking the touch (Control Center, a call banner, another
    /// finger, a scroll view, the app leaving) is not a lift, whenever it comes.
    @Test func aCancelledTouchIsNeverATapOrARelease() {
        let still = track([(2, 3)])
        #expect(still.ending(after: 0.1, cancelled: true) == .interrupted)
        #expect(still.ending(after: 1.2, cancelled: true) == .interrupted)
        #expect(track([(0, -20), (0, -60)]).ending(after: 1.2, cancelled: true) == .interrupted)
        #expect(still.ending(after: 0.1, cancelled: false) == .tap)
        #expect(still.ending(after: 1.2, cancelled: false) == .release)
    }

    /// A quick tap never shows the circle or the lock target; a sustained
    /// hold does, and leaving puts them away.
    @Test func theGuidesFollowTheHold() {
        var pose = DictationBarPose(live: .init(id: 1, key: "fix-auth"))
        #expect(!pose.guidesShown && !pose.showsGrownCircle)
        pose.showsHoldGuides = true
        #expect(pose.guidesShown && pose.showsGrownCircle)
        pose.live.hold.isLocked = true
        #expect(!pose.guidesShown && !pose.isHolding)
        pose.live.hold.isLocked = false
        pose.isLeaving = true
        #expect(!pose.guidesShown && !pose.showsGrownCircle)
    }

    @Test func theBarKnowsHowItWasLockedAndHowItEnds() {
        var pose = DictationBarPose(live: .init(id: 1, key: "fix-auth"))
        pose.live.hold = .init(isLocked: true)
        #expect(!pose.lockedBySliding)
        pose.live.hold.armed = .lock
        #expect(pose.lockedBySliding)
        pose.live.phase = .finishing(send: nil)
        #expect(pose.isFinishing && !pose.isSending)
        pose.live.phase = .finishing(send: .standard)
        #expect(pose.isSending && !pose.isSentFromHold)
        pose.live.hold = .init()
        #expect(pose.isSentFromHold)
    }
}

/// The mic's press reports each ending once, including when the mic's view
/// goes away mid-press and UIKit reports nothing more.
@MainActor
struct MicPressTests {
    private final class Events {
        var log: [String] = []
    }

    private func press(_ events: Events) -> MicPress {
        MicPress(callbacks: MicPressCallbacks(
            onBegan: { events.log.append("began") },
            onDrag: { _ in },
            onArmed: { _ in },
            onReleased: { events.log.append("released") },
            onLocked: { events.log.append("locked") },
            onInterrupted: { events.log.append("interrupted") }
        ))
    }

    @Test func aPressTornDownMidHoldEndsAsAnInterruption() async {
        let events = Events()
        var held: MicPress? = press(events)
        held?.began()
        held = nil
        await Task.yield()
        #expect(events.log == ["began", "interrupted"])
    }

    @Test func aFinishedPressTornDownReportsNothingMore() async {
        let events = Events()
        var tapped: MicPress? = press(events)
        tapped?.began()
        tapped?.ended(after: 0.05, cancelled: false)
        tapped = nil
        await Task.yield()
        #expect(events.log == ["began", "locked"])
    }

    @Test func aHeldReleaseAndASystemCancelEndOnce() {
        let events = Events()
        let held = press(events)
        held.began()
        held.ended(after: 1, cancelled: false)
        held.ended(after: 1, cancelled: true)
        held.began()
        held.ended(after: 1, cancelled: true)
        #expect(events.log == ["began", "released", "began", "interrupted"])
    }
}
