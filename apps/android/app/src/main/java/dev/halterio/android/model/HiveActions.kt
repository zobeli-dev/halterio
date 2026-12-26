package dev.halterio.android.model

import dev.halterio.android.link.ffi.HiveAway
import dev.halterio.android.link.ffi.HiveBugRow
import dev.halterio.android.link.ffi.HiveDoneRow
import dev.halterio.android.link.ffi.HiveLine
import dev.halterio.android.link.ffi.HiveNeed
import dev.halterio.android.link.ffi.HiveReach
import dev.halterio.android.link.ffi.HiveScheduleStatus
import dev.halterio.android.link.ffi.HiveTimer
import dev.halterio.android.link.ffi.hiveActionError
import dev.halterio.android.link.ffi.HiveAnswer
import dev.halterio.android.link.ffi.hiveAnswerKey
import dev.halterio.android.link.ffi.hiveAnswerMessage
import dev.halterio.android.link.ffi.hiveAnswerQueued
import dev.halterio.android.link.ffi.hiveAnswerSending
import dev.halterio.android.link.ffi.hiveAwayLine
import dev.halterio.android.link.ffi.hiveProposalWorksIn
import dev.halterio.android.link.ffi.hiveSchedule
import dev.halterio.android.link.ffi.hiveScheduleStatusLine
import kotlinx.coroutines.CancellationException
import java.time.Instant
import dev.halterio.android.link.ffi.hiveDone as sharedHiveDone
import dev.halterio.android.link.ffi.hiveHostLine as sharedHiveHostLine

// What a bug's row and Overview show beyond its row (docs/design/hive.md §4,
// §6) and what the phone may do with a bug: pause or resume it (H11), answer
// a "Needs you" line (H10), switch a timer (H8, with `admin`). A phone shows
// and answers; it doesn't make or edit a bug. The words and rules are
// `crates/mobile-link`'s, shared with iOS. Port of the iOS
// `Model/HiveActions.swift`.

// Where it lives

/**
 * Where `thread` runs, as the Hive's lines name a computer: "the Cloud
 * computer" while its computer lists only one, else the computer's name. A
 * phone is never "this computer".
 */
fun Workspace.hivePlace(thread: ThreadSummary): String {
    if (thread.onCloudComputer && cloud(thread.hostId).computers.size <= 1 &&
        (cloudComputer(thread) != null || thread.computerName == null)
    ) {
        return "the Cloud computer"
    }
    return placeName(thread) ?: "another computer"
}

/** Whether `bugId`'s computer is away from the phone, and what a send does meanwhile. null while it can be reached. */
fun Workspace.hiveAway(bugId: String): HiveAwayState? {
    val thread = thread(bugId) ?: return null
    val host = host(thread.hostId) ?: return null
    val place = hivePlace(thread)
    if (thread.onCloudComputer && host.link.isOnline) {
        val computer = cloudComputer(thread)
        if (computer != null) {
            if (computer.status.running) return null
            val waking = computer.state in setOf("starting", "provisioning", "updating")
            return HiveAwayState(if (waking) HiveAway.WAKING else HiveAway.ASLEEP, place, HiveReach.WAKES_ON_SEND)
        }
    }
    if (host.link.isOnline) return null
    // A Cloud computer the phone reaches itself (MC2) sleeps.
    if (host.kind == HostKind.Cloud) return HiveAwayState(HiveAway.ASLEEP, place, HiveReach.WAKES_ON_SEND)
    // Everything the phone knows of the bug comes through this computer.
    return HiveAwayState(HiveAway.OFFLINE, host.name, if (host.onAccount) HiveReach.RUNS_WHEN_BACK else HiveReach.UNREACHABLE)
}

/** A bug row's line: its computer's state replaces what is stale while it is away (desktop `away::mark_rows`). */
fun Workspace.hiveLine(row: HiveBugRow): HiveLine {
    val line = HiveLine(row.lineAttention, row.lineQuiet)
    val away = hiveAway(row.id) ?: return line
    val bug = thread(row.id) ?: return line
    // Crew elsewhere that finished since the bug's last message: their reports reach it when it's back.
    val reports = threads.count { crew ->
        crew.parentId == row.id && !crew.archived && crew.indicator != ChatIndicator.Working &&
            crew.updatedAt > bug.updatedAt && hivePlace(crew) != hivePlace(bug) &&
            (host(crew.hostId)?.link?.isOnline ?: false)
    }
    return hiveAwayLine(line, away.away, away.computer, !queued[row.id].isNullOrEmpty(), reports.toUInt(), row.paused)
}

