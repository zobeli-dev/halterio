package dev.halterio.android.notifications

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CompletableDeferred

/**
 * Settings → Notifications: the switches, kept on this phone, and what Android
 * allows. Notifications start off; the first switch turned on asks Android
 * (API 33+), never at launch. Main thread.
 */
class NotificationSettings(
    private val context: Context,
    private val prefs: SharedPreferences,
    /** The demo shows the page with a permission it was told, not the real one. */
    private val fixedPermission: Permission? = null,
) {
    enum class Permission { NotDetermined, Denied, Allowed }

    var preferences by mutableStateOf(load())
        private set
    var permission by mutableStateOf(fixedPermission ?: Permission.NotDetermined)
        private set

    /**
     * Shows Android's permission prompt; set by the Notifications page while
     * it's on screen (an ActivityResult launcher needs an activity).
     * [answered] completes it.
     */
    var requester: (() -> Unit)? = null
    private var asking: CompletableDeferred<Boolean>? = null

    init {
        refresh()
    }

    /** Whether `category` notifies: switched on and allowed by Android. */
    fun isOn(category: NotificationCategory): Boolean = permission != Permission.Denied && category in preferences.categories

    fun isOn(computer: String): Boolean = computer !in preferences.mutedComputers

    /** What the notifier applies: nothing while Android says no. */
    val effective: NotificationPreferences
        get() = if (permission == Permission.Allowed) preferences else NotificationPreferences()

    suspend fun set(category: NotificationCategory, on: Boolean) {
        if (on && !askIfNeeded()) return
        preferences = preferences.copy(categories = if (on) preferences.categories + category else preferences.categories - category)
        save()
    }

    suspend fun set(computer: String, on: Boolean) {
        if (on) askIfNeeded()
        preferences = preferences.copy(mutedComputers = if (on) preferences.mutedComputers - computer else preferences.mutedComputers + computer)
        save()
    }

    /** Read what Android allows now (launch, and back from Android settings). */
    fun refresh() {
        if (fixedPermission != null) return
        permission = when {
            NotificationManagerCompat.from(context).areNotificationsEnabled() -> Permission.Allowed
            // Never asked: the prompt can still say yes.
            Build.VERSION.SDK_INT >= 33 && !granted() && !prefs.getBoolean(KEY_ASKED, false) -> Permission.NotDetermined
            else -> Permission.Denied
        }
    }

    /** Android settings → Apps → Halterio → Notifications. */
    fun openSystemSettings(from: Context) {
        val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
            .putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
        runCatching { from.startActivity(intent) }
    }

    /** The prompt's answer. */
    fun answered(granted: Boolean) {
        asking?.complete(granted)
        asking = null
    }

    /** Asks Android the first time; true when notifications may be shown. */
    private suspend fun askIfNeeded(): Boolean {
        if (fixedPermission != null) {
            if (permission == Permission.NotDetermined) permission = Permission.Allowed
            return permission == Permission.Allowed
        }
        refresh()
        val requester = requester
        if (permission == Permission.NotDetermined && requester != null) {
            val answer = CompletableDeferred<Boolean>()
            asking?.cancel()
            asking = answer
            prefs.edit().putBoolean(KEY_ASKED, true).apply()
            requester()
            answer.await()
            refresh()
        }
        return permission == Permission.Allowed
    }

    private fun granted(): Boolean =
        Build.VERSION.SDK_INT < 33 ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    private fun load() = NotificationPreferences(
        categories = prefs.getStringSet(KEY_CATEGORIES, emptySet()).orEmpty().mapNotNull(NotificationCategory::of).toSet(),
        mutedComputers = prefs.getStringSet(KEY_MUTED, emptySet()).orEmpty().toSet(),
    )

    private fun save() {
        prefs.edit()
            .putStringSet(KEY_CATEGORIES, preferences.categories.map { it.wire }.toSet())
            .putStringSet(KEY_MUTED, preferences.mutedComputers)
            .apply()
    }

    companion object {
        const val KEY_CATEGORIES = "notifications.categories"
        const val KEY_MUTED = "notifications.mutedComputers"
        private const val KEY_ASKED = "notifications.asked"

        fun live(context: Context) =
            NotificationSettings(context.applicationContext, context.getSharedPreferences("notifications", Context.MODE_PRIVATE))

        /**
         * The demo's switches live apart from the real ones and start over at
         * each launch: Needs you and Finished on, one computer off, and
         * Android's answer as `permission` says (null: the real one).
         */
        fun demo(context: Context, permission: Permission?): NotificationSettings {
            val prefs = context.getSharedPreferences("demo-notifications", Context.MODE_PRIVATE)
            prefs.edit().clear()
                .putStringSet(KEY_CATEGORIES, setOf(NotificationCategory.NeedsYou.wire, NotificationCategory.Finished.wire))
                .putStringSet(KEY_MUTED, setOf("build-box"))
                .commit()
            return NotificationSettings(context.applicationContext, prefs, permission)
        }
    }
}
