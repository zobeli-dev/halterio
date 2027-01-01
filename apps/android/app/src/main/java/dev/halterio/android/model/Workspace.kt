package dev.halterio.android.model

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.halterio.android.link.ffi.AccountProviders
import dev.halterio.android.link.ffi.CloudAgentUse
import dev.halterio.android.link.ffi.CloudUseSetting
import dev.halterio.android.link.ffi.ChatFamily
import dev.halterio.android.link.ffi.CloudConnection
import dev.halterio.android.link.ffi.CloudDisconnect
import dev.halterio.android.link.ffi.CloudMachineUse
import dev.halterio.android.link.ffi.CloudProviderSignIn
import dev.halterio.android.link.ffi.CloudProviderSignInStep
import dev.halterio.android.link.ffi.HiveBugRow
import dev.halterio.android.link.ffi.HiveFileContent
import dev.halterio.android.link.ffi.HiveHome
import dev.halterio.android.link.ffi.HiveAnswer
import dev.halterio.android.link.ffi.HiveMember
import dev.halterio.android.link.ffi.ChatNode
import dev.halterio.android.link.ffi.hivePruneAnswers
import dev.halterio.android.link.ffi.SessionSnooze
import dev.halterio.android.link.ffi.nextSnoozeWakeMs
import dev.halterio.android.link.ffi.snoozeActivityMs
import dev.halterio.android.link.ffi.snoozeHides
import dev.halterio.android.link.ffi.snoozedShelf
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlin.coroutines.resume
import java.time.Instant
import java.util.UUID

/**
 * Everything the screens show, for every computer the phone reaches. A backend
 * fills it: [DemoBackend] for captures and tests, `LiveBackend` over Direct
 * Link and the Halterio account otherwise. Screens only read this and call its actions. Main thread only.
 */
class Workspace(val isDemo: Boolean) {
    sealed interface Decision {
        data object Allow : Decision
        data object AllowForThread : Decision
        data object Deny : Decision
        data class Answer(val label: String) : Decision
        data class Answers(val items: List<RequestAnswer>) : Decision
    }

    var hosts by mutableStateOf(listOf<Host>())

    /** Whether the list still shows the last launch's sessions, of [hostId] or any computer, while it connects. */
    fun isUpdating(hostId: String?): Boolean {
        val connecting = hosts.filter { it.link is LinkState.Connecting && (hostId == null || it.id == hostId) }.map { it.id }
        return connecting.isNotEmpty() && threads.any { it.saved && it.hostId in connecting }
    }

    var threads: List<ThreadSummary>
        get() = threadsState.value
        set(value) {
            val old = threadsState.value
            threadsState.value = value
            if (requestDeliveries.isNotEmpty()) {
                requestDeliveries = requestDeliveries.filter { (id, delivery) -> thread(id)?.pending?.id == delivery.requestId }
            }
            // A bug's turn ending (H10).
            pruneHiveAnswers()
            onThreadsChange?.invoke(old)
        }
    private val threadsState = mutableStateOf(listOf<ThreadSummary>())

    /** Told the list before each change: notifications follow it (`Notifier`). */
    var onThreadsChange: ((old: List<ThreadSummary>) -> Unit)? = null
    var transcripts: Map<String, List<TranscriptEntry>>
        get() = transcriptsState.value
        set(value) {
            transcriptsState.value = value
            // A tapped answer's message reaching the bug's transcript (H10).
            pruneHiveAnswers()
        }
    private val transcriptsState = mutableStateOf(mapOf<String, List<TranscriptEntry>>())
    var diffs by mutableStateOf(mapOf<String, List<DiffFile>>())

    /** Follow-ups queued while a turn runs, sent in order when it ends. */
    var queued by mutableStateOf(mapOf<String, List<String>>())

    /** Every computer's agents and models (`ListHarnesses`, `ListModels`), merged. */
    var catalog by mutableStateOf(AgentCatalog(state = AgentCatalog.State.Loading))

    /** Each computer's own catalog, by host id: the model picker lists the session's computer's. */
    var catalogs by mutableStateOf(mapOf<String, AgentCatalog>())

    /** An agent's models fetched on demand (its tab opened with none loaded, e.g. a disabled agent a session uses). */
    fun loadModels(hostId: String?, agent: String) {
        val id = hostId ?: return
        backend?.loadModels(id, agent, this)
    }

    /** The picker's catalog for a computer: its own when the phone has it, else every computer's. */
    fun catalogFor(hostId: String?): AgentCatalog = hostId?.let { catalogs[it] } ?: catalog

    /** Starred models, kept by this phone (`halterio.model.favorites`). */
    var favorites: List<FavoriteModel>
        get() = favoritesState.value
        set(value) {
            favoritesState.value = value
            onFavoritesChange?.invoke(value)
        }
    private val favoritesState = mutableStateOf(listOf<FavoriteModel>())

    /** Told the stars after each change: the app keeps them (SharedPreferences). */
    var onFavoritesChange: ((List<FavoriteModel>) -> Unit)? = null

    /** Files attached to a composer's draft, by composer key (a session id, or New session's). */
    var attachments by mutableStateOf(mapOf<String, List<DraftAttachment>>())

    /** An upload in progress, 0…1, by composer key. */
    var uploads by mutableStateOf(mapOf<String, Float>())

    /** What a composer says about its attachments or a failed send, by composer key. */
    var composerNotices by mutableStateOf(mapOf<String, String>())

    /** Thumbnails of attached images already fetched (`ReadAttachmentChunk`), by host path. */
    var attachmentImages by mutableStateOf(mapOf<String, ByteArray>())

    /** `ListCommands` + `ListSkills` replies, by computer + agent + place, while the app runs. */
    private val slashCache = mutableMapOf<String, List<SlashRow>>()