/** "Lives on Studio · crew on Studio and the Cloud computer", with the computer's state when it is away. */
fun Workspace.hiveHostLine(row: HiveBugRow): String? {
    val bug = thread(row.id) ?: return null
    val crew = row.crewIds.mapNotNull(::thread).map { hivePlace(it) }
    return sharedHiveHostLine(hivePlace(bug), crew, hiveAway(row.id)?.away)
}

// Done

/** The bug's settled crew with their reports (H9), newest first: its conversations' crew too (H13), a settled conversation's included. */
fun Workspace.hiveDone(bugId: String): List<HiveDoneRow> {
    val conversations = bug(bugId)?.threads.orEmpty().map { it.sessionId }
    val parents = conversations.toSet() + bugId
    val children = threads.filter { it.archived && it.parentId != null && it.parentId in parents }
    if (children.isEmpty()) return emptyList()
    return sharedHiveDone(bugId, conversations, Hive.chats(children), hiveHomes[bugId]?.files.orEmpty(), Instant.now().toEpochMilli())
}

/**
 * What a failed Hive action says after "Couldn’t …": the link's own errors in
 * the Hive's words ([WorkspaceException]'s are about pull requests), the
 * computer's text otherwise.
 */
fun hiveRaw(error: Throwable): String {
    if (error is WorkspaceException) {
        error.offlineHost?.let { return "$it is offline." }
        if (error.isNotFound) return "This phone doesn’t reach the bug’s computer right now."
    }
    return error.message.orEmpty()
}

// Pause (H11)

/** Pause or resume a bug. The row changes when its computer's row does, never before: the engine refuses when the bug's computer can't be told. */
suspend fun Workspace.setHivePaused(bugId: String, paused: Boolean) {
    val backend = backend ?: return
    if (bugId in hivePausing) return
    hivePausing = hivePausing + bugId
    try {
        backend.hivePaused(bugId, paused, this)
        hiveErrors = hiveErrors - bugId
        if (!backend.isLive) {
            hive = hive.map { if (it.sessionId == bugId) it.copy(paused = paused, held = if (paused) it.held else 0u) else it }
        }
    } catch (cancel: CancellationException) {
        throw cancel
    } catch (error: Exception) {
        hiveErrors = hiveErrors + (bugId to hiveActionError(if (paused) "pause the bug" else "resume the bug", hiveRaw(error)))
    } finally {
        hivePausing = hivePausing - bugId
    }
}

// Answers (H10)

/** The answer tapped under `need`, while its line is there and the lead hasn't had its turn with it. */
fun Workspace.hiveAnswer(bugId: String, need: HiveNeed): HiveAnswer? {
    val answers = hiveAnswers[bugId]
    if (answers.isNullOrEmpty()) return null
    val line = hiveAnswerKey(need.text)
    return answers.firstOrNull { it.line == line }
}

/** Send `choice` as the answer to `need`: once, until the lead has had its turn with it. */
suspend fun Workspace.answer(bugId: String, need: HiveNeed, choice: String) {
    val backend = backend ?: return
    if (need.threadId != null || choice !in need.choices || hiveAnswer(bugId, need) != null) return
    val sent = hiveAnswerSending(need.text, choice, bug(bugId)?.needsAtMs)
    hiveAnswers = hiveAnswers + (bugId to hiveAnswers[bugId].orEmpty() + sent)
    hiveErrors = hiveErrors - bugId
    val text = hiveAnswerMessage(need.text, choice)
    // The buttons come back.
    fun forget() {
        val left = hiveAnswers[bugId].orEmpty().filter { it.line != sent.line }
        hiveAnswers = if (left.isEmpty()) hiveAnswers - bugId else hiveAnswers + (bugId to left)
    }
    try {
        val reply = backend.hiveAnswered(text, bugId, this)
        hiveAnswers[bugId]?.let { answers ->
            hiveAnswers = hiveAnswers + (bugId to answers.map { if (it.line == sent.line) hiveAnswerQueued(it, reply) else it })
        }
    } catch (cancel: CancellationException) {
        // Not known to be sent: a kept "Sent" would block every retry.
        forget()
        throw cancel
    } catch (error: Exception) {
        forget()
        hiveErrors = hiveErrors + (bugId to hiveActionError("send your answer", hiveRaw(error)))
    }
}

