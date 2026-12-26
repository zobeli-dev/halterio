package dev.halterio.android.model

import dev.halterio.android.link.ffi.AccountSandboxes
import dev.halterio.android.link.ffi.AgentActivity
import dev.halterio.android.link.ffi.CloudAgentSession
import dev.halterio.android.link.ffi.CloudSandboxPicture
import dev.halterio.android.link.ffi.EdgeSandbox
import dev.halterio.android.link.ffi.SandboxCall
import dev.halterio.android.link.ffi.SandboxOutputPage
import dev.halterio.android.link.ffi.SandboxRecord
import dev.halterio.android.link.ffi.SandboxRunInfo
import dev.halterio.android.link.ffi.SandboxRuns
import dev.halterio.android.link.ffi.SandboxSettings
import dev.halterio.android.link.ffi.SandboxToolKind
import dev.halterio.android.link.ffi.SandboxWatchItem
import dev.halterio.android.link.ffi.cloudSandboxPicture
import dev.halterio.android.link.ffi.matchSessionSandboxRuns
import dev.halterio.android.link.ffi.sandboxAll
import dev.halterio.android.link.ffi.sandboxDetailKey
import dev.halterio.android.link.ffi.sandboxOrderRuns
import dev.halterio.android.link.ffi.sandboxPick
import dev.halterio.android.link.ffi.sandboxSession
import dev.halterio.android.link.ffi.sandboxScopeText
import dev.halterio.android.link.ffi.sandboxStripAnsi
import java.time.Instant

// Cloud sandboxes on the phone (docs/design/cloud-sandboxes.md §10): a session's
// agent runs builds, tests and servers on a short-lived Cloud machine of the
// session's own. The phone shows what each sandbox does, follows a run's output,
// and stops or deletes what shouldn't run. The words and rules are
// `crates/mobile-link`'s (`sandboxLine`, `matchSandboxRuns`, `cloudSandboxPicture`,
// …), shared with iOS and written from the web app's.
//
// Where things come from:
// - A session's record: the `cloud-sandbox:<chatId>` preferences rows, which each
//   computer publishes on `WatchSidebarPreferences` as `cloudSandboxes`.
// - Its runs, output, held changes, Stop and Delete: the session's host
//   (`CloudSandboxRuns`, … through the connection its calls go to).
// - The account's sandboxes, and Start/Stop/Delete while a host is asleep: the
//   edge, for a phone signed in to Halterio.

/** What the phone knows of sandboxes. */
data class SandboxStore(
    /** Each session's record, by session id: its first sandbox, the others it added by name in `others`. */
    val records: Map<String, SandboxRecord> = emptyMap(),
    /** The account's sandboxes from the edge: null signed out or not read yet. */
    val account: AccountSandboxes? = null,
    /**
     * The host's answer for one of a session's sandboxes (`CloudSandboxRuns`), read while its sheet shows, by
     * `sandboxDetailKey` (the session's id for its first, `<id>~<name>` for a named one).
     */
    val details: Map<String, SandboxDetail> = emptyMap(),
    /** Computers' sandbox switches, by device id. */
    val settings: Map<String, SandboxSettings> = emptyMap(),
    /** An action under way, by sandbox key (as [details]), run id or edge id: "Stopping…". */
    val busy: Map<String, String> = emptyMap(),
    /** What the last action said went wrong, by the same keys. */
    val errors: Map<String, String> = emptyMap(),
)

/** A session's sandbox as its host last answered. */
data class SandboxDetail(
    val runs: SandboxRuns? = null,
    val loading: Boolean = false,
    /** The host couldn't be asked: asleep or offline. */
    val unreachable: Boolean = false,
    val error: String? = null,
)

/** The edge's three calls on a sandbox; they work while its host sleeps. */
enum class SandboxEdgeAction { Start, Stop, Delete }

/** A live `WatchCloudSandboxRun`; [cancel] ends it. */
fun interface SandboxWatch {
    fun cancel()
}