    /** Pull requests linked to sessions; a pull request's page reads when it last changed from here. */
    var pullRequests by mutableStateOf(listOf<PullRequestListing>())

    /**
     * `GetChangeRequest` replies by URL, kept when a refresh fails so an
     * offline computer still shows what was last seen.
     */
    var changeRequests by mutableStateOf(mapOf<String, CachedChangeRequest>())
    var changeRequestsLoading by mutableStateOf(setOf<String>())
    var changeRequestErrors by mutableStateOf(mapOf<String, String>())

    /** Live: why a computer can't be reached right now, by host id. */
    var hostErrors by mutableStateOf(mapOf<String, String>())

    /** Each paired computer's Cloud (MC1), by host id. */
    var cloudStates by mutableStateOf(mapOf<String, CloudState>())

    /** A Start or Stop that failed, by Cloud computer id. */
    var cloudErrors by mutableStateOf(mapOf<String, String>())

    /**
     * Whether a computer let this phone browse its folders, by host id: its last answer, which outranks the
     * scopes kept from pairing (they can change on the computer since).
     */
    var projectAccess by mutableStateOf(mapOf<String, Boolean>())

    /** Cloud sandboxes: each session's record, the account's list, and what the sandbox screens asked for (`CloudSandbox.kt`). */
    var sandbox by mutableStateOf(SandboxStore())

    /** Signed in to Halterio: the account's Cloud computers, straight from Halterio (MC2). null when signed out. */
    var accountCloud: AccountCloud?
        get() = accountCloudState.value
        set(value) {
            accountCloudState.value = value
            // Signed out: the account's GitHub repositories went with it.
            if (value == null) {
                githubRepos = GithubReposState.Idle
                cloudUseEdits = CloudUseEdits()
            }
        }
    private val accountCloudState = mutableStateOf<AccountCloud?>(null)

    /** What was changed about how agents use Cloud and isn't answered yet. */
    var cloudUseEdits by mutableStateOf(CloudUseEdits())

    /** The signed-in account's GitHub repositories, for a Cloud session's project picker (`loadGithubRepos`). */
    var githubRepos by mutableStateOf<GithubReposState>(GithubReposState.Idle)

    /** This phone's name as its computers list it (the missing-scope line). */
    var phoneName by mutableStateOf("this phone")

    /** Live: the Changes sheet's diff, fetched on demand (`GetCheckoutDiff`). */
    var diffErrors by mutableStateOf(mapOf<String, String>())

    /** Sessions whose diff is being fetched now. */
    var diffsLoading by mutableStateOf(setOf<String>())

    /** What the Changes sheet shows when it has no files to list: still loading, then why it couldn’t load, then that there are none. */
    sealed interface ChangesState {
        data object Files : ChangesState
        data object Loading : ChangesState
        data class Failed(val message: String) : ChangesState
        data object Empty : ChangesState
    }

    fun changesState(threadId: String): ChangesState {
        val files = diffs[threadId]
        return when {
            !files.isNullOrEmpty() -> ChangesState.Files
            threadId in diffsLoading && files == null -> ChangesState.Loading
            else -> diffErrors[threadId]?.let(ChangesState::Failed) ?: ChangesState.Empty
        }
    }

    /** The session on screen; its finished turns are seen at once. */
    var openThreadId by mutableStateOf<String?>(null)
        private set

    /** Rows held in the group they were opened in (sidebar spec §3.6). */
    var heldGroups by mutableStateOf(mapOf<String, AttentionGroup>())
        private set

    var backend: WorkspaceBackend? = null

    // Reads

    fun host(id: String): Host? = hosts.firstOrNull { it.id == id }

    /** Older hosts can still confirm a single permission with ListFolders or CloudComputers. */
    fun confirmedScope(host: Host, permission: Scope): Boolean? = when {
        !host.link.isOnline -> null
        host.scopeSource == ScopeSource.Host -> permission in host.scopes
        permission == Scope.Workspace -> projectAccess[host.id]
        permission == Scope.Cloud -> cloud(host.id).access.scopeGranted
        else -> null
    }
    fun thread(id: String): ThreadSummary? = threads.firstOrNull { it.id == id }

    private val familiesKept = Kept({ listOf(threads) }) { SideChats.families(threads) }

    /** Side chats, by chat (`SideChats`): rollups, attention, Stop all. */
    val families: Map<String, ChatFamily> get() = familiesKept.value

    fun family(id: String): ChatFamily? = families[id]

    /** The Hive's bugs as the computers publish them (`WatchSidebarPreferences`), oldest first. */
    var hive: List<HiveMember>
        get() = hiveState.value
        set(value) {
            hiveState.value = value
            pruneHiveAnswers()
        }
    private val hiveState = mutableStateOf(listOf<HiveMember>())

    private val hiveRowsKept = Kept({ listOf(hive, threads) }) { Hive.rows(hive, threads) }
    private val hiveSearch = Kept({ listOf(hive, threads) }) { HiveSearch(hiveRows, hive, threads) }

    /**
     * The Hive section: each bug whose session this phone knows, with its
     * line and crew (`crates/mobile-link`'s `hiveRows`, as on the desktop).
     */
    val hiveRows: List<HiveBugRow> get() = hiveRowsKept.value

    private val hiveIdsKept = Kept({ listOf(hiveRows) }) { hiveRows.map { it.id }.toSet() }

    /** Bugs leave the Sessions list: they have one place, the Hive. */
    val hiveIds: Set<String> get() = hiveIdsKept.value

    private val hiveThreadIdsKept = Kept({ listOf(hiveRows) }) { hiveRows.flatMap { it.threadIds }.toSet() }

