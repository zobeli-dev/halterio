package dev.halterio.android.lock

import androidx.biometric.BiometricManager.Authenticators

/** How long the app may stay in the background before it locks again (Settings → Security). The iOS app's `LockGrace`. */
enum class LockGrace(val seconds: Long, val title: String, val wire: String) {
    Immediately(0, "Immediately", "immediately"),
    OneMinute(60, "After 1 minute", "1m"),
    FifteenMinutes(900, "After 15 minutes", "15m");

    companion object {
        val Default = OneMinute
        fun of(wire: String?): LockGrace = entries.firstOrNull { it.wire == wire } ?: Default
    }
}

/**
 * The app lock's state (docs/design/mobile-app.md §4.4a): pure, so the grace
 * period and the lock's moments are unit-tested without a fingerprint. Times
 * are milliseconds on `SystemClock.elapsedRealtime()`, which counts through
 * sleep and can't be set back. The lock is a UI gate: the links keep running
 * behind it. The same rules as the iOS app's `AppLockState`.
 */
data class AppLockState(
    val enabled: Boolean,
    val grace: LockGrace = LockGrace.Default,
    /** The lock screen is up. At launch the app starts locked when the lock is on. */
    val locked: Boolean = enabled,
    /** When the app last left the foreground, while the lock was on. */
    val backgroundedAt: Long? = null,
    val inBackground: Boolean = false,
    /** The prompt is on screen: leaving for it (the credential screen) isn't leaving the app, and the cover stays down. */
    val authenticating: Boolean = false,
) {
    fun didEnterBackground(now: Long): AppLockState =
        copy(inBackground = true, backgroundedAt = if (enabled && backgroundedAt == null) now else backgroundedAt)

    /** Back in front: locks when the app was away for the grace period or longer. A clock that went backwards locks too. */
    fun willEnterForeground(now: Long): AppLockState {
        val front = copy(inBackground = false)
        // The prompt's own trip out is decided when it answers.
        return if (authenticating) front else front.settle(now)
    }

    fun beginAuthentication(): AppLockState = copy(authenticating = true)

    /** A success unlocks; a cancel or failure leaves things as they were, counting a trip away meanwhile. */
    fun endAuthentication(success: Boolean, now: Long): AppLockState {
        val done = copy(authenticating = false)
        return when {
            success -> done.copy(locked = false, backgroundedAt = null)
            !done.inBackground -> done.settle(now)
            else -> done
        }
    }

    /** Turned on in Settings, after a check: unlocked, from now. */
    fun turnOn(): AppLockState = copy(enabled = true, locked = false, backgroundedAt = null)

    /** Turned off in Settings, after a check. */
    fun turnOff(): AppLockState = copy(enabled = false, locked = false, backgroundedAt = null)

    /** Whether the cover hides the app: while locked, and, with the lock on, whenever it isn't in front, unless the cause is our own prompt. */
    fun showsCover(active: Boolean): Boolean = locked || (enabled && !active && !authenticating)

    private fun settle(now: Long): AppLockState {
        val since = backgroundedAt
        if (!enabled || since == null) return copy(backgroundedAt = null)
        val away = now - since
        return copy(locked = locked || away < 0 || away >= grace.seconds * 1000, backgroundedAt = null)
    }
}

/** What BiometricPrompt may accept. Pure (the platform's rules per API level), tested. */
object LockAuthenticators {
    /**
     * A strong biometric or the device's PIN, pattern or password; the
     * credential alone after the enrolled biometrics changed (API 30+, the
     * first that can ask for it alone). Android 9–10 can't combine a strong
     * biometric with the credential, so there it's any biometric with it.
     */
    fun allowed(sdk: Int, credentialOnly: Boolean): Int = when {
        credentialOnly && sdk >= 30 -> Authenticators.DEVICE_CREDENTIAL
        sdk in 28..29 -> Authenticators.BIOMETRIC_WEAK or Authenticators.DEVICE_CREDENTIAL
        else -> Authenticators.BIOMETRIC_STRONG or Authenticators.DEVICE_CREDENTIAL
    }

    /** The biometric part of [allowed], for telling whether one is enrolled. */
    fun biometric(sdk: Int): Int = if (sdk in 28..29) Authenticators.BIOMETRIC_WEAK else Authenticators.BIOMETRIC_STRONG
}

/** What unlocks the app on this phone, for the switch's title. */
enum class LockBiometry(val title: String, val check: String) {
    Fingerprint("Require fingerprint", "fingerprint"),
    Face("Require face unlock", "face unlock"),
    FingerprintOrFace("Require fingerprint or face unlock", "fingerprint or face unlock"),
    Biometric("Require biometric unlock", "biometric unlock"),

    /** No biometrics enrolled: the PIN, pattern or password. */
    ScreenLock("Require screen lock", "screen lock");

    companion object {
        fun of(enrolled: Boolean, fingerprint: Boolean, face: Boolean): LockBiometry = when {
            !enrolled -> ScreenLock
            fingerprint && face -> FingerprintOrFace
            fingerprint -> Fingerprint
            face -> Face
            else -> Biometric
        }
    }
}

sealed interface LockAvailability {
    val biometry: LockBiometry

    data class Available(override val biometry: LockBiometry) : LockAvailability

    /** The one-line reason the switch can't be turned on. */
    data class Unavailable(override val biometry: LockBiometry, val reason: String) : LockAvailability
}