/** The calls behind the sandbox screens. Live: the session's host and the edge; the demo scripts them. */
interface SandboxBackend {
    /** [sandbox]: one the session added by name; null asks for its first (and lists the named ones beside it). */
    suspend fun sandboxRuns(threadId: String, sandbox: String?, workspace: Workspace): SandboxRuns
    /** A page of a run's output; [fromEnd] reads the last [limit] bytes (the answer's `offset` says where they start). */
    suspend fun sandboxOutput(
        threadId: String, runId: String, offset: ULong, limit: ULong, workspace: Workspace, fromEnd: Boolean = false,
    ): SandboxOutputPage
    fun watchSandboxRun(
        threadId: String, runId: String, offset: ULong, workspace: Workspace,
        onItem: (SandboxWatchItem) -> Unit, onDown: (String?) -> Unit,
    ): SandboxWatch
    suspend fun stopSandboxRun(threadId: String, runId: String, workspace: Workspace): SandboxRunInfo
    suspend fun sandboxPatch(threadId: String, sandbox: String?, apply: Boolean, workspace: Workspace)
    suspend fun releaseSandbox(threadId: String, sandbox: String?, delete: Boolean, workspace: Workspace)
    suspend fun sandboxSettings(deviceId: String, workspace: Workspace): SandboxSettings
    suspend fun setSandboxSettings(deviceId: String, enabled: Boolean, workspace: Workspace): SandboxSettings
    suspend fun accountSandbox(action: SandboxEdgeAction, id: String, workspace: Workspace)
    suspend fun refreshAccountSandboxes(workspace: Workspace)
}

/** A sandbox tool in the transcript: what the line says, and what it is matched on (§10.6). */
data class SandboxToolLine(
    val tool: SandboxToolKind,
    /** The command, "status", "expose port 3000". */
    val detail: String,
    /** A `sandbox_run`'s command. */
    val command: String?,
    /** The message it is in, and when that message was made (ms). */
    val messageId: String,
    val createdAt: Long,
    /** The part's `isError`. */
    val failed: Boolean,
    /** `messageId/partId`. */
    val key: String,
    /** The sandbox the call names (`sandbox`): null for the session's first. */
    val sandbox: String? = null,
)

// Reads

/** A session's record, all of its sandboxes: per sandbox the host's fresh answer when it is newer than the synced row (`sandboxSession`). */
fun Workspace.sandboxRecord(threadId: String): SandboxRecord? {
    val named = "$threadId~"
    val fresh = sandbox.details.entries
        .filter { it.key == threadId || it.key.startsWith(named) }
        .sortedBy { it.key }
        .mapNotNull { it.value.runs?.sandbox }
    if (fresh.isEmpty()) return sandbox.records[threadId]
    return sandboxSession(sandbox.records[threadId], fresh)
}

/** One of a session's sandboxes: the one named [name] (null: its first), else the top one. Its own `name` says which. */
fun Workspace.sandboxShown(threadId: String, name: String?): SandboxRecord? = sandboxRecord(threadId)?.let { sandboxPick(it, name) }

/** Where what the host said of one sandbox is kept (`details`, `busy`, `errors`). */
fun sandboxKey(threadId: String, name: String?): String = sandboxDetailKey(threadId, name)

/** The phone's scopes on the computer a session's calls go to. */
fun Workspace.sandboxScopes(threadId: String): List<Scope> = thread(threadId)?.let { host(it.hostId)?.scopes }.orEmpty()

/** The computer a session's host calls go to can be asked now. */
fun Workspace.sandboxHostReachable(threadId: String): Boolean {
    val thread = thread(threadId) ?: return false
    val host = host(thread.hostId) ?: return false
    if (!host.link.isOnline) return false
    return cloudComputer(thread)?.status?.running ?: true
}

/** The name of the computer that owns a session's sandbox. */
fun Workspace.sandboxHostName(threadId: String): String = thread(threadId)?.let { placeName(it) } ?: "its computer"

/** Whether the computer a session's host is on is a Cloud computer that sleeps (else offline). */
fun Workspace.sandboxHostAsleep(threadId: String): Boolean =
    thread(threadId)?.let { cloudComputer(it) }?.let { !it.status.running } ?: false

/** The edge's view of one of a session's sandboxes, when signed in. */
fun Workspace.edgeSandbox(threadId: String, name: String? = null): EdgeSandbox? {
    val list = sandbox.account?.takeIf { it.available } ?: return null
    val id = sandboxShown(threadId, name)?.sandboxId
    return list.sandboxes.firstOrNull { id != null && it.id == id } ?: list.sandboxes.firstOrNull { it.sessionId == threadId && it.name == name }
}

/** One sandbox's runs to list (null: the session's first): the host's when it answered, else the record's own. */
fun Workspace.sandboxRunRows(threadId: String, name: String? = null): List<SandboxRunInfo> =
    sandboxOrderRuns(sandbox.details[sandboxKey(threadId, name)]?.runs?.runs ?: sandboxShown(threadId, name)?.runs.orEmpty())

