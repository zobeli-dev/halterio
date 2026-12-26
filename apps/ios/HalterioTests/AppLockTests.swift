import Foundation
import Testing
@testable import Halterio

/// The app lock (Settings → Security): when it locks, what the cover shows,
/// and what waits for the unlock. No Face ID here: the rules are pure, and
/// the demo's lock unlocks without a prompt. Android's `AppLockTests` checks
/// the same cases.
struct AppLockStateTests {
    @Test func startsLockedOnlyWhenOn() {
        #expect(AppLockState(enabled: true).locked)
        #expect(!AppLockState(enabled: false).locked)
        #expect(AppLockState(enabled: true).grace == .oneMinute)
    }

    @Test func locksAgainAfterTheGracePeriod() {
        var state = unlocked(grace: .oneMinute)
        state.didEnterBackground(at: 1000)
        state.willEnterForeground(at: 1059)
        #expect(!state.locked)

        state.didEnterBackground(at: 2000)
        state.willEnterForeground(at: 2060)
        #expect(state.locked)
    }

    @Test func immediatelyLocksOnAnyTripAway() {
        var state = unlocked(grace: .immediately)
        state.didEnterBackground(at: 10)
        state.willEnterForeground(at: 10)
        #expect(state.locked)
    }

    @Test func fifteenMinutes() {
        var state = unlocked(grace: .fifteenMinutes)
        state.didEnterBackground(at: 0)
        state.willEnterForeground(at: 899)
        #expect(!state.locked)
        state.didEnterBackground(at: 1000)
        state.willEnterForeground(at: 1900)
        #expect(state.locked)
    }

    @Test func theGracePeriodCountsFromTheFirstTripAway() {
        // Two backgrounds without a foreground between them (a scene that
        // flickers) keep the first time.
        var state = unlocked(grace: .oneMinute)
        state.didEnterBackground(at: 0)
        state.didEnterBackground(at: 50)
        state.willEnterForeground(at: 70)
        #expect(state.locked)
    }

    @Test func aClockThatWentBackwardsLocks() {
        var state = unlocked(grace: .fifteenMinutes)
        state.didEnterBackground(at: 500)
        state.willEnterForeground(at: 100)
        #expect(state.locked)
    }

    @Test func offNeverLocks() {
        var state = AppLockState(enabled: false, grace: .immediately)
        state.didEnterBackground(at: 0)
        state.willEnterForeground(at: 10_000)
        #expect(!state.locked)
        #expect(!state.showsCover(active: false))
    }

    @Test func turningOnStartsUnlockedAndTurningOffUnlocks() {
        var state = AppLockState(enabled: false)
        state.turnOn()
        #expect(state.enabled && !state.locked)

        var locked = AppLockState(enabled: true)
        locked.turnOff()
        #expect(!locked.enabled && !locked.locked)
        locked.didEnterBackground(at: 0)
        locked.willEnterForeground(at: 1000)
        #expect(!locked.locked)
    }

    @Test func onlyASuccessUnlocks() {
        var state = AppLockState(enabled: true)
        state.beginAuthentication()
        state.endAuthentication(success: false, at: 0)
        #expect(state.locked)
        state.beginAuthentication()
        state.endAuthentication(success: true, at: 0)
        #expect(!state.locked)
    }

    @Test func thePromptsOwnTripAwayIsDecidedByItsAnswer() {
        // Android's credential screen takes the app to the background.
        var state = unlocked(grace: .immediately)
        state.beginAuthentication()
        state.didEnterBackground(at: 0)
        state.willEnterForeground(at: 5)
        #expect(!state.locked)
        state.endAuthentication(success: true, at: 5)
        #expect(!state.locked)

        // A cancel after a trip away counts it.
        state.beginAuthentication()
        state.didEnterBackground(at: 10)
        state.willEnterForeground(at: 12)
        state.endAuthentication(success: false, at: 12)
        #expect(state.locked)
    }

    @Test func aPromptCancelledInTheBackgroundIsDecidedOnReturn() {
        var state = unlocked(grace: .oneMinute)
        state.beginAuthentication()
        state.didEnterBackground(at: 0)
        state.endAuthentication(success: false, at: 1)
        #expect(!state.locked)
        state.willEnterForeground(at: 120)
        #expect(state.locked)
    }

    @Test func theCoverHidesTheAppWhenItIsntActive() {
        var state = unlocked(grace: .fifteenMinutes)
        #expect(!state.showsCover(active: true))
        // The app switcher, Control Center, the background.
        #expect(state.showsCover(active: false))
        // Face ID's own sheet makes the app inactive: no cover for that.
        state.beginAuthentication()
        #expect(!state.showsCover(active: false))
        // Locked, the cover is always up.
        #expect(AppLockState(enabled: true).showsCover(active: true))
    }

    @Test func changedBiometricsAskForThePasscode() {
        #expect(!AppLockState.needsPasscodeOnly(known: nil, current: "abc"))
        #expect(!AppLockState.needsPasscodeOnly(known: "abc", current: "abc"))
        #expect(AppLockState.needsPasscodeOnly(known: "abc", current: "def"))
        // Removed, or added where there were none.
        #expect(AppLockState.needsPasscodeOnly(known: "abc", current: nil))
        #expect(AppLockState.needsPasscodeOnly(known: "", current: "abc"))
        #expect(!AppLockState.needsPasscodeOnly(known: "", current: nil))
    }

    private func unlocked(grace: LockGrace) -> AppLockState {
        var state = AppLockState(enabled: true, grace: grace)
        state.beginAuthentication()
        state.endAuthentication(success: true, at: 0)
        return state
    }
}

@MainActor
struct AppLockModelTests {
    @Test func linksAndTapsWaitForTheUnlock() async {
        let app = AppModel(
            workspace: DemoBackend.makeWorkspace(speed: 0), wallpaper: WallpaperStore(directory: nil, sample: nil),
            lock: .demo(screen: "lock")
        )
        #expect(app.lock.isLocked)
        app.tab = .settings
        app.handle(URL(string: "halterio://pair?v=1")!)
        app.openFromNotification(hostID: "studio", threadID: "fix-auth")
        #expect(app.pairing == nil)
        #expect(app.tab == .settings)
        #expect(app.paths[.threads] == nil)

        await app.lock.unlock()
        #expect(!app.lock.isLocked)
        // In order: the pairing link, then the tap, which closes it.
        #expect(app.tab == .threads)
        #expect(app.paths[.threads] == [.thread("fix-auth")])
        #expect(app.pairing == nil)
    }

    @Test func turningItOnAndOffTakesACheck() async {
        let lock = AppLock.demo(screen: "lockSettings")
        #expect(lock.isEnabled && !lock.isLocked)
        #expect(lock.title == "Require Face ID")
        await lock.setEnabled(false)
        #expect(!lock.isEnabled)
        lock.grace = .fifteenMinutes
        #expect(lock.grace == .fifteenMinutes)
    }

    @Test func aPhoneWithoutAPasscodeCantTurnItOn() async {
        let lock = AppLock.demo(screen: "lockUnavailable")
        #expect(!lock.canTurnOn)
        await lock.setEnabled(true)
        #expect(!lock.isEnabled)
    }
}
