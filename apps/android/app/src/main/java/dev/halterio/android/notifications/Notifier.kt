package dev.halterio.android.notifications

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import dev.halterio.android.R
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LaunchOptions
import dev.halterio.android.app.MainActivity
import dev.halterio.android.design.Palette
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.Workspace
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import androidx.compose.ui.graphics.toArgb

/**
 * Raises local notifications from the open link (docs/design/mobile-app.md
 * §4.9, §7 path 1). No server: it works while the app's process runs. Once
 * Android stops it, nothing arrives until the app runs again. One per
 * process ([dev.halterio.android.app.HalterioApplication]), so a notification's
 * Allow or Deny reaches the live workspace without an activity. Main thread.
 */
class Notifier(private val context: Context) {
    var settings by mutableStateOf(NotificationSettings.live(context))
        private set

    /** The app whose sessions notify; null until an activity (or an answer from a notification) makes one. */
    var app: AppModel? = null
        private set
    private val workspace: Workspace? get() = app?.workspace
    private val manager = NotificationManagerCompat.from(context)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    /** The activity is resumed: the session on screen never notifies. */
    var inForeground = false
        private set

    /** Notifications that said "Needs you" before their request arrived, held a moment so the request can make them answerable. */
    private val waiting = mutableMapOf<String, Job>()

    /** Sessions whose plain "Needs you" was shown: their request replaces it without a second sound. */
    private val shownWaiting = mutableSetOf<String>()
    private var lastOnScreen: String? = null
    private var watching: Job? = null

    /** One channel per category; creating them asks nothing. */
    fun createChannels() {
        val system = context.getSystemService(NotificationManager::class.java) ?: return
        for (category in NotificationCategory.entries) {
            val importance = if (category == NotificationCategory.NeedsYou) NotificationManager.IMPORTANCE_HIGH else NotificationManager.IMPORTANCE_DEFAULT
            system.createNotificationChannel(
                NotificationChannel(channel(category), category.title, importance).apply {
                    description = category.detail
                    // MB-5: a locked phone shows that a session needs you, never what it asks.
                    lockscreenVisibility = android.app.Notification.VISIBILITY_PRIVATE
                },
            )
        }
    }

    /** A new app (launch, or a demo screen starting over): its sessions notify from now on. */
    fun attach(app: AppModel, settings: NotificationSettings) {
        this.app?.workspace?.onThreadsChange = null
        watching?.cancel()
        for (job in waiting.values) job.cancel()
        waiting.clear()
        shownWaiting.clear()
        this.app = app
        this.settings = settings
        app.workspace.onThreadsChange = { old -> threadsChanged(old) }
        app.account.onJoinRequest = { request -> postJoinRequest(request) }
        // Opening a session takes its notification out of the shade.
        watching = scope.launch { snapshotFlow { app.workspace.openThreadId }.collect { withdrawOnScreen() } }
    }

    fun foregroundChanged(resumed: Boolean) {
        inForeground = resumed
        app?.account?.inForeground = resumed
        if (resumed) {
            // Back from Android settings, maybe with notifications turned on.
            settings.refresh()
            withdrawOnScreen()
        }
    }

    // Sessions → notifications

    private fun threadsChanged(old: List<ThreadSummary>) {
        val workspace = workspace ?: return
        val context = NotificationRules.Context(
            preferences = settings.effective,
            onScreen = if (inForeground) workspace.openThreadId else null,
            snoozed = workspace.threads.filter { workspace.isSnoozed(it) }.map { it.id }.toSet(),
            computerNames = workspace.hosts.associate { it.id to it.name },
        )
        val plan = NotificationRules.plan(
            old.map(NotificationRules::Snapshot), workspace.threads.map(NotificationRules::Snapshot), context,
        )
        withdraw(plan.withdraw)
        for (event in plan.deliver) deliver(event)
        withdrawOnScreen()
    }

    private fun withdrawOnScreen() {
        val onScreen = if (inForeground) workspace?.openThreadId else null
        if (onScreen != null && onScreen != lastOnScreen) withdraw(listOf(onScreen))
        lastOnScreen = onScreen
    }

    private fun deliver(event: NotificationEvent) {
        waiting.remove(event.threadId)?.cancel()
        if (event.kind == NotificationEvent.Kind.Waiting) {
            // Give the request a moment to arrive, then say what is known.
            waiting[event.threadId] = scope.launch {
                delay(2_000)
                waiting.remove(event.threadId)
                shownWaiting += event.threadId
                post(event)
            }
            return
        }
        val quiet = shownWaiting.remove(event.threadId) && event.category == NotificationCategory.NeedsYou
        post(event, quiet)
    }

