package dev.halterio.android.model

import dev.halterio.android.link.ffi.ChatStatus
import dev.halterio.android.link.ffi.HiveBugRow
import dev.halterio.android.link.ffi.HiveChat
import dev.halterio.android.link.ffi.HiveFace
import dev.halterio.android.link.ffi.HiveAway
import dev.halterio.android.link.ffi.HiveAnswer
import dev.halterio.android.link.ffi.HiveAnswerState
import dev.halterio.android.link.ffi.HiveMember
import dev.halterio.android.link.ffi.HiveReach
import dev.halterio.android.link.ffi.HiveSchedule
import dev.halterio.android.link.ffi.hiveFace
import dev.halterio.android.link.ffi.hiveRows
import dev.halterio.android.link.ffi.isHiveKickoff
import java.time.Instant
import java.util.TimeZone

/**
 * The Hive (docs/design/hive.md): long-lived lead sessions, each with a bug
 * for a face; the sessions it starts are its crew. A bug is an ordinary
 * top-level session plus one row the computers publish in
 * `WatchSidebarPreferences`. The rules (which bugs are listed, each one's
 * line, face status, crew and order) are `crates/mobile-link`'s `hiveRows`,
 * shared with the iOS app and ported from the desktop's `shell/hive.rs`.
 */
object Hive {
    fun rows(bugs: List<HiveMember>, threads: List<ThreadSummary>, now: Instant = Instant.now()): List<HiveBugRow> {
        if (bugs.isEmpty()) return emptyList()
        return hiveRows(bugs, chats(threads), now.toEpochMilli())
    }

    /** The sessions as `crates/mobile-link`'s Hive rules read them. */
    fun chats(threads: List<ThreadSummary>): List<HiveChat> = threads.map {
        HiveChat(node = SideChats.node(it), title = it.title, preview = it.preview, pullRequestUrl = it.pullRequestUrl)
    }

    /** The phone's offset from UTC, for "today" and "tomorrow" in the shared rules. */
    val utcOffsetMinutes: Int get() = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60_000

    /** The button's words for pausing or resuming a bug (desktop `paused::pause_label`). */
    fun pauseLabel(paused: Boolean): String = if (paused) "Resume" else "Pause"

    /** What the Overview's paused card says under its line (H11). */
    const val PAUSED_EXPLANATION = "Its crew keep working. What they report, and news about their pull requests, waits until you resume it. Its timers skip their runs until then."

    /** What a conversation without a title is called (H13). */
    const val NEW_CONVERSATION = "New conversation"

    /**
     * What a bug's session shows while there is nothing in it to read (desktop
     * `render_hive_greeting`): "Setting up <name>…" while the kickoff Halterio
     * sent it is all there is, else, for a bug nobody has written to, a line
     * saying what to do.
     */
    fun greeting(entries: List<TranscriptEntry>, preview: String?, indicator: ChatIndicator): HiveGreeting? {
        if (entries.isNotEmpty() && entries.all { it is TranscriptEntry.Kickoff }) return HiveGreeting.SettingUp
        // Live, the transcript arrives after the row: its preview says so first.
        if (entries.isEmpty() && preview != null && isHiveKickoff(preview)) return HiveGreeting.SettingUp
        if (entries.isEmpty() && preview == null && indicator == ChatIndicator.Idle) return HiveGreeting.Untouched
        return null
    }

    fun faceStatus(status: ChatStatus): ChatIndicator = SideChats.indicator(status)

    /** A crew session's status word, as its pill says it (the desktop's). */
    fun word(indicator: ChatIndicator): String? = when (indicator) {
        ChatIndicator.Working -> "Running"
        ChatIndicator.AwaitingInput -> "Needs you"
        ChatIndicator.Errored -> "Failed"
        ChatIndicator.Completed -> "Done"
        ChatIndicator.Idle -> null
    }

    private val faces = mutableMapOf<String, HiveFace>()

    /** The species' face, cached: the patterns never change. */
    fun face(species: String): HiveFace = synchronized(faces) { faces.getOrPut(species) { hiveFace(species) } }

    /** "no crew yet", "1 in the crew", "5 in the crew". */
    fun crewSize(count: Int): String = when (count) {
        0 -> "no crew yet"
        1 -> "1 in the crew"
        else -> "$count in the crew"
    }
}

/** What a bug's Overview knows of its timers (H8). */
sealed interface HiveScheduleState {
    data object Reading : HiveScheduleState
    data class Loaded(val schedule: HiveSchedule) : HiveScheduleState

    /** Its Cloud computer sleeps: the phone doesn't wake it to read. */
    data object Asleep : HiveScheduleState
    data object Failed : HiveScheduleState

    /** Its computer's Halterio doesn't answer `ListAutomations` for a phone. */
    data object Outdated : HiveScheduleState
}

/**
 * An answer the person tapped under a "Needs you" line (H10) is mobile-link's [HiveAnswer]: kept while the line is
 * there and the lead hasn't had its turn with it (`hivePruneAnswers`), so it isn't sent twice. `QueueMessage` hasn't
 * answered yet.
 */
val HiveAnswer.sending: Boolean get() = at == HiveAnswerState.SENDING

/** Where a bug lives is away (asleep, waking, offline) and what a send does meanwhile. */
data class HiveAwayState(
    val away: HiveAway,
    /** The computer as the line names it. */
    val computer: String,
    val reach: HiveReach,
)

enum class HiveGreeting {
    /** Its first turn, answering the kickoff, hasn't said anything yet. */
    SettingUp,

    /** Nobody has written to it yet (and no greeting was sent). */
    Untouched,
}