    /** So do the other conversations of a bug with a row (H13). */
    val hiveThreadIds: Set<String> get() = hiveThreadIdsKept.value

    /** What a bug's Overview read from its home (`HiveFiles`), by session id. */
    var hiveHomes by mutableStateOf(mapOf<String, HiveHome>())
    var hiveHomeErrors by mutableStateOf(mapOf<String, String>())

    /** What a bug's Overview read of its timers (H8), by bug. */
    var hiveSchedules by mutableStateOf(mapOf<String, HiveScheduleState>())

    /** Answers tapped under a bug's "Needs you" lines (H10), by bug, while the app runs. */
    var hiveAnswers by mutableStateOf(mapOf<String, List<HiveAnswer>>())

    /** The last Hive action that failed for a bug (pause, resume, an answer, a timer), in the desktop's words. */
    var hiveErrors by mutableStateOf(mapOf<String, String>())

    /** Bugs whose Pause or Resume waits on their computer. */
    var hivePausing by mutableStateOf(setOf<String>())

    /** Timer switches waiting on the computer, by automation id. */
    var hiveTimerFlips by mutableStateOf(mapOf<String, Boolean>())

    /**
     * Where the Hive's actions run (pause, resume, an answer, a timer): they
     * outlive the row or sheet that started them, as a send does, so closing
     * the Overview mid-call still brings back the buttons or the error.
     */
    val hiveScope: CoroutineScope by lazy { CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate) }

    /**
     * What a tapped answer is kept for (H10), the desktop's rule (mobile-link's
     * `hivePruneAnswers`): while its line is listed and the lead hasn't had its
     * turn with it. The bug's transcript counts only while it is the open
     * session, as on the desktop.
     */
    fun pruneHiveAnswers() {
        if (hiveAnswers.isEmpty()) return
        val kept = hiveAnswers.mapNotNull { (bugId, answers) ->
            val transcript = if (openThreadId == bugId) transcripts[bugId]?.map { it.id } else null
            hivePruneAnswers(
                answers,
                hiveRow(bugId)?.needs.orEmpty().map { it.text },
                bug(bugId)?.needsAtMs,
                thread(bugId)?.indicator == ChatIndicator.Working,
                transcript,
            ).takeIf { it.isNotEmpty() }?.let { bugId to it }
        }.toMap()
        if (kept != hiveAnswers) hiveAnswers = kept
    }

    fun isTopLevel(thread: ThreadSummary): Boolean = families[thread.id]?.topLevel ?: (thread.parentId == null)

    /** Listed sessions are top level; side chats show under their parent, and a bug and its other conversations are in the Hive instead. */
    fun isListed(thread: ThreadSummary): Boolean = isTopLevel(thread) && thread.id !in hiveIds && thread.id !in hiveThreadIds

    fun bug(threadId: String): HiveMember? = hive.firstOrNull { it.sessionId == threadId }
    fun hiveRow(threadId: String): HiveBugRow? = hiveRows.firstOrNull { it.id == threadId }

    /** The Hive section under the computer filter and the search. */
    fun hiveSection(hostFilter: String?, search: String): List<HiveBugRow> {
        val filter = SessionFilter(hostFilter, search)
        if (hiveRows.isEmpty() || !filter.hasQuery) {
            return if (hostFilter == null) hiveRows else hiveRows.filter { thread(it.id)?.hostId == hostFilter }
        }
        return hiveSearch.value.matching(filter)
    }

    /** What a bug's session shows while there is nothing in it to read. */
    fun hiveGreeting(threadId: String): HiveGreeting? {
        val thread = thread(threadId) ?: return null
        if (thread.parentId != null || bug(threadId) == null) return null
        return Hive.greeting(transcripts[threadId].orEmpty(), thread.preview, thread.indicator)
    }

    /** Read a bug's home again (`HiveFiles {chatId}`), for its Overview. */
    suspend fun loadHiveHome(threadId: String) {
        val backend = backend ?: return
        try {
            hiveHomes = hiveHomes + (threadId to backend.hiveHome(threadId, this))
            hiveHomeErrors = hiveHomeErrors - threadId
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            hiveHomeErrors = hiveHomeErrors + (threadId to listOfNotNull("Couldn’t read the bug’s home.", error.message).joinToString(" "))
        }
    }

    /** One file of a bug's home, whole (`HiveFiles {chatId, file}`). */
    suspend fun hiveFile(threadId: String, name: String): HiveFileContent =
        (backend ?: throw WorkspaceException.notFound).hiveFile(threadId, name, this)

    /** `thread`'s status as attention sees it: a parent whose side chat waits on an answer needs you. */
    fun attention(thread: ThreadSummary): ChatIndicator {
        // A bug whose crew or digest needs you does too (its face's status).
        if (thread.id in hiveIds) hiveRow(thread.id)?.let { return Hive.faceStatus(it.status) }
        return families[thread.id]?.attentionIndicator ?: thread.indicator
    }

    val needsYouCount: Int
        // A bug's other conversation counts in its bug (H13).
        get() = threads.count {
            !it.archived && isTopLevel(it) && it.id !in hiveThreadIds && !isSnoozed(it) &&
                AttentionGroup.of(attention(it)) == AttentionGroup.NeedsYou
        }

    fun sections(organization: Organization, hostFilter: String?, search: String): List<ThreadSection> {
        val filter = SessionFilter(hostFilter, search)
        val now = clock.toEpochMilli()
        val visible = threads.filter { isListed(it) && !isSnoozed(it) && filter.matches(it) }.map { thread ->
            // A woken session sorts as if it moved when it woke.
            val activity = snoozeActivityMs(thread.updatedAt.toEpochMilli(), snoozes[thread.id], now)
            if (activity > thread.updatedAt.toEpochMilli()) thread.copy(updatedAt = Instant.ofEpochMilli(activity)) else thread
        }
        val attention = visible.associate { it.id to attention(it) }
        return ThreadSections.make(visible, organization, hosts, heldGroups, attention)
    }

    /** Settled sessions (the desktop's archive shelf), most recent first. */
    fun settled(hostFilter: String?, search: String): List<ThreadSummary> {
        val filter = SessionFilter(hostFilter, search)
        return threads.filter { it.archived && isListed(it) && filter.matches(it) }.sortedWith(ThreadSections.recency)
    }

    // Snooze

    private val snoozesState = mutableStateOf(mapOf<String, Long>())

    /** Snoozed sessions (`snooze:<chatId>` rows, T1): until when, ms since the epoch. Every computer publishes the account's. */
    var snoozes: Map<String, Long>
        get() = snoozesState.value
        set(value) {
            if (value == snoozesState.value) return
            snoozesState.value = value
            clock = Instant.now()
        }

    /**
     * When the snooze rules last looked. Moved when a snooze changes and, by
     * the screen's timer ([nextSnoozeWake]), when the soonest one ends, so a
     * session comes back on its own without the list polling.
     */
    var clock by mutableStateOf(Instant.now())
        private set

    /** The soonest running snooze's end, ms since the epoch: when to look again. */
    val nextSnoozeWake: Long?
        get() = nextSnoozeWakeMs(snoozes.map { SessionSnooze(it.key, it.value) }, clock.toEpochMilli())

    fun tickSnoozeClock() {
        clock = Instant.now()
    }

    /** Whether a snooze hides `thread` now. One that asks a question itself is back (its own status, as on the desktop: a side chat's question doesn't wake its parent). */
    fun isSnoozed(thread: ThreadSummary): Boolean {
        val until = snoozes[thread.id] ?: return false
        return snoozeHides(until, SideChats.status(thread.indicator), clock.toEpochMilli())
    }

    /**
     * Whether the phone offers Snooze for `thread`. Not for a session that runs
     * on a device the phone reaches through a paired computer (a WSL distro, a
     * Cloud computer a desktop relays): the write would land in that device's
     * registry, but the phone reads snoozes from the relaying computer, so the
     * snooze would undo itself on its next preferences item.
     */
    fun canSnooze(thread: ThreadSummary): Boolean = !thread.archived && thread.computerId == null

    /** Hide a session until `until`, or wake it now with null. */
    fun snooze(threadId: String, until: Instant?) {
        val thread = thread(threadId) ?: return
        if (until != null && !canSnooze(thread)) return
        val ms = until?.toEpochMilli()
        clock = Instant.now()
        snoozes = if (ms == null) snoozes - threadId else snoozes + (threadId to ms)
        backend?.snoozed(threadId, ms, this)
    }

    fun wake(threadId: String) = snooze(threadId, null)

    /** The Snoozed shelf under the computer filter and the search, soonest first (`snoozedShelf`). Settled sessions stay on the Settled shelf. */
    fun snoozed(hostFilter: String?, search: String): List<SnoozedThread> {
        if (snoozes.isEmpty()) return emptyList()
        val filter = SessionFilter(hostFilter, search)
        val candidates = threads.filter { it.id in snoozes && isListed(it) && filter.matches(it) }
        val nodes = candidates.map { thread ->
            ChatNode(
                id = thread.id, parentChatId = thread.parentId, archived = thread.archived,
                status = SideChats.status(thread.indicator), branch = thread.branch, activityMs = thread.updatedAt.toEpochMilli(),
            )
        }
        val rows = snoozedShelf(candidates.mapNotNull { t -> snoozes[t.id]?.let { SessionSnooze(t.id, it) } }, nodes, clock.toEpochMilli())
        return rows.mapNotNull { row -> thread(row.sessionId)?.let { SnoozedThread(it, Instant.ofEpochMilli(row.untilMs)) } }
    }

    // Actions

    fun open(threadId: String) {
        val previous = openThreadId
        if (previous != null && previous != threadId) heldGroups = heldGroups - previous
        openThreadId = threadId
        backend?.opened(threadId, this)
        val thread = thread(threadId) ?: return
        heldGroups = heldGroups + (threadId to AttentionGroup.of(attention(thread)))
        if (thread.indicator == ChatIndicator.Completed) {
            update(threadId) { it.copy(indicator = ChatIndicator.Idle) }
            backend?.markedSeen(threadId, this)
        }
    }

    fun close(threadId: String) {
        if (openThreadId == threadId) openThreadId = null
        backend?.closed(threadId, this)
    }

    private data class RequestDelivery(val requestId: String, val failed: Boolean = false)
    private var requestDeliveries by mutableStateOf(mapOf<String, RequestDelivery>())

    fun isAnswering(threadId: String): Boolean = requestDeliveries[threadId]?.failed == false
    fun responseError(threadId: String): String? =
        if (requestDeliveries[threadId]?.failed == true) "Couldn’t send your answer. Try again." else null

    fun respond(threadId: String, decision: Decision, requestId: String? = null) {
        submitAnswer(threadId, decision, requestId) {}
    }

    /** A notification waits for the same delivery, and can cancel it on timeout. */
    suspend fun respondNow(threadId: String, decision: Decision, requestId: String? = null): Boolean =
        suspendCancellableCoroutine { result ->
            val job = submitAnswer(threadId, decision, requestId) { result.resume(it) }
            result.invokeOnCancellation { job?.cancel() }
        }

    private fun submitAnswer(threadId: String, decision: Decision, requestId: String?, complete: (Boolean) -> Unit): Job? {
        val thread = thread(threadId)
        val pending = thread?.pending
        val target = backend
        if (pending == null || requestId != null && pending.id != requestId || isAnswering(threadId) ||
            host(thread.hostId)?.link?.isOnline != true || target == null || pending.answersFor(decision) == null
        ) {
            complete(false)
            return null
        }
        requestDeliveries = requestDeliveries + (threadId to RequestDelivery(pending.id))
        return target.respond(threadId, decision, pending.id, this) { accepted ->
            // A watch update can replace the prompt before the call completes.
            if (thread(threadId)?.pending?.id == pending.id) {
                if (accepted) update(threadId) { it.copy(pending = null, indicator = ChatIndicator.Working) }
                else requestDeliveries = requestDeliveries + (threadId to RequestDelivery(pending.id, failed = true))
            }
            complete(accepted)
        }
    }

    // Attachments

    fun attach(key: String, files: List<DraftAttachment>) {
        val current = attachments[key].orEmpty()
        val room = Attachments.MAX_COUNT - current.size
        if (files.size > room) composerNotices = composerNotices + (key to "A message can carry ${Attachments.MAX_COUNT} files at most.")
        if (room <= 0) return
        attachments = attachments + (key to current + files.take(room))
    }

    fun detach(key: String, id: String) {
        val left = attachments[key].orEmpty().filter { it.id != id }
        attachments = if (left.isEmpty()) attachments - key else attachments + (key to left)
    }

    fun notice(key: String, text: String?) {
        composerNotices = if (text == null) composerNotices - key else composerNotices + (key to text)
    }

    /**
     * Send a message with files: upload each to the computer the session runs on, then
     * run (or queue, while a turn runs) with the paths. Throws with a sentence to show;
     * the caller keeps the draft and the files then.
     */
    suspend fun sendWithAttachments(text: String, threadId: String, files: List<DraftAttachment>) {
        val thread = thread(threadId) ?: return
        if (files.isEmpty()) {
            send(text, threadId)
            return
        }
        if (thread.archived) restore(threadId)
        val busy = thread.indicator == ChatIndicator.Working
        val backend = backend ?: return
        if (busy) backend.queueBlocked(threadId, this)?.let { throw WorkspaceException(it) }
        uploads = uploads + (threadId to 0f)
        try {
            val shown = backend.sendFiles(text.trim(), threadId, files, busy, this) { uploads = uploads + (threadId to it) }
            if (backend.isLive) {
                if (busy) enqueue(threadId, shown) else update(threadId) { it.copy(indicator = ChatIndicator.Working) }
            }
        } finally {
            uploads = uploads - threadId
        }
    }

    /** An attached image's bytes, fetched once from the session's computer. */
    suspend fun attachmentImage(threadId: String, path: String): ByteArray? {
        attachmentImages[path]?.let { return it }
        val bytes = try {
            backend?.attachmentBytes(threadId, path, this)
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            null
        } ?: return null
        attachmentImages = attachmentImages + (path to bytes)
        return bytes
    }

    // Slash commands

    /** The "/" list for a session or New session; empty when the computer is offline or the call fails. */
    suspend fun slashCommands(place: SlashPlace): List<SlashRow> {
        val key = place.cacheKey
        slashCache[key]?.let { return it }
        val backend = backend ?: return emptyList()
        val rows = try {
            backend.slashCommands(place, this)
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            return emptyList()
        }
        if (rows.isNotEmpty()) slashCache[key] = rows
        return rows
    }

    /** Send a message. While a turn runs it is queued, unless `steer` asks the agent to take it now. */
    fun send(text: String, threadId: String, steer: Boolean = false) {
        val message = text.trim()
        val thread = thread(threadId)
        if (message.isEmpty() || thread == null) return
        if (thread.archived) restore(threadId)
        val busy = thread.indicator == ChatIndicator.Working
        if (backend?.isLive == true) {
            // The host echoes the message through the transcript watch.
            if (busy && !steer) enqueue(threadId, message)
            if (!busy) update(threadId) { it.copy(indicator = ChatIndicator.Working) }
            backend?.sent(message, threadId, steer, this)
            return
        }
        if (busy && !steer) {
            enqueue(threadId, message)
            return
        }
        append(TranscriptEntry.User(UUID.randomUUID().toString(), message), threadId)
        update(threadId) { it.copy(indicator = ChatIndicator.Working, updatedAt = Instant.now()) }
        backend?.sent(message, threadId, steer, this)
    }

    private fun enqueue(threadId: String, text: String) {
        queued = queued + (threadId to queued[threadId].orEmpty() + text)
    }

    fun unqueue(threadId: String, offset: Int) {
        val queue = queued[threadId] ?: return
        if (offset !in queue.indices) return
        queued = queued + (threadId to queue.filterIndexed { i, _ -> i != offset })
    }

    fun stop(threadId: String) {
        if (thread(threadId)?.indicator != ChatIndicator.Working) return
        backend?.stopped(threadId, this)
        update(threadId) { it.copy(indicator = ChatIndicator.Idle, activity = null) }
    }

    /**
     * Stop all: interrupt every side chat of `parentId` that is working or
     * waiting on an answer, with the command the Stop button sends.
     */
    fun stopSideChats(parentId: String) {
        val ids = families[parentId]?.stopAll.orEmpty()
        for (id in ids) {
            backend?.stopped(id, this)
            update(id) { it.copy(indicator = ChatIndicator.Idle, activity = null, pending = null) }
        }
    }

    fun setModel(model: ModelChoice, threadId: String) {
        val thread = thread(threadId) ?: return
        update(threadId) { it.copy(model = model) }
        backend?.configured(threadId, model, thread.access, this)
    }

    fun setAccess(access: AccessMode, threadId: String) {
        val thread = thread(threadId) ?: return
        update(threadId) { it.copy(access = access) }
        backend?.configured(threadId, thread.model, access, this)
    }

    fun archive(threadId: String) {
        if (thread(threadId) == null) return
        update(threadId) { it.copy(archived = true) }
        backend?.archived(threadId, true, this)
    }

    /** Bring a settled session back into the list. */
    fun restore(threadId: String) {
        if (thread(threadId) == null) return
        update(threadId) { it.copy(archived = false) }
        backend?.archived(threadId, false, this)
    }

    fun markSeen(threadId: String) {
        if (thread(threadId)?.indicator != ChatIndicator.Completed) return
        update(threadId) { it.copy(indicator = ChatIndicator.Idle) }
        backend?.markedSeen(threadId, this)
    }

    /** Live: `GetCheckoutDiff` for the Changes sheet. */
    suspend fun loadDiff(threadId: String) {
        val backend = backend ?: return
        if (!backend.isLive) return
        diffsLoading = diffsLoading + threadId
        try {
            diffs = diffs + (threadId to backend.checkoutDiff(threadId, this))
            diffErrors = diffErrors - threadId
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            diffErrors = diffErrors + (threadId to listOfNotNull("Couldn’t load the changes.", error.message).joinToString(" "))
        } finally {
            diffsLoading = diffsLoading - threadId
        }
    }

    fun createThread(
        hostId: String,
        project: Project?,
        branch: String,
        newWorktree: Boolean,
        model: ModelChoice,
        access: AccessMode,
        prompt: String,
        staging: Staging? = null,
    ): String {
        val backend = backend
        if (backend != null && backend.isLive) {
            return backend.createThread(hostId, project, branch, newWorktree, model, access, prompt, this, staging)
        }
        val id = UUID.randomUUID().toString()
        val title = title(prompt)
        threads = threads + ThreadSummary(
            id = id,
            hostId = hostId,
            project = project ?: Project.None,
            title = title,
            branch = if (project == null) null else if (newWorktree) "halterio/${slug(title)}" else branch,
            additions = 0,
            deletions = 0,
            model = model,
            access = access,
            indicator = ChatIndicator.Idle,
            activity = null,
            updatedAt = Instant.now(),
            // A WSL distro's project: the session runs on the distro (W7c).
            computerId = project?.computerId,
            computerName = distroPlace(project, host(hostId)?.name),
        )
        transcripts = transcripts + (id to emptyList())
        if (staging == null) {
            send(prompt, id)
        } else {
            backend?.stageDemo(id, prompt, staging, this) ?: staging.done.complete(Unit)
        }
        return id
    }

    // Pull requests

    fun threadForPullRequest(url: String): ThreadSummary? =
        threads.filter { it.pullRequestUrl == url && !it.archived }.maxByOrNull { it.updatedAt }

    fun listing(url: String): PullRequestListing? = pullRequests.firstOrNull { it.url == url }

    /** Fetch through the computer that owns the checkout (`GetChangeRequest`). */
    suspend fun loadChangeRequest(url: String, hostId: String, refresh: Boolean = false) {
        val backend = backend ?: return
        if (url in changeRequestsLoading) return
        changeRequestsLoading = changeRequestsLoading + url
        try {
            val detail = backend.changeRequest(url, hostId, refresh, this)
            changeRequests = changeRequests + (url to CachedChangeRequest(detail, Instant.now()))
            changeRequestErrors = changeRequestErrors - url
        } catch (error: Exception) {
            changeRequestErrors = changeRequestErrors + (url to (error.message ?: "The pull request couldn’t be loaded."))
        } finally {
            changeRequestsLoading = changeRequestsLoading - url
        }
    }

    /** `PostChangeRequestComment` (review scope). */
    suspend fun postComment(body: String, url: String, hostId: String) {
        val text = body.trim()
        val backend = backend ?: return
        if (text.isEmpty()) return
        val comment = backend.postComment(url, text, hostId, this)
        val cached = changeRequests[url] ?: return
        changeRequests = changeRequests + (url to cached.copy(detail = cached.detail.copy(comments = cached.detail.comments + comment)))
    }

    fun forget(hostId: String) {
        hosts = hosts.filter { it.id != hostId }
        threads = threads.filter { it.hostId != hostId }
        cloudStates = cloudStates - hostId
    }

    // Agent sign-in

    suspend fun agentAccounts(hostId: String): List<AgentAccountRow> = backend?.agentAccounts(hostId, this) ?: emptyList()

    suspend fun startAgentLogin(hostId: String, harness: Harness): AgentLogin =
        (backend ?: throw WorkspaceException.notFound).startAgentLogin(hostId, harness, this)

    suspend fun completeAgentLogin(hostId: String, loginId: String, code: String) {
        backend?.completeAgentLogin(hostId, loginId, code, this)
    }

    suspend fun agentLoginFinished(hostId: String, loginId: String): Boolean =
        backend?.agentLoginFinished(hostId, loginId, this) ?: false

    suspend fun cancelAgentLogin(hostId: String, loginId: String) {
        backend?.cancelAgentLogin(hostId, loginId, this)
    }

    // Backend helpers

    fun update(threadId: String, change: (ThreadSummary) -> ThreadSummary) {
        threads = threads.map { if (it.id == threadId) change(it) else it }
    }

    fun append(entry: TranscriptEntry, threadId: String) {
        transcripts = transcripts + (threadId to transcripts[threadId].orEmpty() + entry)
    }

    /** Replace an assistant entry's text (streaming), or add one. */
    fun setStreamingText(text: String, entryId: String, threadId: String) {
        val entries = transcripts[threadId].orEmpty().toMutableList()
        val at = entries.indexOfLast { it.id == entryId }
        if (at >= 0) entries[at] = TranscriptEntry.Assistant(entryId, text) else entries += TranscriptEntry.Assistant(entryId, text)
        transcripts = transcripts + (threadId to entries)
    }

    /** A turn ended: seen if open, unseen otherwise; then the queue drains. */
    fun finishTurn(threadId: String) {
        if (thread(threadId) == null) return
        update(threadId) {
            it.copy(
                activity = null,
                updatedAt = Instant.now(),
                indicator = if (openThreadId == threadId) ChatIndicator.Idle else ChatIndicator.Completed,
            )
        }
        val queue = queued[threadId].orEmpty()
        if (queue.isNotEmpty()) {
            queued = queued + (threadId to queue.drop(1))
            send(queue.first(), threadId)
        }
    }

    companion object {
        fun title(prompt: String): String {
            val line = prompt.lineSequence().firstOrNull { it.isNotEmpty() } ?: prompt
            return if (line.length > 60) line.take(57) + "…" else line
        }

        fun slug(title: String): String =
            title.lowercase().split(Regex("[^\\p{L}\\p{N}]+")).filter { it.isNotEmpty() }.take(4).joinToString("-")

        /** Where a session in a WSL distro's project runs, as its row says it: "Ubuntu (WSL) on Gaming PC". null for the computer's own projects. */
        fun distroPlace(project: Project?, hostName: String?): String? {
            if (project?.computerId == null) return null
            return dev.halterio.android.link.ffi.relayedDeviceName(project.computerName.orEmpty(), hostName.orEmpty())
        }
    }
}