    private fun withdraw(threadIds: List<String>) {
        for (id in threadIds) {
            waiting.remove(id)?.cancel()
            shownWaiting -= id
            manager.cancel(tag(id), ID)
        }
    }

    /** One notification per session: a newer one replaces the older. */
    fun post(event: NotificationEvent, quiet: Boolean = false) {
        // The session on screen says it itself.
        if (inForeground && workspace?.openThreadId == event.threadId) return
        val builder = base(event.category, event.title, event.hostId, event.threadId)
            .setSubText(listOf(event.computer, event.category.title).filter { it.isNotEmpty() }.joinToString(" · "))
            .setContentText(event.body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(event.body))
            .setSilent(quiet)
        when (val kind = event.kind) {
            // Before Android 12 an action can't require the phone to be unlocked: with the app lock on,
            // a permission request offers Open (through the lock) instead of Allow and Deny.
            is NotificationEvent.Kind.Permission -> if (app?.lock?.isEnabled == true && android.os.Build.VERSION.SDK_INT < 31) {
                builder.addAction(openAction(event.hostId, event.threadId))
            } else {
                builder.addAction(answerAction(ACTION_ALLOW, "Allow", event.hostId, event.threadId, kind.requestId))
                builder.addAction(answerAction(ACTION_DENY, "Deny", event.hostId, event.threadId, kind.requestId))
            }
            is NotificationEvent.Kind.Question, NotificationEvent.Kind.Waiting -> builder.addAction(openAction(event.hostId, event.threadId))
            else -> Unit
        }
        notify(event.threadId, builder)
    }

