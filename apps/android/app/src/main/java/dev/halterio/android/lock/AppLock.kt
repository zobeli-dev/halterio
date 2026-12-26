package dev.halterio.android.lock

import android.app.KeyguardManager
import android.content.Context
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.UserNotAuthenticatedException
import android.util.Log
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

/** A few values on the phone: SharedPreferences in the app, a map in tests and the demo. */
interface LockPreferences {
    fun string(key: String): String?
    fun set(key: String, value: String?)

    class Memory(private val values: MutableMap<String, String> = mutableMapOf()) : LockPreferences {
        override fun string(key: String): String? = values[key]
        override fun set(key: String, value: String?) {
            if (value == null) values.remove(key) else values[key] = value
        }
    }

    class Shared(private val prefs: SharedPreferences) : LockPreferences {
        override fun string(key: String): String? = prefs.getString(key, null)
        override fun set(key: String, value: String?) {
            // Committed, not applied: a lock turned on must still be on if the process dies right after.
            prefs.edit().apply { if (value == null) remove(key) else putString(key, value) }.commit()
        }
    }
}

/** The phone's side: what it can do and its prompt. The demo and tests have none (no prompt, a fixed answer). */
interface LockPlatform {
    fun availability(): LockAvailability

    /** Whether the enrolled biometrics changed since [recordEnrollment] (or were added where there were none). */
    fun enrollmentChanged(): Boolean
    fun recordEnrollment()
    fun clearEnrollment()

    /** Shows the prompt; [done] gets null on success, "" for a cancel, else what to say. */
    fun authenticate(activity: FragmentActivity, title: String, credentialOnly: Boolean, done: (String?) -> Unit)
}

/**
 * Settings → Security: the optional lock (docs/design/mobile-app.md §4.4a),
 * fingerprint or face unlock with the phone's PIN, pattern or password as the
 * fallback. A UI gate: the links and notifications keep running behind it.
 * Main thread.
 */
class AppLock(
    private val prefs: LockPreferences,
    private val platform: LockPlatform?,
    /** The demo's fixed answer (no platform). */
    demoAvailability: LockAvailability = LockAvailability.Available(LockBiometry.FingerprintOrFace),
    private val clock: () -> Long = SystemClock::elapsedRealtime,
) {
    var state by mutableStateOf(AppLockState(prefs.string(ENABLED) == "1", LockGrace.of(prefs.string(GRACE))))
        private set
    var availability by mutableStateOf(platform?.availability() ?: demoAvailability)
        private set

    /** The last unlock failed for a reason worth saying (not a cancel). */
    var error by mutableStateOf<String?>(null)
        private set

    /** The activity is resumed (not paused under the recents screen or a dialog of another app). */
    var active by mutableStateOf(true)
        private set

    /** Runs after each unlock: the links and taps held while locked. */
    var onUnlock: (() -> Unit)? = null
    private var autoPromptPending = state.locked

    val isLocked: Boolean get() = state.locked
    val isEnabled: Boolean get() = state.enabled
    val showsCover: Boolean get() = state.showsCover(active)
    val canTurnOn: Boolean get() = availability is LockAvailability.Available
    val title: String get() = availability.biometry.title

    var grace: LockGrace
        get() = state.grace
        set(value) {
            state = state.copy(grace = value)
            prefs.set(GRACE, value.wire)
        }

    /** What the phone can do now (launch, and back in front: the person may have changed it meanwhile). */
    fun refresh() {
        platform?.let { availability = it.availability() }
    }

    fun started() {
        refresh()
        val wasBackground = state.inBackground
        state = state.willEnterForeground(clock())
        if (state.locked && wasBackground) autoPromptPending = true
    }

    fun stopped() {
        state = state.didEnterBackground(clock())
    }

    fun resumed(on: Boolean) {
        active = on
    }

    /** The lock screen asks once by itself when it comes up in front; after a cancel it waits for Unlock. */
    fun autoUnlock(activity: FragmentActivity) {
        if (!autoPromptPending || !state.locked || platform == null) return
        autoPromptPending = false
        unlock(activity)
    }

    fun unlock(activity: FragmentActivity?) {
        if (!state.locked) return
        authenticate(activity, "Unlock Halterio") { ok ->
            if (ok) {
                error = null
                onUnlock?.invoke()
            }
        }
    }

    /** The switch: on or off, each after a check, so nobody turns it on with someone else's finger or off without the owner. */
    fun setEnabled(on: Boolean, activity: FragmentActivity?) {
        if (on == state.enabled || (on && !canTurnOn)) return
        authenticate(activity, if (on) "Turn on the lock for Halterio" else "Turn off the lock for Halterio") { ok ->
            if (!ok) return@authenticate
            state = if (on) state.turnOn() else state.turnOff()
            prefs.set(ENABLED, if (on) "1" else null)
            if (!on) platform?.clearEnrollment()
        }
    }

    /** The prompt; the credential alone when the enrolled biometrics changed. Never unlocks without one of them. */
    private fun authenticate(activity: FragmentActivity?, title: String, done: (Boolean) -> Unit) {
        if (state.authenticating) return
        state = state.beginAuthentication()
        val platform = platform
        if (platform == null) {
            state = state.endAuthentication(true, clock())
            done(true)
            return
        }
        if (activity == null || availability !is LockAvailability.Available) {
            refresh()
            state = state.endAuthentication(false, clock())
            if (availability !is LockAvailability.Available) error = "Set a screen lock on this phone to unlock Halterio."
            done(false)
            return
        }
        val credentialOnly = platform.enrollmentChanged()
        if (credentialOnly) Log.i(TAG, "Enrolled biometrics changed: asking for the screen lock")
        platform.authenticate(activity, title, credentialOnly) { result ->
            val ok = result == null
            state = state.endAuthentication(ok, clock())
            if (ok) platform.recordEnrollment()
            if (ok) error = null else if (!result.isNullOrEmpty()) error = result
            done(ok)
        }
    }

    companion object {
        private const val TAG = "AppLock"
        private const val ENABLED = "lock.enabled"
        private const val GRACE = "lock.grace"

        fun live(context: Context): AppLock {
            val prefs = context.getSharedPreferences("lock", Context.MODE_PRIVATE)
            return AppLock(LockPreferences.Shared(prefs), AndroidLockPlatform(context.applicationContext, prefs))
        }

        /** The demo's lock, apart from the real one and new at each launch: on and locked for `lock`, on for `lockSettings`. */
        fun demo(screen: String?): AppLock {
            val prefs = LockPreferences.Memory()
            if (screen == "lock" || screen == "lockSettings") prefs.set(ENABLED, "1")
            val availability = if (screen == "lockUnavailable") {
                LockAvailability.Unavailable(LockBiometry.Fingerprint, "Set a screen lock on this phone to use this.")
            } else {
                LockAvailability.Available(LockBiometry.Fingerprint)
            }
            return AppLock(prefs, null, availability).apply {
                // Settings with the lock on, already unlocked.
                if (screen == "lockSettings") {
                    state = state.turnOn()
                    autoPromptPending = false
                }
            }
        }
    }
}