/**
 * Where actions go. The Direct Link backend turns them into RPCs
 * (`QueueCommand`, `Mutate`) and feeds watch streams back into the store.
 */
interface WorkspaceBackend {
    fun sent(text: String, threadId: String, steer: Boolean, workspace: Workspace)
    /** Complete after queuing on the computer, or synchronously in the demo. */
    fun respond(threadId: String, decision: Workspace.Decision, requestId: String, workspace: Workspace, complete: (Boolean) -> Unit): Job?
    fun stopped(threadId: String, workspace: Workspace)
    suspend fun changeRequest(url: String, hostId: String, refresh: Boolean, workspace: Workspace): ChangeRequestDetail
    suspend fun postComment(url: String, body: String, hostId: String, workspace: Workspace): ChangeRequestComment

    /** Live backends talk to real hosts: the store doesn't echo locally. */
    val isLive: Boolean get() = false

    /** Cloud sandboxes' calls (`CloudSandbox.kt`); null where there are none. */
    val sandboxes: SandboxBackend? get() = null
    fun opened(threadId: String, workspace: Workspace) {}
    fun closed(threadId: String, workspace: Workspace) {}
    fun markedSeen(threadId: String, workspace: Workspace) {}
    fun archived(threadId: String, archived: Boolean, workspace: Workspace) {}
    /** `Mutate {op: setChatSnooze}`: until when, ms since the epoch; null wakes it. */
    fun snoozed(threadId: String, untilMs: Long?, workspace: Workspace) {}
    fun configured(threadId: String, model: ModelChoice, access: AccessMode, workspace: Workspace) {}
    suspend fun checkoutDiff(threadId: String, workspace: Workspace): List<DiffFile> = workspace.diffs[threadId].orEmpty()
    fun createThread(
        hostId: String, project: Project?, branch: String, newWorktree: Boolean,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging? = null,
    ): String = ""