    /**
     * A device asks to join the account (account lock,
     * one-connection-model.md §6): opening it opens the app's Settings,
     * where Approve and Deny are.
     */
    fun postJoinRequest(request: dev.halterio.android.account.JoinRequest) {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse("halterio://settings"), context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val open = PendingIntent.getActivity(context, 1, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val builder = NotificationCompat.Builder(context, channel(NotificationCategory.NeedsYou))
            .setSmallIcon(R.drawable.ic_notification)
            .setColor(Palette.accent.toArgb())
            .private(NotificationCategory.NeedsYou, NotificationRules.JOIN_LOCK_SCREEN_TEXT)
            .setContentTitle(request.title)
            .setContentText("${request.kindLabel} · Code ${request.code}. Approve or deny it in Settings.")
            .setContentIntent(open)
            .setAutoCancel(true)
        if (!manager.areNotificationsEnabled()) return
        try {
            manager.notify("join.${request.id}", ID, builder.build())
        } catch (_: SecurityException) {
        }
    }

    private fun base(category: NotificationCategory, title: String, hostId: String, threadId: String) =
        NotificationCompat.Builder(context, channel(category))
            .setSmallIcon(R.drawable.ic_notification)
            .setColor(Palette.accent.toArgb())
            .private(category)
            .setContentTitle(title)
            .setContentIntent(openIntent(hostId, threadId))
            .setAutoCancel(true)
            .setShowWhen(true)
            .setWhen(System.currentTimeMillis())

    /**
     * MB-5: on the lock screen only the public version shows ("A session
     * needs you"), never the command, question or session title, whether or
     * not the app lock is on. The full one shows once the phone is unlocked.
     */
    private fun NotificationCompat.Builder.private(
        category: NotificationCategory,
        text: String = NotificationRules.lockScreenText(category),
    ): NotificationCompat.Builder = setVisibility(NotificationCompat.VISIBILITY_PRIVATE).setPublicVersion(
        NotificationCompat.Builder(context, channel(category))
            .setSmallIcon(R.drawable.ic_notification)
            .setColor(Palette.accent.toArgb())
            .setContentTitle("Halterio")
            .setContentText(text)
            .build(),
    )

    private fun notify(threadId: String, builder: NotificationCompat.Builder) {
        // Not allowed (any more): Android would throw.
        if (!manager.areNotificationsEnabled()) return
        try {
            manager.notify(tag(threadId), ID, builder.build())
        } catch (_: SecurityException) {
        }
    }

    // Answers

    /**
     * Allow or Deny from the notification: the process may have just been
     * started for it, so make the app if there is none, wait for the link and
     * the request, answer, and wait for the computer to take it. `done`
     * finishes the receiver's broadcast.
     */
    fun answer(threadId: String, hostId: String, requestId: String, allow: Boolean, done: () -> Unit) {
        scope.launch {
            try {
                answerNow(threadId, hostId, requestId, if (allow) Workspace.Decision.Allow else Workspace.Decision.Deny)
            } finally {
                done()
            }
        }
    }

    private suspend fun answerNow(threadId: String, hostId: String, requestId: String, decision: Workspace.Decision) {
        // Started for this answer: the paired computers and the account, as a launch would.
        val app = app ?: MainActivity.makeApp(context, LaunchOptions())
        val workspace = app.workspace
        app.live?.reconnectNow()
        val deadline = SystemClock.elapsedRealtime() + 12_000
        var step = NotificationRules.Answer.Wait
        while (SystemClock.elapsedRealtime() < deadline) {
            step = NotificationRules.answer(requestId, workspace.thread(threadId), workspace.host(hostId)?.link?.isOnline == true)
            if (step != NotificationRules.Answer.Wait) break
            delay(200)
        }
        when (step) {
            // Answered somewhere else already: nothing to do but take it down.
            NotificationRules.Answer.Answered -> {
                withdraw(listOf(threadId))
                return
            }
            // MB-2: another request waits now. It gets its own notification; this one never answers it.
            NotificationRules.Answer.Replaced -> {
                tell(hostId, threadId, workspace.thread(threadId)?.title ?: "A session needs you", "That request was answered. A new one is waiting: open the session to see it.")
                return
            }
            // Only the request this notification showed, by its id.
            NotificationRules.Answer.Answer -> if (workspace.respondNow(threadId, decision, requestId)) return
            NotificationRules.Answer.Wait -> Unit
        }
        val computer = workspace.host(hostId)?.name ?: "the computer"
        tell(hostId, threadId, workspace.thread(threadId)?.title ?: "Couldn’t answer", "Couldn’t reach $computer. Open the session to answer.")
    }

    /** Replace the session's notification with `body` and an Open action. */
    private fun tell(hostId: String, threadId: String, title: String, body: String) {
        val builder = base(NotificationCategory.NeedsYou, title, hostId, threadId)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .addAction(openAction(hostId, threadId))
        notify(threadId, builder)
    }

    private fun openIntent(hostId: String, threadId: String): PendingIntent {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(NotificationRules.threadUri(hostId, threadId)), context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        return PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    private fun openAction(hostId: String, threadId: String) =
        NotificationCompat.Action.Builder(0, "Open", openIntent(hostId, threadId)).build()

    private fun answerAction(action: String, title: String, hostId: String, threadId: String, requestId: String): NotificationCompat.Action {
        // Explicit, and the data keeps one session's actions apart from another's.
        val intent = Intent(action, Uri.parse(NotificationRules.threadUri(hostId, threadId)), context, NotificationActionReceiver::class.java)
            .putExtra(EXTRA_REQUEST, requestId)
        val pending = PendingIntent.getBroadcast(context, 0, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        // Answering from the lock screen asks to unlock first.
        return NotificationCompat.Action.Builder(0, title, pending).setAuthenticationRequired(true).build()
    }

    // Demo

    /** `notificationSample`: sample notifications a few seconds after launch (time to leave the app or lock), once Android allows them. */
    fun applyDemo(screen: String?) {
        if (screen != "notificationSample") return
        val workspace = workspace ?: return
        val app = app
        scope.launch {
            delay(4_000)
            for (second in 0 until 60) {
                settings.refresh()
                if (settings.permission == NotificationSettings.Permission.Allowed) break
                delay(1_000)
            }
            if (this@Notifier.app !== app) return@launch
            val names = workspace.hosts.associate { it.id to it.name }
            for (thread in workspace.threads) {
                if (thread.pending == null && thread.indicator != ChatIndicator.Completed) continue
                val next = NotificationRules.Snapshot(thread)
                val previous = next.copy(indicator = ChatIndicator.Working, pending = null)
                val event = NotificationRules.event(previous, next) ?: continue
                post(event.copy(computer = names[thread.hostId].orEmpty()))
            }
        }
    }

    companion object {
        const val ACTION_ALLOW = "dev.halterio.android.notification.ALLOW"
        const val ACTION_DENY = "dev.halterio.android.notification.DENY"
        const val EXTRA_REQUEST = "requestId"
        private const val ID = 1

        fun tag(threadId: String) = "session.$threadId"

        fun channel(category: NotificationCategory) = when (category) {
            NotificationCategory.NeedsYou -> "needs-you"
            NotificationCategory.Finished -> "finished"
            NotificationCategory.Failed -> "failed"
        }
    }
}
