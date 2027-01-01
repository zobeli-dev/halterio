package dev.halterio.android.notifications

import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.ThreadSummary
import java.io.ByteArrayOutputStream

/** What a notification is about (docs/design/mobile-app.md §4.9). Each one has its own switch in Settings → Notifications, and its own channel. */
enum class NotificationCategory(val wire: String, val title: String, val detail: String) {
    /** A permission request or a question. */
    NeedsYou("needsYou", "Needs you", "An agent asks for permission or has a question."),

    /** A turn ended and nobody has seen it. */
    Finished("finished", "Finished", "A session’s turn ended and you haven’t seen it."),

    /** The session stopped with an error. */
    Failed("failed", "Failed", "A session stopped with an error.");

    companion object {
        fun of(wire: String): NotificationCategory? = entries.firstOrNull { it.wire == wire }
    }
}

/** One notification to raise for a session. */
data class NotificationEvent(
    val kind: Kind,
    val threadId: String,
    val hostId: String,
    val title: String,
    /** The computer it runs on, for the subtitle. */
    val computer: String = "",
) {
    sealed interface Kind {
        /** Answerable from the notification: Allow / Deny. */
        data class Permission(val requestId: String, val command: String) : Kind

        /** A question: the notification opens the session. */
        data class Question(val requestId: String, val prompt: String) : Kind

        /** Needs you, but the request itself hasn't arrived yet (the transcript that carries it is still on its way). */
        data object Waiting : Kind
        data object Finished : Kind
        data object Failed : Kind
    }

    val category: NotificationCategory
        get() = when (kind) {
            is Kind.Permission, is Kind.Question, Kind.Waiting -> NotificationCategory.NeedsYou
            Kind.Finished -> NotificationCategory.Finished
            Kind.Failed -> NotificationCategory.Failed
        }

    /** The notification's text under the session title. */
    val body: String
        get() = when (kind) {
            is Kind.Permission -> when {
                kind.command.isEmpty() -> "Asks for permission."
                kind.command.endsWith("?") -> kind.command
                else -> "Wants to run ${kind.command}"
            }
            is Kind.Question -> kind.prompt.ifEmpty { "Has a question for you." }
            Kind.Waiting -> "Waiting on you."
            Kind.Finished -> "The turn ended."
            Kind.Failed -> "Stopped with an error."
        }

    val requestId: String?
        get() = when (kind) {
            is Kind.Permission -> kind.requestId
            is Kind.Question -> kind.requestId
            else -> null
        }

    /** `halterio://thread/<hostId>/<chatId>`, what tapping it opens. */
    val uri: String get() = NotificationRules.threadUri(hostId, threadId)
}

/** What the person allowed: the switches in Settings → Notifications. */
data class NotificationPreferences(
    val categories: Set<NotificationCategory> = emptySet(),
    /** Computers (host ids) whose sessions never notify. */
    val mutedComputers: Set<String> = emptySet(),
) {
    fun allows(category: NotificationCategory, hostId: String): Boolean = category in categories && hostId !in mutedComputers
}

/** What a change of the session list raises and takes back. */
data class NotificationPlan(
    val deliver: List<NotificationEvent> = emptyList(),
    /** Sessions whose notification no longer says anything true (answered or seen elsewhere, archived), to be removed from the shade. */
    val withdraw: List<String> = emptyList(),
) {
    val isEmpty: Boolean get() = deliver.isEmpty() && withdraw.isEmpty()
}

/**
 * Which session changes notify (§4.9). Pure, so the decisions are tested
 * without a notification manager; the same rules as the iOS app's
 * `NotificationRules`.
 */
object NotificationRules {
    /** The facts about one session the rules look at. */
    data class Snapshot(
        val id: String,
        val hostId: String,
        val title: String,
        val indicator: ChatIndicator,
        val pending: PendingRequest? = null,
        val archived: Boolean = false,
        /** The last launch's row, not the computer's word. */
        val saved: Boolean = false,
    ) {
        constructor(thread: ThreadSummary) :
            this(thread.id, thread.hostId, thread.title, thread.indicator, thread.pending, thread.archived, thread.saved)

        /** While it waits on the person: its request's id, or `*` until the request arrives. A new key is a new thing to answer. */
        val needsYouKey: String?
            get() = if (indicator != ChatIndicator.AwaitingInput) null else pending?.id ?: "*"
    }

    /** Everything around the change the rules need besides the sessions. */
    data class Context(
        val preferences: NotificationPreferences,
        /** The session open on screen while the app is in front: it never notifies, the person is looking at it. */
        val onScreen: String? = null,
        /** Sessions a snooze hides now. */
        val snoozed: Set<String> = emptySet(),
        /** Host id → computer name. */
        val computerNames: Map<String, String> = emptyMap(),
    )

    /**
     * The plan for the session list going from `old` to `new`. A session
     * notifies when it *moves into* Needs you (or to a new request), Finished
     * or Failed. One that first appears (a computer connecting, the app
     * starting) never does: that is old news, not a change.
     */
    fun plan(old: List<Snapshot>, new: List<Snapshot>, context: Context): NotificationPlan {
        val deliver = mutableListOf<NotificationEvent>()
        val withdraw = mutableListOf<String>()
        val before = old.associateBy { it.id }
        val after = new.map { it.id }.toSet()
        for (session in new) {
            val previous = before[session.id] ?: continue
            // What the last launch's list turns into isn't news.
            if (previous.saved) continue
            val event = event(previous, session)
            if (event != null) {
                if (session.archived || session.id in context.snoozed || session.id == context.onScreen) {
                    // Nothing to say: but don't leave an older one standing.
                    withdraw += session.id
                    continue
                }
                if (!context.preferences.allows(event.category, session.hostId)) continue
                deliver += event.copy(computer = context.computerNames[session.hostId].orEmpty())
            } else if (isWithdrawn(previous, session)) {
                withdraw += session.id
            }
        }
        // A session that went away (archived elsewhere, deleted).
        for (session in old) if (session.id !in after && isNotable(session)) withdraw += session.id
        return NotificationPlan(deliver, withdraw)
    }