/** androidx.biometric's prompt, and a Keystore key that tells when the enrolled biometrics changed. */
class AndroidLockPlatform(private val context: Context, private val prefs: SharedPreferences) : LockPlatform {
    private val sdk = Build.VERSION.SDK_INT

    override fun availability(): LockAvailability {
        val enrolled = biometricEnrolled()
        val packages = context.packageManager
        val biometry = LockBiometry.of(
            enrolled,
            fingerprint = packages.hasSystemFeature(PackageManager.FEATURE_FINGERPRINT),
            face = sdk >= 29 && packages.hasSystemFeature(PackageManager.FEATURE_FACE),
        )
        val keyguard = ContextCompat.getSystemService(context, KeyguardManager::class.java)
        // The credential is the fallback, so a phone with a screen lock can always do it.
        return if (keyguard?.isDeviceSecure == true) {
            LockAvailability.Available(biometry)
        } else {
            LockAvailability.Unavailable(biometry, "Set a screen lock on this phone to use this.")
        }
    }

    private fun biometricEnrolled(): Boolean =
        BiometricManager.from(context).canAuthenticate(LockAuthenticators.biometric(sdk)) == BiometricManager.BIOMETRIC_SUCCESS

    override fun authenticate(activity: FragmentActivity, title: String, credentialOnly: Boolean, done: (String?) -> Unit) {
        val prompt = BiometricPrompt(
            activity, ContextCompat.getMainExecutor(activity),
            object : BiometricPrompt.AuthenticationCallback() {
                override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) = done(null)

                override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                    when (errorCode) {
                        BiometricPrompt.ERROR_USER_CANCELED, BiometricPrompt.ERROR_CANCELED, BiometricPrompt.ERROR_NEGATIVE_BUTTON -> done("")
                        BiometricPrompt.ERROR_NO_DEVICE_CREDENTIAL -> done("Set a screen lock on this phone to unlock Halterio.")
                        else -> {
                            Log.w("AppLock", "Unlock failed: $errorCode $errString")
                            done("Couldn’t unlock. Try again.")
                        }
                    }
                }
                // onAuthenticationFailed: a finger that didn't match; the prompt stays up for another try.
            },
        )
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setAllowedAuthenticators(LockAuthenticators.allowed(sdk, credentialOnly))
            .setConfirmationRequired(false)
            .build()
        try {
            prompt.authenticate(info)
        } catch (failure: Exception) {
            Log.w("AppLock", "Couldn't show the prompt", failure)
            done("Couldn’t unlock. Try again.")
        }
    }

    // A key that requires a strong biometric and is never used: Android invalidates it when a
    // biometric is enrolled or all are removed, which is how the app tells the set changed.

    override fun enrollmentChanged(): Boolean = when (prefs.getString(ENROLLMENT, null)) {
        null -> false
        NONE -> biometricEnrolled()
        else -> !keyStillValid()
    }

    override fun recordEnrollment() {
        runCatching { keyStore().deleteEntry(ALIAS) }
        val keyed = biometricEnrolled() && runCatching { createKey() }.onFailure { Log.w("AppLock", "No enrollment key", it) }.isSuccess
        prefs.edit().putString(ENROLLMENT, if (keyed) KEYED else NONE).apply()
    }

    override fun clearEnrollment() {
        runCatching { keyStore().deleteEntry(ALIAS) }
        prefs.edit().remove(ENROLLMENT).apply()
    }

    private fun keyStillValid(): Boolean = try {
        val key = keyStore().getKey(ALIAS, null) as? SecretKey
        if (key == null) {
            false
        } else {
            Cipher.getInstance("AES/GCM/NoPadding").init(Cipher.ENCRYPT_MODE, key)
            true
        }
    } catch (_: KeyPermanentlyInvalidatedException) {
        false
    } catch (_: UserNotAuthenticatedException) {
        true
    } catch (failure: Exception) {
        // Unsure: ask for the credential, never less.
        Log.w("AppLock", "Enrollment key unreadable", failure)
        false
    }

    private fun createKey() {
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
            .apply { if (sdk >= 30) setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG) }
            .build()
        KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").apply { init(spec) }.generateKey()
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private companion object {
        const val ALIAS = "halterio-lock-enrollment"
        const val ENROLLMENT = "lock.enrollment"
        const val KEYED = "key"
        const val NONE = "none"
    }
}