// Schedule (H8)

/** Whether the phone may switch `bugId`'s timers: its pairing granted `admin` (an account computer always may). */
fun Workspace.canSwitchTimers(bugId: String): Boolean =
    thread(bugId)?.let { host(it.hostId) }?.scopes?.contains(Scope.Admin) ?: false

/** Read the bug's timers from its computer again. An asleep Cloud computer isn't asked (a read never wakes one). */
suspend fun Workspace.loadHiveSchedule(bugId: String) {
    val backend = backend ?: return
    hiveAway(bugId)?.let { away ->
        hiveSchedules = hiveSchedules + (bugId to if (away.away == HiveAway.OFFLINE) HiveScheduleState.Failed else HiveScheduleState.Asleep)
        return
    }
    if (hiveSchedules[bugId] == null) hiveSchedules = hiveSchedules + (bugId to HiveScheduleState.Reading)
    try {
        val json = backend.hiveTimers(bugId, this)
        val schedule = hiveSchedule(json, bugId, Instant.now().toEpochMilli(), Hive.utcOffsetMinutes, bug(bugId)?.paused ?: false)
        hiveSchedules = hiveSchedules + (bugId to HiveScheduleState.Loaded(schedule))
    } catch (cancel: CancellationException) {
        throw cancel
    } catch (error: Exception) {
        val words = hiveActionError("read the timers", hiveRaw(error))
        val outdated = words.endsWith("needs an update.")
        // Keep what was read when a refresh fails.
        if (hiveSchedules[bugId] is HiveScheduleState.Loaded && !outdated) return
        hiveSchedules = hiveSchedules + (bugId to if (outdated) HiveScheduleState.Outdated else HiveScheduleState.Failed)
    }
}

/** Turn a timer on or off (`admin`). The switch shows the flip at once and goes back when the computer refuses. */
suspend fun Workspace.setHiveTimer(bugId: String, timer: HiveTimer, on: Boolean) {
    val backend = backend ?: return
    if (!canSwitchTimers(bugId) || timer.id in hiveTimerFlips) return
    hiveTimerFlips = hiveTimerFlips + (timer.id to on)
    try {
        backend.hiveTimer(timer.id, on, bugId, this)
        hiveErrors = hiveErrors - bugId
        loadHiveSchedule(bugId)
    } catch (cancel: CancellationException) {
        throw cancel
    } catch (error: Exception) {
        hiveErrors = hiveErrors + (bugId to hiveActionError(if (on) "turn the timer on" else "turn the timer off", hiveRaw(error)))
    } finally {
        hiveTimerFlips = hiveTimerFlips - timer.id
    }
}

/** The line a Schedule block shows while it lists no timers. */
fun Workspace.hiveScheduleLine(bugId: String): String? {
    val computer = thread(bugId)?.let { hivePlace(it) } ?: "another computer"
    val status = when (val state = hiveSchedules[bugId] ?: HiveScheduleState.Reading) {
        HiveScheduleState.Reading -> HiveScheduleStatus.READING
        HiveScheduleState.Asleep -> HiveScheduleStatus.ASLEEP
        HiveScheduleState.Failed -> HiveScheduleStatus.FAILED
        HiveScheduleState.Outdated -> HiveScheduleStatus.OUTDATED
        is HiveScheduleState.Loaded -> {
            if (state.schedule.timers.isNotEmpty() || state.schedule.waiting.isNotEmpty()) return null
            HiveScheduleStatus.EMPTY
        }
    }
    return hiveScheduleStatusLine(status, computer)
}

// A bug proposes a bug (§7)

/** The bug that proposes from `sessionId`: the session's own name, or its bug's when it is one of a bug's other conversations (H13). */
fun Workspace.hiveProposer(sessionId: String): String? {
    val bugId = hiveRows.firstOrNull { sessionId in it.threadIds }?.id ?: sessionId
    return hiveRow(bugId)?.name ?: thread(bugId)?.title
}

/** "Works in api and web-app": the projects this phone knows by name, then how many it doesn't, then the repositories. */
fun Workspace.hiveProposalPlaces(proposal: HiveProposal): String {
    val projects = hosts.flatMap { it.projects }
    val known = proposal.spaceIds.mapNotNull { id -> projects.firstOrNull { it.id == id }?.name }
    return hiveProposalWorksIn(known, (proposal.spaceIds.size - known.size).toUInt(), proposal.githubRepos)
}