    /** The notification a session's change raises, before the switches. */
    fun event(old: Snapshot, new: Snapshot): NotificationEvent? {
        fun make(kind: NotificationEvent.Kind) = NotificationEvent(kind, new.id, new.hostId, new.title)
        val key = new.needsYouKey
        if (key != null && key != old.needsYouKey) {
            return when (val kind = new.pending?.kind) {
                is PendingRequest.Kind.Permission -> {
                    // The system can truncate a notification. Keep quick actions
                    // for short single-line prompts only, as on iOS.
                    val command = kind.command
                    if (command.length > 64 || command.isBlank() || command.any { it in "\r\n\u000B\u000C\u0085\u2028\u2029" }) {
                        make(NotificationEvent.Kind.Question(key, command))
                    } else make(NotificationEvent.Kind.Permission(key, command))
                }
                is PendingRequest.Kind.Question -> make(NotificationEvent.Kind.Question(key, kind.prompt))
                null -> make(NotificationEvent.Kind.Waiting)
            }
        }
        if (new.indicator == ChatIndicator.Completed && old.indicator != ChatIndicator.Completed) return make(NotificationEvent.Kind.Finished)
        if (new.indicator == ChatIndicator.Errored && old.indicator != ChatIndicator.Errored) return make(NotificationEvent.Kind.Failed)
        return null
    }

    /** What a locked phone shows instead of a notification's text (MB-5): never the command, question or title. */
    fun lockScreenText(category: NotificationCategory): String = when (category) {
        NotificationCategory.NeedsYou -> "A session needs you"
        NotificationCategory.Finished -> "A session finished"
        NotificationCategory.Failed -> "A session stopped with an error"
    }

    const val JOIN_LOCK_SCREEN_TEXT = "A device asks to join your account"

    /** What an Allow or Deny tapped on a notification does with the session as it stands now (MB-2). */
    enum class Answer {
        /** Its request is the one pending: answer it, by its id. */
        Answer,
        /** Not known yet (the link or the transcript is on its way): look again. */
        Wait,
        /** Answered somewhere else, and nothing waits: take the notification down. */
        Answered,
        /** A different request waits now: never answer it from this notification. */
        Replaced,
    }

    /**
     * MB-2: a notification answers only the request it showed. A phone that
     * slept through the change may still show "Wants to run `ls`" while the
     * agent now asks for `git push --force`: Allow must not approve that.
     */
    fun answer(requestId: String, thread: ThreadSummary?, online: Boolean): Answer {
        val pending = thread?.pending
        if (requestId.isNotEmpty() && pending?.id == requestId) return Answer.Answer
        if (thread == null || thread.saved || !online) return Answer.Wait
        if (pending != null) return Answer.Replaced
        if (thread.indicator != ChatIndicator.AwaitingInput) return Answer.Answered
        return Answer.Wait
    }

    /** Whether `old`'s notification stopped being true: its request was answered, its finished turn or error was seen, or it was archived. */
    fun isWithdrawn(old: Snapshot, new: Snapshot): Boolean {
        if (!isNotable(old)) return false
        if (new.archived) return true
        if (old.needsYouKey != null) return new.needsYouKey == null
        return new.indicator != old.indicator
    }

    private fun isNotable(session: Snapshot): Boolean =
        session.needsYouKey != null || session.indicator == ChatIndicator.Completed || session.indicator == ChatIndicator.Errored

    /** The deep link a notification opens. */
    fun threadUri(hostId: String, threadId: String): String = "halterio://thread/${encode(hostId)}/${encode(threadId)}"

    /** `halterio://thread/<hostId>/<chatId>` → (host, chat). */
    fun parseThreadUri(uri: String): Pair<String, String>? {
        val prefix = "halterio://thread/"
        if (!uri.startsWith(prefix, ignoreCase = true)) return null
        val path = uri.substring(prefix.length).substringBefore('?').substringBefore('#')
        val parts = path.split('/').filter { it.isNotEmpty() }.map { decode(it) ?: return null }
        if (parts.size != 2 || parts.any { it.isEmpty() }) return null
        return parts[0] to parts[1]
    }

    /** Percent-encodes everything but RFC 3986's unreserved characters, so a segment never splits. */
    private fun encode(segment: String): String = buildString {
        for (byte in segment.toByteArray(Charsets.UTF_8)) {
            val c = byte.toInt() and 0xFF
            val ch = c.toChar()
            if (ch in 'A'..'Z' || ch in 'a'..'z' || ch in '0'..'9' || ch in "-._~") append(ch) else append('%').append("%02X".format(c))
        }
    }

    private fun decode(segment: String): String? {
        val out = ByteArrayOutputStream()
        var i = 0
        while (i < segment.length) {
            val ch = segment[i]
            if (ch == '%') {
                if (i + 2 >= segment.length) return null
                val byte = segment.substring(i + 1, i + 3).toIntOrNull(16) ?: return null
                out.write(byte)
                i += 3
            } else {
                out.write(ch.toString().toByteArray(Charsets.UTF_8))
                i += 1
            }
        }
        return out.toString(Charsets.UTF_8.name())
    }
}
