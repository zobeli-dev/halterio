package dev.halterio.android

import androidx.biometric.BiometricManager.Authenticators
import dev.halterio.android.lock.AppLock
import dev.halterio.android.lock.AppLockState
import dev.halterio.android.lock.LockAuthenticators
import dev.halterio.android.lock.LockAvailability
import dev.halterio.android.lock.LockBiometry
import dev.halterio.android.lock.LockGrace
import dev.halterio.android.lock.LockPreferences
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The app lock (Settings → Security): when it locks, what the cover shows, and what waits for the
 * unlock. No fingerprint here: the rules are pure, and the demo's lock unlocks without a prompt.
 * The iOS app's `AppLockTests` checks the same cases.
 */
class AppLockTests {
    private fun unlocked(grace: LockGrace): AppLockState =
        AppLockState(enabled = true, grace = grace).beginAuthentication().endAuthentication(true, 0)

    @Test
    fun startsLockedOnlyWhenOn() {
        assertTrue(AppLockState(enabled = true).locked)
        assertFalse(AppLockState(enabled = false).locked)
        assertEquals(LockGrace.OneMinute, AppLockState(enabled = true).grace)
    }

    @Test
    fun locksAgainAfterTheGracePeriod() {
        var state = unlocked(LockGrace.OneMinute)
        state = state.didEnterBackground(1_000).willEnterForeground(60_999)
        assertFalse(state.locked)
        state = state.didEnterBackground(100_000).willEnterForeground(160_000)
        assertTrue(state.locked)
    }

    @Test
    fun immediatelyLocksOnAnyTripAway() {
        assertTrue(unlocked(LockGrace.Immediately).didEnterBackground(10).willEnterForeground(10).locked)
    }

    @Test
    fun fifteenMinutes() {
        val state = unlocked(LockGrace.FifteenMinutes)
        assertFalse(state.didEnterBackground(0).willEnterForeground(899_999).locked)
        assertTrue(state.didEnterBackground(0).willEnterForeground(900_000).locked)
    }

    @Test
    fun theGracePeriodCountsFromTheFirstTripAway() {
        val state = unlocked(LockGrace.OneMinute).didEnterBackground(0).didEnterBackground(50_000).willEnterForeground(70_000)
        assertTrue(state.locked)
    }

    @Test
    fun aClockThatWentBackwardsLocks() {
        assertTrue(unlocked(LockGrace.FifteenMinutes).didEnterBackground(500_000).willEnterForeground(100_000).locked)
    }

    @Test
    fun offNeverLocks() {
        val state = AppLockState(enabled = false, grace = LockGrace.Immediately).didEnterBackground(0).willEnterForeground(10_000_000)
        assertFalse(state.locked)
        assertFalse(state.showsCover(active = false))
    }

    @Test
    fun turningOnStartsUnlockedAndTurningOffUnlocks() {
        val on = AppLockState(enabled = false).turnOn()
        assertTrue(on.enabled && !on.locked)
        val off = AppLockState(enabled = true).turnOff()
        assertTrue(!off.enabled && !off.locked)
        assertFalse(off.didEnterBackground(0).willEnterForeground(1_000_000).locked)
    }

    @Test
    fun onlyASuccessUnlocks() {
        var state = AppLockState(enabled = true)
        state = state.beginAuthentication().endAuthentication(false, 0)
        assertTrue(state.locked)
        state = state.beginAuthentication().endAuthentication(true, 0)
        assertFalse(state.locked)
    }

    @Test
    fun thePromptsOwnTripAwayIsDecidedByItsAnswer() {
        // The credential screen (Android 9–10) takes the app to the background.
        var state = unlocked(LockGrace.Immediately).beginAuthentication().didEnterBackground(0).willEnterForeground(5_000)
        assertFalse(state.locked)
        state = state.endAuthentication(true, 5_000)
        assertFalse(state.locked)
        // A cancel after a trip away counts it.
        state = state.beginAuthentication().didEnterBackground(10_000).willEnterForeground(12_000).endAuthentication(false, 12_000)
        assertTrue(state.locked)
    }