    /** The demo's New session with files: the store's own send, with the files on the message. */
    fun stageDemo(threadId: String, prompt: String, staging: Staging, workspace: Workspace) {
        staging.done.complete(Unit)
    }

    /**
     * Upload `files` to the session's computer, then run with them, or queue them when
     * `queue` (a turn is running). Returns the message text as the transcript will show
     * it. Throws with a sentence to show.
     */
    suspend fun sendFiles(
        text: String, threadId: String, files: List<DraftAttachment>, queue: Boolean, workspace: Workspace, progress: (Float) -> Unit,
    ): String = throw WorkspaceException("This computer can’t take files.")

    /** Why files can't be queued on the session's computer right now; null when they can. */
    fun queueBlocked(threadId: String, workspace: Workspace): String? = null

    /** An attachment's bytes from the session's computer (`ReadAttachmentChunk`). */
    suspend fun attachmentBytes(threadId: String, path: String, workspace: Workspace): ByteArray? = null

    /** `ListModels` for one agent, merged into that computer's catalog. */
    fun loadModels(hostId: String, agent: String, workspace: Workspace) {}

    /** `ListCommands` + `ListSkills` with a slash command. */
    suspend fun slashCommands(place: SlashPlace, workspace: Workspace): List<SlashRow> = emptyList()

