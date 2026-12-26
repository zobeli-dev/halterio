package dev.halterio.android.notifications

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import dev.halterio.android.app.HalterioApplication

/**
 * Allow and Deny on a permission request's notification (not exported: only
 * the notification's explicit, immutable PendingIntent reaches it). The
 * answer can take a few seconds (the link may have to come up first), so
 * the broadcast stays open until the computer took it or couldn't.
 */
class NotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val allow = when (intent.action) {
            Notifier.ACTION_ALLOW -> true
            Notifier.ACTION_DENY -> false
            else -> return
        }
        val (hostId, threadId) = intent.dataString?.let(NotificationRules::parseThreadUri) ?: return
        val requestId = intent.getStringExtra(Notifier.EXTRA_REQUEST).orEmpty()
        val pending = goAsync()
        HalterioApplication.notifier(context).answer(threadId, hostId, requestId, allow) { pending.finish() }
    }
}