    @Test
    fun aPromptCancelledInTheBackgroundIsDecidedOnReturn() {
        var state = unlocked(LockGrace.OneMinute).beginAuthentication().didEnterBackground(0).endAuthentication(false, 1_000)
        assertFalse(state.locked)
        state = state.willEnterForeground(120_000)
        assertTrue(state.locked)
    }

    @Test
    fun theCoverHidesTheAppWhenItIsntInFront() {
        val state = unlocked(LockGrace.FifteenMinutes)
        assertFalse(state.showsCover(active = true))
        assertTrue(state.showsCover(active = false))
        // The prompt itself pauses the activity on some phones: no cover for that.
        assertFalse(state.beginAuthentication().showsCover(active = false))
        assertTrue(AppLockState(enabled = true).showsCover(active = true))
    }

    @Test
    fun whatThePromptAccepts() {
        val strong = Authenticators.BIOMETRIC_STRONG or Authenticators.DEVICE_CREDENTIAL
        assertEquals(strong, LockAuthenticators.allowed(26, credentialOnly = false))
        assertEquals(Authenticators.BIOMETRIC_WEAK or Authenticators.DEVICE_CREDENTIAL, LockAuthenticators.allowed(29, credentialOnly = false))
        assertEquals(strong, LockAuthenticators.allowed(36, credentialOnly = false))
        // Changed biometrics: the credential alone, where Android can ask for it alone.
        assertEquals(Authenticators.DEVICE_CREDENTIAL, LockAuthenticators.allowed(30, credentialOnly = true))
        assertEquals(Authenticators.BIOMETRIC_WEAK or Authenticators.DEVICE_CREDENTIAL, LockAuthenticators.allowed(29, credentialOnly = true))
    }

    @Test
    fun theSwitchSaysWhatUnlocks() {
        assertEquals("Require fingerprint", LockBiometry.of(enrolled = true, fingerprint = true, face = false).title)
        assertEquals("Require face unlock", LockBiometry.of(enrolled = true, fingerprint = false, face = true).title)
        assertEquals("Require fingerprint or face unlock", LockBiometry.of(enrolled = true, fingerprint = true, face = true).title)
        assertEquals("Require screen lock", LockBiometry.of(enrolled = false, fingerprint = true, face = true).title)
    }

    @Test
    fun theSettingIsKeptAndTheUnlockReleasesWhatWasHeld() {
        val prefs = LockPreferences.Memory()
        var now = 0L
        val lock = AppLock(prefs, null, LockAvailability.Available(LockBiometry.Fingerprint)) { now }
        assertFalse(lock.isEnabled)
        lock.setEnabled(true, null)
        assertTrue(lock.isEnabled && !lock.isLocked)
        lock.grace = LockGrace.Immediately

        // A new launch reads it back, locked.
        val relaunched = AppLock(prefs, null) { now }
        assertTrue(relaunched.isLocked)
        assertEquals(LockGrace.Immediately, relaunched.grace)

        var released = 0
        relaunched.onUnlock = { released++ }
        relaunched.unlock(null)
        assertFalse(relaunched.isLocked)
        assertEquals(1, released)

        relaunched.stopped()
        now = 1
        relaunched.started()
        assertTrue(relaunched.isLocked)

        relaunched.setEnabled(false, null)
        assertFalse(relaunched.isEnabled)
        assertFalse(AppLock(prefs, null).isEnabled)
    }

    @Test
    fun aPhoneWithoutAScreenLockCantTurnItOn() {
        val lock = AppLock.demo("lockUnavailable")
        assertFalse(lock.canTurnOn)
        lock.setEnabled(true, null)
        assertFalse(lock.isEnabled)
    }
}