    // Cloud through a paired computer (MC1).
    suspend fun refreshCloud(hostId: String, workspace: Workspace) {}
    suspend fun cloudComputer(action: CloudAction, computerId: String, hostId: String, workspace: Workspace) {
        throw WorkspaceException.notFound
    }
    fun createCloudThread(
        hostId: String, project: Project?, branch: String, computerId: String?,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging? = null,
    ): String = ""

    // A GitHub repository no project covers, cloned on a Cloud computer.
    suspend fun githubRepos(workspace: Workspace): GithubRepoListing = GithubRepoListing.Ok(emptyList())
    fun createRepoThread(
        hostId: String, repo: GithubRepo, computerId: String?,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging? = null,
    ): String = ""

    // Adding a project: the computer's folders (`computerId`: a WSL distro it
    // relays, null for itself), a folder made a project, a clone.
    suspend fun folders(hostId: String, computerId: String?, path: String?, workspace: Workspace): FolderListing = throw WorkspaceException.notFound
    suspend fun drives(hostId: String, computerId: String?, workspace: Workspace): List<RemoteDrive> = emptyList()

    /** The new project's id. */
    suspend fun addProject(hostId: String, computerId: String?, path: String, isRepo: Boolean, workspace: Workspace): String =
        throw WorkspaceException.notFound
    suspend fun cloneProject(hostId: String, computerId: String?, url: String, parent: String?, workspace: Workspace): String =
        throw WorkspaceException.notFound