/** A run of any of the session's sandboxes, and which sandbox ran it (its name; null: the first). */
fun Workspace.sandboxRun(threadId: String, runId: String): Pair<SandboxRunInfo, String?>? {
    val record = sandboxRecord(threadId) ?: return null
    for (one in sandboxAll(record)) {
        sandboxRunRows(threadId, one.name).firstOrNull { it.id == runId }?.let { return it to one.name }
    }
    return null
}

/** Which run each `sandbox_run` line of a session's transcript is, by the line's key (`matchSandboxRuns`). */
fun Workspace.sandboxMatches(threadId: String): Map<String, SandboxRunInfo> {
    val record = sandboxRecord(threadId) ?: return emptyMap()
    val byMessage = linkedMapOf<String, Pair<Long, MutableList<SandboxCall>>>()
    for (entry in transcripts[threadId].orEmpty()) {
        if (entry !is TranscriptEntry.Tools) continue
        for (line in entry.lines) {
            val tool = line.sandbox ?: continue
            if (tool.tool != SandboxToolKind.RUN) continue
            val command = tool.command ?: continue
            byMessage.getOrPut(tool.messageId) { tool.createdAt to mutableListOf() }.second += SandboxCall(tool.key, command, tool.failed, tool.sandbox)
        }
    }
    val out = mutableMapOf<String, SandboxRunInfo>()
    for ((_, group) in byMessage) {
        // Each call in the runs of the sandbox it names.
        for (match in matchSessionSandboxRuns(group.first, group.second, record)) out[match.id] = match.run
    }
    return out
}

/** The Computers tab's picture: each computer's agents and their sandboxes, then the sandboxes no listed session owns. */
fun Workspace.cloudSandboxPicture(now: Instant = Instant.now()): CloudSandboxPicture {
    val cloudDevices = (
        hosts.filter { it.isCloudComputer }.map { it.id } +
            cloudStates.values.flatMap { it.computers }.mapNotNull { it.deviceId } +
            accountCloud?.computers?.mapNotNull { it.deviceId }.orEmpty()
        ).toSet()
    val sessions = threads.filter { it.parentId == null || sandbox.records.containsKey(it.id) }.map { thread ->
        CloudAgentSession(
            id = thread.id, title = thread.title,
            agent = "${thread.model.harness.displayName} · ${thread.model.model}",
            deviceId = thread.computerId ?: thread.hostId,
            deviceName = placeName(thread),
            activity = when (thread.indicator) {
                ChatIndicator.Working -> AgentActivity.WORKING
                ChatIndicator.AwaitingInput -> AgentActivity.WAITING_ON_YOU
                ChatIndicator.Errored -> AgentActivity.ERRORED
                else -> AgentActivity.DONE
            },
            workingSince = null,
            updatedAt = thread.updatedAt.toEpochMilli(),
            settled = thread.archived,
        )
    }
    // A computer has a page here when the phone reaches it itself.
    return cloudSandboxPicture(
        sessions, cloudDevices.toList(), hosts.map { it.id }, sandbox.records.values.toList(), sandbox.account, now.toEpochMilli(),
    )
}

private val Workspace.sandboxBackend: SandboxBackend? get() = backend?.sandboxes

// Actions

private fun Workspace.updateSandbox(change: (SandboxStore) -> SandboxStore) {
    sandbox = change(sandbox)
}

/**
 * Ask the session's host for one of its sandboxes and its runs (null: the first, with the named ones beside it).
 * A host that can't be asked keeps the last known state.
 */
suspend fun Workspace.loadSandbox(threadId: String, name: String? = null) {
    val backend = sandboxBackend ?: return
    val key = sandboxKey(threadId, name)
    updateSandbox { it.copy(details = it.details + (key to (it.details[key] ?: SandboxDetail()).copy(loading = true))) }
    try {
        val runs = backend.sandboxRuns(threadId, name, this)
        updateSandbox { it.copy(details = it.details + (key to SandboxDetail(runs = runs))) }
    } catch (failure: kotlinx.coroutines.CancellationException) {
        throw failure
    } catch (failure: Exception) {
        val unreachable = !sandboxHostReachable(threadId)
        updateSandbox {
            val detail = (it.details[key] ?: SandboxDetail()).copy(
                loading = false, unreachable = unreachable,
                error = if (unreachable) null else "Couldn’t load the sandbox’s runs. ${failure.message ?: ""}".trim(),
            )
            it.copy(details = it.details + (key to detail))
        }
    }
}

/**
 * Runs `work` on one of a session's sandboxes with `key` (the sandbox's own unless given: a run's id) marked busy;
 * a failure is kept under `key` in words, a scope refusal as where to allow it. Then the sandbox is read again.
 */