    // The signed-in account's Cloud computers, through Halterio (MC2).
    suspend fun refreshAccount(workspace: Workspace) {}
    suspend fun accountCloudComputer(action: CloudAction, computerId: String, workspace: Workspace) {
        throw WorkspaceException.notFound
    }
    suspend fun addCloudComputer(machine: String?, workspace: Workspace) {
        throw WorkspaceException.notFound
    }

    /** Change one thing about how agents use Cloud; `was` is what Halterio last said of it. */
    suspend fun setCloudUse(was: CloudAgentUse, setting: CloudUseSetting, value: UInt?, workspace: Workspace): CloudAgentUse =
        throw WorkspaceException.notFound

    // The cloud providers those are made at.
    suspend fun connectCloudProvider(provider: String, key: String, workspace: Workspace): AccountProviders = throw WorkspaceException.notFound
    suspend fun startCloudProviderSignIn(provider: String, workspace: Workspace): CloudProviderSignIn = throw WorkspaceException.notFound
    suspend fun cloudProviderSignInStep(signIn: CloudProviderSignIn, workspace: Workspace): CloudProviderSignInStep = CloudProviderSignInStep.Waiting
    suspend fun setCloudMachinePlace(what: CloudMachineUse, connectionId: String, workspace: Workspace): AccountProviders =
        throw WorkspaceException.notFound
    suspend fun disconnectCloudProvider(connection: CloudConnection, forget: Boolean, workspace: Workspace): CloudDisconnect =
        throw WorkspaceException.notFound