private suspend fun Workspace.sandboxAction(
    threadId: String, name: String?, busy: String, failure: String, key: String = sandboxKey(threadId, name),
    work: suspend (SandboxBackend) -> Unit,
) {
    val backend = sandboxBackend ?: return
    updateSandbox { it.copy(busy = it.busy + (key to busy), errors = it.errors - key) }
    try {
        work(backend)
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        val said = error.message ?: ""
        val text = sandboxScopeText(said, sandboxHostName(threadId)) ?: "$failure $said".trim()
        updateSandbox { it.copy(errors = it.errors + (key to text)) }
    }
    updateSandbox { it.copy(busy = it.busy - key) }
    loadSandbox(threadId, name)
    if (signedIn) backend.refreshAccountSandboxes(this)
}

/** Stop one of the session's sandboxes now (it wakes on the next run): through its host, or the edge while the host sleeps. */
suspend fun Workspace.stopSandbox(threadId: String, name: String? = null) =
    sandboxAction(threadId, name, "Stopping…", "Couldn’t stop the sandbox.") { backend ->
        val id = sandboxShown(threadId, name)?.sandboxId
        when {
            sandboxHostReachable(threadId) && Scope.Drive in sandboxScopes(threadId) -> backend.releaseSandbox(threadId, name, false, this)
            id != null && signedIn -> backend.accountSandbox(SandboxEdgeAction.Stop, id, this)
            else -> throw WorkspaceException("${sandboxHostName(threadId)} can’t be reached right now.")
        }
    }

/** Delete one of the session's sandboxes; its build caches go, the session's files stay. */
suspend fun Workspace.deleteSandbox(threadId: String, name: String? = null) =
    sandboxAction(threadId, name, "Deleting…", "Couldn’t delete the sandbox.") { backend ->
        val id = sandboxShown(threadId, name)?.sandboxId
        when {
            sandboxHostReachable(threadId) && Scope.Drive in sandboxScopes(threadId) -> backend.releaseSandbox(threadId, name, true, this)
            id != null && signedIn -> backend.accountSandbox(SandboxEdgeAction.Delete, id, this)
            else -> throw WorkspaceException("${sandboxHostName(threadId)} can’t be reached right now.")
        }
    }

/** Apply or drop the changes a run left held in one of the session's sandboxes. */
suspend fun Workspace.resolveHeldChanges(threadId: String, apply: Boolean, name: String? = null) = sandboxAction(
    threadId, name, if (apply) "Applying…" else "Dropping…",
    if (apply) "Couldn’t apply the sandbox’s changes." else "Couldn’t drop the sandbox’s changes.",
) { it.sandboxPatch(threadId, name, apply, this) }

/** Stop one run (its whole process group), whichever sandbox runs it. */
suspend fun Workspace.stopSandboxRun(threadId: String, runId: String) {
    val owner = sandboxRun(threadId, runId)?.second
    sandboxAction(threadId, owner, "Stopping…", "Couldn’t stop the run.", key = runId) { it.stopSandboxRun(threadId, runId, this) }
}

/** Start, stop or delete a sandbox at the edge (the Computers tab). */
suspend fun Workspace.accountSandbox(action: SandboxEdgeAction, id: String) {
    val backend = sandboxBackend ?: return
    val (busy, failure) = when (action) {
        SandboxEdgeAction.Start -> "Starting…" to "Couldn’t start the sandbox."
        SandboxEdgeAction.Stop -> "Stopping…" to "Couldn’t stop the sandbox."
        SandboxEdgeAction.Delete -> "Deleting…" to "Couldn’t delete the sandbox."
    }
    updateSandbox { it.copy(busy = it.busy + (id to busy), errors = it.errors - id) }
    try {
        backend.accountSandbox(action, id, this)
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        updateSandbox { it.copy(errors = it.errors + (id to "$failure ${error.message ?: ""}".trim())) }
    }
    updateSandbox { it.copy(busy = it.busy - id) }
    backend.refreshAccountSandboxes(this)
}

suspend fun Workspace.refreshAccountSandboxes() {
    sandboxBackend?.refreshAccountSandboxes(this)
}

/** A computer's sandbox switch, read once per screen. */
suspend fun Workspace.loadSandboxSettings(deviceId: String) {
    val backend = sandboxBackend ?: return
    val settings = runCatching { backend.sandboxSettings(deviceId, this) }.getOrNull() ?: return
    updateSandbox { it.copy(settings = it.settings + (deviceId to settings)) }
}

suspend fun Workspace.setSandboxesEnabled(enabled: Boolean, deviceId: String) {
    val backend = sandboxBackend ?: return
    val before = sandbox.settings[deviceId]
    updateSandbox {
        it.copy(
            settings = it.settings + (deviceId to SandboxSettings(enabled, before?.localSessions ?: false)),
            errors = it.errors - deviceId,
        )
    }
    try {
        val after = backend.setSandboxSettings(deviceId, enabled, this)
        updateSandbox { it.copy(settings = it.settings + (deviceId to after)) }
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        updateSandbox {
            it.copy(
                settings = if (before != null) it.settings + (deviceId to before) else it.settings - deviceId,
                errors = it.errors + (deviceId to "Couldn’t change the sandbox setting. ${error.message ?: ""}".trim()),
            )
        }
    }
}

/**
 * A run's output as the Output screen holds it: lines between two byte offsets of
 * the host's mirror, grown at the end by the live stream and at the start by
 * "Load earlier output". At most [MAX_LINES] are kept; the oldest go first, so a
 * long log stays light. Main thread; [version] changes on every change.
 */
class SandboxOutputBuffer(offset: ULong = 0uL) {
    companion object {
        const val MAX_LINES = 20_000
        /** A page read from the host's mirror. */
        val PAGE: ULong = 65_536uL
    }

    /** Complete lines, ANSI stripped. */
    val lines = ArrayList<String>()
    /** The last line, still open (no newline yet), stripped. */
    var tail = ""
        private set
    /** Byte offset of `lines[0]`'s start. */
    var start: ULong = offset
        private set
    /** Byte offset just past the last byte held. */
    var end: ULong = offset
        private set
    /** Lines dropped from the start to stay under [MAX_LINES]. */
    var dropped = 0
        private set
    var version = 0
        private set

    private var rawTail = ""
    private val lineBytes = ArrayList<Long>()

    val hasEarlier: Boolean get() = start > 0uL
    val isEmpty: Boolean get() = lines.isEmpty() && tail.isEmpty()
    /** Everything held, for Copy. */
    val text: String get() = (lines + listOfNotNull(tail.takeIf { it.isNotEmpty() })).joinToString("\n")

    /**
     * Output from byte `offset`. What is held already is skipped; a gap is taken as it comes.
     * [next] is where the host says the next output starts (a watch item's `nextOffset`).
     */
    fun append(offset: ULong, data: String, next: ULong? = null) {
        if (data.isEmpty()) return
        var text = data
        if (offset < end) {
            val bytes = data.toByteArray(Charsets.UTF_8)
            val skip = (end - offset).toLong()
            if (skip >= bytes.size) return
            text = String(bytes, skip.toInt(), bytes.size - skip.toInt(), Charsets.UTF_8)
        }
        val parts = (rawTail + text).split("\n")
        rawTail = parts.last()
        val complete = parts.dropLast(1)
        if (complete.isNotEmpty()) {
            lines += sandboxStripAnsi(complete.joinToString("\n")).split("\n")
            lineBytes += complete.map { it.toByteArray(Charsets.UTF_8).size.toLong() + 1 }
        }
        tail = sandboxStripAnsi(rawTail)
        end = next?.takeIf { it >= end } ?: (maxOf(end, offset) + text.toByteArray(Charsets.UTF_8).size.toULong())
        trim()
        version++
    }

    /** Earlier output, ending at [start]. */
    fun prepend(offset: ULong, data: String) {
        if (data.isEmpty() || offset >= start) return
        val bytes = data.toByteArray(Charsets.UTF_8)
        val keep = minOf(bytes.size.toLong(), (start - offset).toLong()).toInt()
        val parts = String(bytes, 0, keep, Charsets.UTF_8).split("\n").toMutableList()
        val head = parts.removeAt(parts.size - 1)
        val strippedHead = sandboxStripAnsi(head)
        if (lines.isEmpty()) {
            tail = strippedHead + tail
            rawTail = head + rawTail
        } else {
            lines[0] = strippedHead + lines[0]
            lineBytes[0] = lineBytes[0] + head.toByteArray(Charsets.UTF_8).size
        }
        if (parts.isNotEmpty()) {
            lines.addAll(0, sandboxStripAnsi(parts.joinToString("\n")).split("\n"))
            lineBytes.addAll(0, parts.map { it.toByteArray(Charsets.UTF_8).size.toLong() + 1 })
        }
        start = offset
        version++
    }

    private fun trim() {
        if (lines.size <= MAX_LINES) return
        val cut = lines.size - MAX_LINES
        start += lineBytes.subList(0, cut).sum().toULong()
        lines.subList(0, cut).clear()
        lineBytes.subList(0, cut).clear()
        dropped += cut
    }
}