    // An agent's sign-in on a computer (the Cloud computer's Agents group).
    suspend fun agentAccounts(hostId: String, workspace: Workspace): List<AgentAccountRow> = emptyList()
    suspend fun startAgentLogin(hostId: String, harness: Harness, workspace: Workspace): AgentLogin = throw WorkspaceException.notFound

    /** Finish with the code the sign-in page showed. */
    suspend fun completeAgentLogin(hostId: String, loginId: String, code: String, workspace: Workspace) {
        throw WorkspaceException.notFound
    }

    /** Whether a device-code sign-in landed: true when done, false while it waits; throws when it failed. */
    suspend fun agentLoginFinished(hostId: String, loginId: String, workspace: Workspace): Boolean = throw WorkspaceException.notFound
    suspend fun cancelAgentLogin(hostId: String, loginId: String, workspace: Workspace) {}

    // A bug's home on its computer (the Hive's Overview).
    suspend fun hiveHome(threadId: String, workspace: Workspace): HiveHome = HiveHome(home = "", files = emptyList())
    suspend fun hiveFile(threadId: String, name: String, workspace: Workspace): HiveFileContent = throw WorkspaceException.notFound

    /** `Mutate setHivePaused` (H11). */
    suspend fun hivePaused(threadId: String, paused: Boolean, workspace: Workspace): Unit = throw WorkspaceException.notFound

    /** `QueueMessage {holdForTurnEnd: true}`: an answer tapped in the Overview (H10). Its reply's JSON (`{"id": <queue row>}`). */
    suspend fun hiveAnswered(text: String, threadId: String, workspace: Workspace): String = throw WorkspaceException.notFound

    /** `ListAutomations` on the bug's computer (H8): the snapshot's JSON. */
    suspend fun hiveTimers(threadId: String, workspace: Workspace): String = throw WorkspaceException.notFound

    /** `SetAutomationEnabled` on the bug's computer. */
    suspend fun hiveTimer(automationId: String, enabled: Boolean, threadId: String, workspace: Workspace): Unit =
        throw WorkspaceException.notFound
}

data class PullRequestListing(
    val url: String,
    val hostId: String,
    val number: Int,
    val title: String,
    val updatedAt: Instant,
)

data class CachedChangeRequest(val detail: ChangeRequestDetail, val fetchedAt: Instant)

class WorkspaceException(
    message: String,
    /** The link to this computer is down (`offline`). */
    val offlineHost: String? = null,
    /** No connection holds what was asked for (`notFound`). */
    val isNotFound: Boolean = false,
) : Exception(message) {
    companion object {
        fun offline(host: String) = WorkspaceException("$host is offline. Pull request details come through it.", offlineHost = host)
        val notFound get() = WorkspaceException("The computer couldn’t load this pull request.", isNotFound = true)
    }
}

/**
 * Files for a new session's first message: uploaded once the chat exists (on the computer
 * it was placed on), before its first run. `done` completes when the run was sent, or
 * fails with a sentence to show; New session waits for it and keeps the draft on failure.
 */
class Staging(val files: List<DraftAttachment>, val progress: (Float) -> Unit) {
    val done = kotlinx.coroutines.CompletableDeferred<Unit>()
}

/** Where the "/" list comes from: a session (`chatId`), or New session's project (`spaceId`). */
data class SlashPlace(val hostId: String, val harness: String, val chatId: String? = null, val spaceId: String? = null) {
    val cacheKey: String get() = "$hostId\u0000$harness\u0000${chatId ?: ""}\u0000${spaceId ?: ""}"
}
