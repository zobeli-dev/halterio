package dev.halterio.android.link

import android.util.Log
import dev.halterio.android.link.ffi.AccountProviders
import dev.halterio.android.link.ffi.CloudAgentUse
import dev.halterio.android.link.ffi.CloudUseSetting
import dev.halterio.android.link.ffi.CloudConnection
import dev.halterio.android.link.ffi.CloudDisconnect
import dev.halterio.android.link.ffi.CloudMachineUse
import dev.halterio.android.link.ffi.CloudProviderSignIn
import dev.halterio.android.link.ffi.CloudProviderSignInStep
import dev.halterio.android.link.ffi.HiveFileContent
import dev.halterio.android.link.ffi.HiveHolder
import dev.halterio.android.link.ffi.HiveHome
import dev.halterio.android.link.ffi.HiveMember
import dev.halterio.android.link.ffi.handoffPreview
import dev.halterio.android.link.ffi.hiveBugs
import dev.halterio.android.link.ffi.hiveKnownParts
import dev.halterio.android.link.ffi.hiveRowHolder
import dev.halterio.android.link.ffi.isHiveKickoff
import dev.halterio.android.link.ffi.mergeHiveBugs
import dev.halterio.android.model.SandboxBackend
import dev.halterio.android.link.ffi.parseHiveFile
import dev.halterio.android.link.ffi.parseHiveHome
import dev.halterio.android.link.ffi.sidebarSnoozes
import dev.halterio.android.link.ffi.ProjectRow
import dev.halterio.android.link.ffi.RelayedDevice
import dev.halterio.android.link.ffi.projectSections
import dev.halterio.android.link.ffi.relayedDeviceName
import dev.halterio.android.link.ffi.relayedDistros
import dev.halterio.android.model.RelayedComputer
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.ProcessLifecycleOwner
import dev.halterio.android.link.ffi.Account
import dev.halterio.android.link.ffi.AccountDevice
import dev.halterio.android.link.ffi.Link
import dev.halterio.android.link.ffi.LinkException
import dev.halterio.android.link.ffi.PairedHostRecord
import dev.halterio.android.link.ffi.PairingDevice
import dev.halterio.android.link.ffi.CloudUnavailable
import dev.halterio.android.link.ffi.StreamListener
import dev.halterio.android.link.ffi.Subscription
import dev.halterio.android.link.ffi.cloudRefusal
import dev.halterio.android.link.ffi.cloudStartFailure
import dev.halterio.android.link.ffi.cloudWakingText
import dev.halterio.android.link.ffi.AccountRoute
import dev.halterio.android.link.ffi.PairedRoute
import dev.halterio.android.link.ffi.SavedComputer
import dev.halterio.android.link.ffi.SavedSessions
import dev.halterio.android.link.ffi.SavedStream
import dev.halterio.android.link.ffi.appReturned
import dev.halterio.android.link.ffi.connectComputer
import dev.halterio.android.link.ffi.networkChanged
import dev.halterio.android.link.ffi.pairWithCode
import dev.halterio.android.link.ffi.pairWithOffer
import dev.halterio.android.link.ffi.KnownHostKey
import dev.halterio.android.link.ffi.pairingConflict
import dev.halterio.android.link.ffi.pairingDirectoryUnreadable
import dev.halterio.android.link.ffi.parseOffer
import dev.halterio.android.link.ffi.sealQueueCommand
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.AccountCloud
import dev.halterio.android.model.AgentAccountRow
import dev.halterio.android.model.AgentLogin
import dev.halterio.android.model.AgentCatalog
import dev.halterio.android.model.AgentInfo
import dev.halterio.android.model.Attachments
import dev.halterio.android.model.CatalogModel
import dev.halterio.android.model.DraftAttachment
import dev.halterio.android.model.SlashCommands
import dev.halterio.android.model.SlashPlace
import dev.halterio.android.model.SlashRow
import dev.halterio.android.model.Staging
import dev.halterio.android.model.ChangeRequestComment
import dev.halterio.android.model.ChangeRequestDetail
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.CloudAccess
import dev.halterio.android.model.CloudAction
import dev.halterio.android.model.CloudComputer
import dev.halterio.android.model.CloudState
import dev.halterio.android.model.DiffFile
import dev.halterio.android.model.GithubChoice
import dev.halterio.android.model.FolderListing
import dev.halterio.android.model.GithubRepo
import dev.halterio.android.model.RemoteDrive
import dev.halterio.android.model.GithubRepoListing
import dev.halterio.android.model.Harness
import dev.halterio.android.model.Host
import dev.halterio.android.model.HostKind
import dev.halterio.android.model.LinkPath
import dev.halterio.android.model.LinkState
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Project
import dev.halterio.android.model.PullRequestListing
import dev.halterio.android.model.Scope
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.WorkspaceBackend
import dev.halterio.android.model.WorkspaceException
import dev.halterio.android.model.answersFor
import dev.halterio.android.model.capitalizedFirst
import dev.halterio.android.model.defaultCloudComputer
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonObject
import java.time.Instant
import java.util.UUID

/** A [LinkException]'s own words (UniFFI's `message` prefixes them with the field name). */
val LinkException.text: String
    get() = when (this) {
        is LinkException.Pairing -> reason
        is LinkException.Unreachable -> reason
        is LinkException.Rpc -> reason
        is LinkException.Failed -> reason
        is LinkException.Revoked -> "this computer no longer accepts this phone"
        is LinkException.Closed -> "the connection closed"
        is LinkException.SignedOut -> "Sign in to Halterio again."
        is LinkException.Refused -> reason
    }

fun describe(error: LinkException): String = when (error) {
    is LinkException.Unreachable -> "Can’t reach it (${error.text})."
    is LinkException.Revoked -> "This phone was removed on the computer."
    is LinkException.Closed -> "The connection closed."
    else -> error.text
}

class LiveException(message: String) : Exception(message)

/** The queue without the follow-ups the host has turned into user messages. */
internal fun drainQueued(
    queued: Map<String, List<String>>,
    transcripts: Map<String, List<TranscriptEntry>>,
): Map<String, List<String>> = queued.mapValues { (chatId, texts) ->
    if (texts.isEmpty()) return@mapValues texts
    val users = transcripts[chatId].orEmpty().filterIsInstance<TranscriptEntry.User>()
    val sent = users.map { it.text }.toSet()
    // A queued message with files: the computer writes its own trailer, so
    // the same files say it is the same message (as on iOS).
    val sentFiles = users.map { it.attachments }.filter { it.isNotEmpty() }.toSet()
    texts.filter { text ->
        val paths = Attachments.split(text).paths
        text !in sent && (paths.isEmpty() || paths !in sentFiles)
    }
}

/** Whether the app is on screen (true where there is no process lifecycle, as in unit tests). */
internal fun appInForeground(): Boolean = runCatching {
    ProcessLifecycleOwner.get().lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
}.getOrDefault(true)

/**
 * The real thing: every computer the phone can reach (`crates/mobile-link`).
 * Paired computers over Direct Link, and, signed in to Halterio, the account's
 * computers over the account relay and its Cloud computers
 * (`LiveBackendAccount.kt`). Watch streams fill the [Workspace]; its actions
 * become RPCs, the same ones the desktop sends (`QueueCommand`,
 * `QueueMessage`, `Mutate`, …). Main thread.
 */
class LiveBackend(
    val store: PairedHostStore,
    val identity: LinkIdentity,
    val device: PairingDevice,
    /** What the last launch knew, shown until the computers answer. Null in tests. */
    val saved: SavedSessions? = null,
) : WorkspaceBackend {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    internal val connections = mutableMapOf<String, HostConnection>()
    internal var workspace: Workspace? = null
        private set
    private var rebuildScheduled = false

    // The Halterio account, when signed in (`LiveBackendAccount.kt`).
    var account: Account? = null
        internal set

    /** The account's computers as the registry room last listed them. */
    internal var accountDevices: List<AccountDevice> = emptyList()

    /** Whether the account said, or failed to say, which computers it has: until then [accountDevices] are the last launch's. */
    internal var accountAsked = true
    internal var accountCloud: AccountCloud? = null
    internal var accountPoll: Job? = null

    /** Cloud computers this phone is pairing with now, and when it last tried. */
    internal val cloudPairing = mutableSetOf<String>()
    internal val cloudPairAttempts = mutableMapOf<String, Instant>()

    override val isLive: Boolean get() = true

    /** Cloud sandboxes' calls (`LiveBackendSandbox.kt`). */
    override val sandboxes: SandboxBackend by lazy { LiveSandboxes(this) }

    fun attach(workspace: Workspace) {
        this.workspace = workspace
        workspace.backend = this
        start()
    }

    /**
     * One connection per computer: every paired one, and every computer of
     * the account. A computer that is both keeps one connection, which tries
     * Direct Link first and the account relay after.
     */
    fun start() {
        val devices = accountDevices.associateBy { it.id }
        val paired = store.hosts.associateBy { it.id }
        for (id in connections.keys.toList()) {
            if (id !in paired && id !in devices) {
                connections.remove(id)?.stop()
                saved?.forget(id)
            }
        }
        for (id in orderedHostIds) {
            // A new or forgotten pairing starts over; the account's row only
            // says whether the relay is worth dialing.
            val connection = connections[id]
            if (connection != null && connection.paired?.hostKey.contentEquals(paired[id]?.hostKey)) {
                connection.update(paired[id], devices[id])
            } else {
                connection?.stop()
                // Another machine under the same id.
                val was = connection?.paired?.hostKey
                val now = paired[id]?.hostKey
                if (was != null && now != null && !was.contentEquals(now)) saved?.forget(id)
                connections[id] = HostConnection(id, paired[id], devices[id], this).also { fresh ->
                    saved?.computer(id)?.let(fresh::restore)
                    fresh.start()
                }
            }
        }
        scheduleRebuild()
    }

    /** Paired computers in the order they were paired, then the account's (online first, as the registry lists them). */
    private val orderedHostIds: List<String>
        get() = (store.hosts.map { it.id } + accountDevices.map { it.id }).distinct()

    /** Drop every connection (a debug relaunch into the demo replaces this backend). */
    fun shutdown() {
        accountPoll?.cancel()
        accountPoll = null
        connections.values.forEach { it.stop() }
        connections.clear()
        network?.close()
        network = null
        scope.coroutineContext[Job]?.cancel()
    }

    /**
     * Foregrounding retries at once instead of waiting out the backoff, and has
     * every open link prove that it survived (`mobile-link`'s `wake`).
     */
    fun reconnectNow() {
        appReturned()
        connections.values.forEach { it.reconnectNow() }
    }

    /** A detail page can join a read already started by the connection. */
    internal suspend fun refreshAccess(hostId: String) {
        connections[hostId]?.refreshAccess()?.join()
    }

    /**
     * Wi-Fi to mobile data, another Wi-Fi, a VPN: what was dialed before may
     * lead nowhere now, and what didn't answer before may.
     */
    fun networkDidChange() {
        networkChanged()
        connections.values.forEach { it.reconnectNow() }
        if (appInForeground()) scope.launch { refreshAccount() }
    }

    /** Reports network changes ([networkDidChange]) until [shutdown]. */
    var network: NetworkWatch? = null

    // Pairing

    suspend fun pair(offer: String): PairedHost {
        // MB-1: refuse before asking the computer, from what the link says it is…
        runCatching { parseOffer(offer) }.getOrNull()?.let { refuseShadowing(it.deviceId, it.hostKey) }
        // …and again from what it said in the handshake.
        return add(pairWithOffer(offer, identity.privateKey(), device))
    }

    suspend fun pair(code: String, address: String): PairedHost = add(pairWithCode(code, address, identity.privateKey(), device))

    /**
     * MB-1 (the desktop's D-02): a computer may not take an id this phone
     * already knows with another key, paired here or listed in the account.
     * Otherwise a rogue host that names itself after "Work MacBook" would
     * replace that pairing and get everything meant for it.
     */
    internal suspend fun refuseShadowing(hostId: String, hostKey: ByteArray) {
        // Signed in: the directory must be read, or the phone can't tell (F1-14).
        val listed = account?.let { account ->
            val read = withTimeoutOrNull(5_000) { runCatching { account.listedKey(hostId) } }
            if (read == null || read.isFailure) throw LiveException(pairingDirectoryUnreadable())
            read.getOrNull()
        }
        val paired = store.hosts.map { KnownHostKey(it.id, it.hostKey) }
        pairingConflict(hostId, hostKey, paired, listed)?.let { throw LiveException(it) }
    }

    private suspend fun add(record: PairedHostRecord): PairedHost {
        refuseShadowing(record.hostId, record.hostKey)
        val host = PairedHost(
            record.hostId, record.name, record.hostKey, record.fingerprint, record.addresses, record.scopes, Instant.now(),
        )
        store.upsert(host)
        connections.remove(host.id)?.stop()
        start()
        return host
    }

    /** Delete the pairing. A computer of the account stays listed, now reached through the account. */
    fun forget(hostId: String) {
        store.remove(hostId)
        start()
    }

    // Store sync

    /** Coalesce stream bursts into one store update per main-loop turn. */
    fun scheduleRebuild() {
        if (rebuildScheduled) return
        rebuildScheduled = true
        scope.launch(Dispatchers.Main) {
            rebuildScheduled = false
            rebuild()
        }
    }

    internal fun rebuild() {
        val workspace = workspace ?: return
        // A session opened before its host's chats arrived (launch, deep link).
        workspace.openThreadId?.let { open ->
            val connection = connectionForThread(open)
            if (connection != null && !connection.isWatchingTranscript(open)) connection.watchTranscript(open, WatchReason.Open)
        }
        val ordered = orderedHostIds.mapNotNull { connections[it] }
        // Guarded writes: `threads` and `transcripts` run work on each set
        // (the Hive's answers, notifications), and a stream frame changes one
        // chat, whose rows alone are mapped again ([HostConnection.mappedTranscript]).
        val hosts = ordered.map { it.host }
        if (hosts != workspace.hosts) workspace.hosts = hosts
        // A session on a Cloud computer can come twice: from the Cloud
        // computer itself and from a computer that relays it. Its own wins.
        val threads = mutableListOf<ThreadSummary>()
        val at = mutableMapOf<String, Int>()
        for (thread in ordered.flatMap { it.threads }) {
            val index = at[thread.id]
            if (index == null) {
                at[thread.id] = threads.size
                threads += thread
            } else if (threads[index].computerId != null && thread.computerId == null) {
                threads[index] = thread
            }
        }
        // Rows the phone created but the host hasn't echoed yet.
        for (connection in ordered) {
            for ((id, placeholder) in connection.placeholders) {
                if (id !in at) {
                    at[id] = threads.size
                    threads += placeholder
                }
            }
        }
        // Keep the phone's own model/access picks until it sends with them.
        val withOverrides = threads.map { thread ->
            val override = connections[thread.hostId]?.overrides?.get(thread.id)
            if (override != null) thread.copy(model = override.first, access = override.second) else thread
        }
        if (withOverrides != workspace.threads) workspace.threads = withOverrides
        // Each computer's Hive (the account's, or its own registry's when only
        // paired): one list, a session's later row winning.
        val hive = mergeHiveBugs(ordered.map { it.hive })
        if (hive != workspace.hive) workspace.hive = hive
        // Sandbox records are the account's (or a computer's own registry's when
        // only paired): the newest write of each session's wins.
        val sandboxes = mutableMapOf<String, dev.halterio.android.link.ffi.SandboxRecord>()
        for (record in ordered.flatMap { it.sandboxRows }) {
            if ((sandboxes[record.sessionId]?.updatedAt ?: Long.MIN_VALUE) < record.updatedAt) sandboxes[record.sessionId] = record
        }
        if (sandboxes != workspace.sandbox.records) workspace.sandbox = workspace.sandbox.copy(records = sandboxes)
        // Snoozes are the account's: each session's as the computer its calls
        // go to sees it, which is where the phone's own writes land.
        val snoozes = mutableMapOf<String, Long>()
        for (thread in withOverrides) {
            connectionForThread(thread.id)?.snoozes?.get(thread.id)?.let { snoozes[thread.id] = it }
        }
        workspace.snoozes = snoozes
        val transcripts = workspace.transcripts.toMutableMap()
        val hostErrors = workspace.hostErrors.toMutableMap()
        for (connection in ordered) {
            for (chatId in connection.transcripts.keys) {
                // Cached rows are the same list each time, so `!=` is cheap.
                val rows = connection.mappedTranscript(chatId) ?: continue
                if (transcripts[chatId] != rows) transcripts[chatId] = rows
            }
            val error = connection.error
            if (error != null) hostErrors[connection.id] = error else hostErrors.remove(connection.id)
        }
        if (transcripts != workspace.transcripts) workspace.transcripts = transcripts
        if (hostErrors != workspace.hostErrors) workspace.hostErrors = hostErrors
        val cloudStates = ordered.associate { it.id to it.cloud }
        if (cloudStates != workspace.cloudStates) workspace.cloudStates = cloudStates
        if (accountCloud != workspace.accountCloud) workspace.accountCloud = accountCloud
        if (device.name != workspace.phoneName) workspace.phoneName = device.name
        // Drop queued follow-ups the host has turned into user messages.
        val queued = drainQueued(workspace.queued, transcripts)
        if (queued != workspace.queued) workspace.queued = queued
        var catalog = if (ordered.isEmpty()) AgentCatalog.Empty else AgentCatalog(state = AgentCatalog.State.Loading)
        for (connection in ordered) catalog = if (catalog.agents.isEmpty() && catalog.state !is AgentCatalog.State.Loaded) connection.catalog else catalog + connection.catalog
        if (catalog != workspace.catalog) workspace.catalog = catalog
        val catalogs = ordered.associate { it.id to it.catalog }
        if (catalogs != workspace.catalogs) workspace.catalogs = catalogs
        val pullRequests = ordered.flatMap { it.pullRequestListings }
        if (pullRequests != workspace.pullRequests) workspace.pullRequests = pullRequests
    }

    /** The connection a session's calls go to: the computer it runs on when the phone reaches that one itself, else one that relays it. */
    internal fun connectionForThread(id: String): HostConnection? {
        val holders = connections.values.filter { it.chats.containsKey(id) || it.placeholders.containsKey(id) }
        return holders.firstOrNull { it.chats[id]?.deviceId == it.id } ?: holders.firstOrNull()
    }

    /**
     * The connection a Hive row switch (`setHivePaused`) goes to: the other
     * way round from [connectionForThread]. A computer that relays the bug's
     * session keeps the account's `hive:` row, and its engine tells the bug's
     * host first (docs/design/hive.md §2); the host itself only when nothing
     * else lists the session. The choice is mobile-link's `hiveRowHolder`.
     */
    private fun connectionForHiveRow(id: String): HostConnection? {
        val holders = connections.values.filter { it.chats.containsKey(id) || it.placeholders.containsKey(id) }.sortedBy { it.id }
        val pick = hiveRowHolder(holders.map { HiveHolder(it.id, it.chats[id]?.deviceId, it.state.isOnline) }) ?: return null
        return holders.firstOrNull { it.id == pick }
    }

    // Actions

    override fun sent(text: String, threadId: String, steer: Boolean, workspace: Workspace) {
        val connection = connectionForThread(threadId) ?: return
        val thread = workspace.thread(threadId)
        scope.launch { connection.send(text, threadId, steer, thread) }
    }

    override suspend fun sendFiles(
        text: String, threadId: String, files: List<DraftAttachment>, queue: Boolean, workspace: Workspace, progress: (Float) -> Unit,
    ): String {
        val connection = connectionForThread(threadId) ?: throw WorkspaceException("This session’s computer isn’t connected.")
        return connection.sendFiles(text, threadId, files, workspace.thread(threadId), progress)
    }

    override fun loadModels(hostId: String, agent: String, workspace: Workspace) {
        val connection = connections[hostId] ?: return
        scope.launch { connection.loadModels(agent) }
    }

    override fun queueBlocked(threadId: String, workspace: Workspace): String? = connectionForThread(threadId)?.queueBlocked(threadId)

    override suspend fun attachmentBytes(threadId: String, path: String, workspace: Workspace): ByteArray? =
        connectionForThread(threadId)?.readAttachment(path, threadId)

    override suspend fun slashCommands(place: SlashPlace, workspace: Workspace): List<SlashRow> {
        val connection = place.chatId?.let { connectionForThread(it) } ?: connections[place.hostId] ?: return emptyList()
        return connection.slashCommands(place)
    }

    override fun respond(
        threadId: String, decision: Workspace.Decision, requestId: String, workspace: Workspace, complete: (Boolean) -> Unit,
    ): Job = scope.launch(start = CoroutineStart.UNDISPATCHED) {
        var accepted = false
        try {
            accepted = connectionForThread(threadId)?.respond(threadId, decision, requestId) == true
        } finally {
            complete(accepted)
        }
    }

    override fun configured(threadId: String, model: ModelChoice, access: AccessMode, workspace: Workspace) {
        connectionForThread(threadId)?.overrides?.set(threadId, model to access)
    }

    override fun stopped(threadId: String, workspace: Workspace) {
        val connection = connectionForThread(threadId) ?: return
        scope.launch { connection.command(threadId, mapOf("kind" to "interrupt")) }
    }

    override fun opened(threadId: String, workspace: Workspace) {
        connectionForThread(threadId)?.watchTranscript(threadId, WatchReason.Open)
    }

    override fun closed(threadId: String, workspace: Workspace) {
        connectionForThread(threadId)?.unwatchTranscript(threadId, WatchReason.Open)
    }

    override fun markedSeen(threadId: String, workspace: Workspace) {
        val connection = connectionForThread(threadId) ?: return
        scope.launch { runCatching { connection.call("Mutate", "op" to "markChatSeen", "chatId" to threadId) } }
    }

    override fun archived(threadId: String, archived: Boolean, workspace: Workspace) {
        val connection = connectionForThread(threadId) ?: return
        scope.launch {
            runCatching { connection.call("Mutate", "op" to "setChatArchived", "chatId" to threadId, "archived" to archived) }
        }
    }

    override fun snoozed(threadId: String, untilMs: Long?, workspace: Workspace) {
        val connection = connectionForThread(threadId) ?: return
        // Shown at once; the host's next preferences item confirms it.
        val previous = connection.snoozes[threadId]
        connection.setSnooze(threadId, untilMs)
        scope.launch {
            try {
                connection.call("Mutate", "op" to "setChatSnooze", "chatId" to threadId, "until" to untilMs)
            } catch (error: Exception) {
                if (error is kotlinx.coroutines.CancellationException) throw error
                // Like a failed settle, the row goes back to where it was.
                if (connection.snoozes[threadId] == untilMs) connection.setSnooze(threadId, previous)
            }
        }
    }

    override suspend fun checkoutDiff(threadId: String, workspace: Workspace): List<DiffFile> {
        val connection = connectionForThread(threadId) ?: return emptyList()
        val cwd = connection.chats[threadId]?.cwd ?: return emptyList()
        val reply = connection.call("GetCheckoutDiff", "cwd" to cwd, "chatId" to threadId)
        val diff = WireCheckoutDiff.decode(parseJson(reply) as? JsonObject ?: JsonObject(emptyMap()))
        return LiveMapping.diffFiles(diff.patch, diff.files)
    }

    override fun createThread(
        hostId: String, project: Project?, branch: String, newWorktree: Boolean,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging?,
    ): String {
        val connection = connections[hostId] ?: return ""
        val id = UUID.randomUUID().toString().lowercase()
        connection.placeholders[id] = ThreadSummary(
            id = id, hostId = hostId, project = project ?: Project.None, title = Workspace.title(prompt),
            branch = if (project == null || newWorktree) null else branch, additions = 0, deletions = 0,
            model = model, access = access, indicator = ChatIndicator.Working, activity = "Starting…", updatedAt = Instant.now(),
            // A distro's project: the session runs there (W7c).
            computerId = project?.computerId, computerName = Workspace.distroPlace(project, connection.host.name),
        )
        scheduleRebuild()
        scope.launch { connection.create(id, project?.id, branch, newWorktree, model, access, prompt, staging) }
        return id
    }

    // Cloud (MC1)

    override suspend fun refreshCloud(hostId: String, workspace: Workspace) {
        connections[hostId]?.refreshCloud()
    }

    override suspend fun cloudComputer(action: CloudAction, computerId: String, hostId: String, workspace: Workspace) {
        val connection = connections[hostId] ?: throw WorkspaceException.notFound
        connection.call(if (action == CloudAction.Start) "CloudComputerStart" else "CloudComputerStop", "id" to computerId)
    }

    override fun createCloudThread(
        hostId: String, project: Project?, branch: String, computerId: String?,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging?,
    ): String {
        val connection = connections[hostId] ?: return ""
        val id = UUID.randomUUID().toString().lowercase()
        val computer = connection.cloud.computers.firstOrNull { it.deviceId == computerId }
            ?: workspace.defaultCloudComputer(hostId, project)
        connection.placeholders[id] = ThreadSummary(
            id = id, hostId = hostId, project = project ?: Project.None, title = Workspace.title(prompt),
            branch = null, additions = 0, deletions = 0, model = model, access = access, indicator = ChatIndicator.Working,
            activity = computer?.let { if (it.status.running) "Starting…" else cloudWakingText(it.name) } ?: "Starting…",
            updatedAt = Instant.now(), computerId = computer?.deviceId, computerName = computer?.name,
            onCloudComputer = true,
        )
        scheduleRebuild()
        scope.launch { connection.createCloud(id, project?.id, branch, computerId, model, access, prompt, staging = staging) }
        return id
    }

    // GitHub repositories for a Cloud session: the list comes from Halterio
    // itself (`Account.githubRepos`, the edge's `/vault/{org}/github/repos`);
    // paired computers don't answer it to phones.

    override suspend fun githubRepos(workspace: Workspace): GithubRepoListing {
        val account = account ?: throw LiveException("Sign in to Halterio to open your GitHub repositories.")
        return try {
            GithubRepoListing.decode(account.githubRepos(null))
        } catch (error: LinkException) {
            throw LiveException(describe(error))
        }
    }

    // Adding a project from the phone (`LiveBackendProjects.kt`).

    override suspend fun folders(hostId: String, computerId: String?, path: String?, workspace: Workspace): FolderListing =
        listFolders(hostId, computerId, path)

    override suspend fun drives(hostId: String, computerId: String?, workspace: Workspace): List<RemoteDrive> = listDrives(hostId, computerId)

    override suspend fun addProject(hostId: String, computerId: String?, path: String, isRepo: Boolean, workspace: Workspace): String =
        addFolderProject(hostId, computerId, path, isRepo)

    override suspend fun cloneProject(hostId: String, computerId: String?, url: String, parent: String?, workspace: Workspace): String =
        cloneAsProject(hostId, computerId, url, parent)

    override fun createRepoThread(
        hostId: String, repo: GithubRepo, computerId: String?,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging?,
    ): String {
        val connection = connections[hostId] ?: return ""
        val id = UUID.randomUUID().toString().lowercase()
        val project = GithubChoice.placeholderProject(repo)
        // The Cloud computer itself: the phone clones it there.
        if (workspace.host(hostId)?.isCloudComputer == true) {
            connection.placeholders[id] = ThreadSummary(
                id = id, hostId = hostId, project = project, title = Workspace.title(prompt),
                branch = null, additions = 0, deletions = 0, model = model, access = access,
                indicator = ChatIndicator.Working, activity = "Cloning ${repo.fullName}…", updatedAt = Instant.now(),
            )
            scheduleRebuild()
            scope.launch { connection.createFromGithub(id, repo, model, access, prompt, staging) }
            return id
        }
        // A computer that places it on a Cloud computer: it clones it there.
        val computer = connection.cloud.computers.firstOrNull { it.deviceId == computerId }
            ?: workspace.defaultCloudComputer(hostId, null)
        connection.placeholders[id] = ThreadSummary(
            id = id, hostId = hostId, project = project, title = Workspace.title(prompt),
            branch = null, additions = 0, deletions = 0, model = model, access = access, indicator = ChatIndicator.Working,
            activity = computer?.let { if (it.status.running) "Cloning ${repo.fullName}…" else cloudWakingText(it.name) } ?: "Cloning ${repo.fullName}…",
            updatedAt = Instant.now(), computerId = computer?.deviceId, computerName = computer?.name,
            onCloudComputer = true,
        )
        scheduleRebuild()
        scope.launch { connection.createCloud(id, null, repo.defaultBranch, computerId, model, access, prompt, githubRepo = repo.fullName, staging = staging) }
        return id
    }

    override suspend fun changeRequest(url: String, hostId: String, refresh: Boolean, workspace: Workspace): ChangeRequestDetail {
        val connection = connections[hostId] ?: throw WorkspaceException.notFound
        val reply = connection.call("GetChangeRequest", "url" to url, "refresh" to refresh)
        return ChangeRequestDetail.decode(parseJson(reply) as? JsonObject ?: throw WorkspaceException.notFound)
    }

    override suspend fun postComment(url: String, body: String, hostId: String, workspace: Workspace): ChangeRequestComment {
        val connection = connections[hostId] ?: throw WorkspaceException.notFound
        val reply = connection.call("PostChangeRequestComment", "url" to url, "body" to body)
        return ChangeRequestComment.decode(parseJson(reply) as? JsonObject ?: JsonObject(emptyMap()))
    }

    // The Hive: `HiveFiles` is answered by the bug's host; a computer that only relays the session sends it on.

    override suspend fun hiveHome(threadId: String, workspace: Workspace): HiveHome {
        val connection = connectionForThread(threadId) ?: throw WorkspaceException.notFound
        return parseHiveHome(connection.call("HiveFiles", "chatId" to threadId))
    }

    override suspend fun hiveFile(threadId: String, name: String, workspace: Workspace): HiveFileContent {
        val connection = connectionForThread(threadId) ?: throw WorkspaceException.notFound
        return parseHiveFile(connection.call("HiveFiles", "chatId" to threadId, "file" to name))
    }

    /**
     * `Mutate setHivePaused` (H11), to the computer that keeps the account's
     * row ([connectionForHiveRow]). Its engine tells the bug's own host first
     * and fails when it can't, so nothing changes here until the row does.
     */
    override suspend fun hivePaused(threadId: String, paused: Boolean, workspace: Workspace) {
        val connection = connectionForHiveRow(threadId) ?: throw WorkspaceException.notFound
        connection.call("Mutate", "op" to "setHivePaused", "chatId" to threadId, "paused" to paused)
    }

    /** An answer tapped under a "Needs you" line (H10): queued for the bug like any message of the person's, held while a turn runs. The reply (`{"id": <queue row>}`) says which message it becomes. */
    override suspend fun hiveAnswered(text: String, threadId: String, workspace: Workspace): String {
        val connection = connectionForThread(threadId) ?: throw WorkspaceException.notFound
        return connection.call("QueueMessage", "chatId" to threadId, "text" to text, "holdForTurnEnd" to true)
    }

    /** The bug's computer's automations (`ListAutomations`, H8), asked of the computer the bug runs on when the phone reaches it through another one. */
    override suspend fun hiveTimers(threadId: String, workspace: Workspace): String {
        val connection = connectionForThread(threadId) ?: throw WorkspaceException.notFound
        return connection.call("ListAutomations", "targetDeviceId" to connection.target(threadId))
    }

    /** `SetAutomationEnabled` (the `admin` scope), waking the bug's Cloud computer when it sleeps, as the desktop does. */
    override suspend fun hiveTimer(automationId: String, enabled: Boolean, threadId: String, workspace: Workspace) {
        val connection = connectionForThread(threadId) ?: throw WorkspaceException.notFound
        val target = connection.target(threadId)
        val wake = if (target != null && workspace.thread(threadId)?.onCloudComputer == true) true else null
        connection.call(
            "SetAutomationEnabled", "id" to automationId, "enabled" to enabled, "targetDeviceId" to target, "wakeCloudComputer" to wake,
        )
    }

    // The signed-in account's Cloud computers, through Halterio (MC2)

    override suspend fun refreshAccount(workspace: Workspace) = refreshAccount()

    override suspend fun accountCloudComputer(action: CloudAction, computerId: String, workspace: Workspace) {
        val account = account ?: throw WorkspaceException.notFound
        try {
            if (action == CloudAction.Start) account.startCloudComputer(computerId) else account.stopCloudComputer(computerId)
        } catch (error: LinkException) {
            throw LiveException(describe(error))
        }
    }

    override suspend fun addCloudComputer(machine: String?, workspace: Workspace) {
        val account = account ?: throw WorkspaceException.notFound
        try {
            account.addCloudComputer(machine)
        } catch (error: LinkException) {
            throw LiveException(describe(error))
        }
    }

    override suspend fun setCloudUse(was: CloudAgentUse, setting: CloudUseSetting, value: UInt?, workspace: Workspace): CloudAgentUse {
        val asked = account
        val now = withAccount { it.setCloudUse(was, setting, value) }
        if (account !== asked) throw LiveException("You were signed out of Halterio.")
        accountCloud = accountCloud?.saved(now)
        return now
    }

    // Cloud providers

    override suspend fun connectCloudProvider(provider: String, key: String, workspace: Workspace): AccountProviders =
        withAccount { it.connectCloudProvider(provider, key) }

    override suspend fun startCloudProviderSignIn(provider: String, workspace: Workspace): CloudProviderSignIn =
        withAccount { it.startCloudProviderSignIn(provider) }

    override suspend fun cloudProviderSignInStep(signIn: CloudProviderSignIn, workspace: Workspace): CloudProviderSignInStep =
        account?.cloudProviderSignInStep(signIn) ?: CloudProviderSignInStep.Failed("You were signed out of Halterio.")

    override suspend fun setCloudMachinePlace(what: CloudMachineUse, connectionId: String, workspace: Workspace): AccountProviders =
        withAccount { it.setCloudMachinePlace(what, connectionId) }

    override suspend fun disconnectCloudProvider(connection: CloudConnection, forget: Boolean, workspace: Workspace): CloudDisconnect =
        withAccount { it.disconnectCloudProvider(connection.provider, connection.name, forget) }

    private suspend fun <T> withAccount(call: suspend (Account) -> T): T {
        val account = account ?: throw LiveException("You were signed out of Halterio.")
        try {
            return call(account)
        } catch (error: LinkException) {
            throw LiveException(describe(error))
        }
    }

    // Agent sign-in on a computer

    override suspend fun agentAccounts(hostId: String, workspace: Workspace): List<AgentAccountRow> {
        val connection = connections[hostId] ?: throw WorkspaceException.notFound
        val reply = parseJson(connection.call("ListAgentAccounts")) as? JsonObject ?: JsonObject(emptyMap())
        return WireAgentAccounts.decode(reply).accounts.map { it.model }
    }

    override suspend fun startAgentLogin(hostId: String, harness: Harness, workspace: Workspace): AgentLogin {
        val connection = connections[hostId] ?: throw WorkspaceException.notFound
        val login = (parseJson(connection.call("StartAgentLogin", "harness" to harness.wireId)) as? JsonObject)
            ?.let(WireAgentLogin::decode) ?: throw LiveException("The computer answered oddly.")
        return AgentLogin(login.loginId, login.page, login.userCode)
    }

    override suspend fun completeAgentLogin(hostId: String, loginId: String, code: String, workspace: Workspace) {
        val connection = connections[hostId] ?: throw WorkspaceException.notFound
        connection.call("CompleteAgentLogin", "loginId" to loginId, "code" to code)
    }

    override suspend fun agentLoginFinished(hostId: String, loginId: String, workspace: Workspace): Boolean {
        val connection = connections[hostId] ?: throw WorkspaceException.notFound
        val poll = WireAgentLoginPoll.decode(
            parseJson(connection.call("PollAgentLogin", "loginId" to loginId)) as? JsonObject ?: JsonObject(emptyMap()),
        )
        return when (poll.status) {
            "done" -> true
            "error" -> throw LiveException(poll.message ?: "The sign-in didn’t finish. Try again.")
            else -> false
        }
    }

    override suspend fun cancelAgentLogin(hostId: String, loginId: String, workspace: Workspace) {
        try {
            connections[hostId]?.call("CancelAgentLogin", "loginId" to loginId)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (ignored: Exception) {
            // The sign-in ends on the computer by itself.
        }
    }
}

enum class WatchReason { Open, Pending }

/**
 * One computer: a connect loop with backoff, the host's watch streams, and
 * the derived screen models. It is reached over Direct Link when the phone
 * paired with it, over the account relay when it is one of the signed-in
 * account's computers, and over whichever answers when it is both. Main thread.
 */
class HostConnection(
    /** The computer's engine device id. */
    val id: String,
    paired: PairedHost?,
    device: AccountDevice?,
    private val backend: LiveBackend,
) {
    /** The Direct Link pairing, when there is one. */
    var paired: PairedHost? = paired
        private set

    /** The account's row for it, when it is one of the account's computers. */
    var device: AccountDevice? = device
        private set

    /** The computer took this phone's pairing away: don't dial it again. */
    private var pairingRevoked = false

    /** The account's way to this computer, while it has one; a dial under way takes it up. */
    private val route by lazy { AccountRoute() }

    private val scope get() = backend.scope
    var link: Link? = null
        private set

    /** [link] goes through the account relay, not Direct Link. */
    private var viaRelay = false
    private var reportedScopes: List<Scope>? = null
    private var accessRead: Job? = null
    var state: LinkState = LinkState.Connecting
        private set
    var error: String? = null
        private set
    private var lastSeen: Instant? = null
    private var runJob: Job? = null
    private val wake = Channel<Unit>(Channel.CONFLATED)

    // Host data, as the watches last sent it.
    private var deviceName: String? = null
    private var platform = "macos"
    internal var spaces = mapOf<String, WireSpace>()
        private set

    /** Every chat the host listed; [chats] keeps the host's own and those of the devices it relays for this phone (its Cloud computers, MC1). */
    private var allChats = mapOf<String, WireChat>()
    var chats = mapOf<String, WireChat>()
        private set

    /** Devices the host relays for this phone, by id. */
    private var relayed = mapOf<String, WireDevice>()
    /** Every device the host said it relays, Cloud computers included. */
    private var allRelayed = listOf<WireDevice>()

    /** Relayed devices whose diff stats are watched on this link. */
    private val relayedStats = mutableSetOf<String>()

    /** Relayed Cloud computers whose agents are in [catalog]. */
    private val relayedCatalogs = mutableSetOf<String>()

    /** Whether loadCatalog has run on this link: relayed devices' agents are added after it, never before (it replaces the catalog). */
    private var hostCatalogLoaded = false

    /** The account's Cloud computers through this computer (MC1). */
    var cloud = CloudState()
        private set
    private var cloudPoll: Job? = null

    /** Sends in flight to a Cloud computer that was asleep: chat → its name. */
    private val waking = mutableMapOf<String, String>()
    private var sessions = mapOf<String, WireSession>()
    private var diffStats = mapOf<String, WireDiffStat>()

    /** Diff stats of relayed devices' checkouts, kept apart so the host's own snapshots don't drop them. */
    private val relayedDiffStats = mutableMapOf<String, WireDiffStat>()
    private val changeRequests = mutableMapOf<String, WireCheckoutChangeRequest.Summary?>()
    private val subscriptions = mutableListOf<Subscription>()

    /** The Hive's bugs as this computer last published them. */
    var hive: List<HiveMember> = emptyList()
        private set

    /** Sessions' sandbox records as this computer last published them (`cloud-sandbox:` rows). */
    var sandboxRows: List<dev.halterio.android.link.ffi.SandboxRecord> = emptyList()
        private set

    /** Snoozed sessions as this computer last published them (`snooze:` rows), with the phone's own writes until the host echoes them. */
    var snoozes: Map<String, Long> = emptyMap()
        private set

    fun setSnooze(chatId: String, untilMs: Long?) {
        snoozes = if (untilMs == null) snoozes - chatId else snoozes + (chatId to untilMs)
        backend.scheduleRebuild()
    }
    private val bridges = mutableListOf<AutoCloseable>()
    /** Its agents and models, and those of the devices it relays (`ListHarnesses`, `ListModels`). */
    var catalog = AgentCatalog(state = AgentCatalog.State.Loading)
        private set

    /** What this computer said it supports (`WatchDevices`, its own row): `message-queue-attachments-v1`, … */
    private var capabilities: List<String>? = null
    private val modelLabels = mutableMapOf<String, String>()

    // Transcripts: watched while open, and while a chat waits on a question.
    val transcripts = mutableMapOf<String, WireTranscript>()

    /** Each transcript's screen rows, mapped once per change of its wire form (its [WireTranscript.revision]). */
    private val mappedTranscripts = mutableMapOf<String, Triple<WireTranscript, Int, List<TranscriptEntry>>>()

    /** The chat's transcript as the session screen draws it, mapped again only after its wire form changed. */
    fun mappedTranscript(chatId: String): List<TranscriptEntry>? {
        val transcript = transcripts[chatId] ?: return null
        mappedTranscripts[chatId]?.let { (wire, revision, rows) ->
            if (wire === transcript && revision == transcript.revision) return rows
        }
        val rows = LiveMapping.transcript(transcript.entries)
        mappedTranscripts[chatId] = Triple(transcript, transcript.revision, rows)
        return rows
    }

    /** The title and preview words of a chat's last message, by its text: both cross into Rust. */
    private val previewWords = mutableMapOf<String, Pair<Boolean, String?>>()

    private fun previewWords(text: String): Pair<Boolean, String?> = previewWords[text] ?: run {
        if (previewWords.size > 512) previewWords.clear()
        Pair(isHiveKickoff(text), handoffPreview(text)).also { previewWords[text] = it }
    }

    private class TranscriptWatch(var subscription: Subscription? = null, val reasons: MutableSet<WatchReason> = mutableSetOf())

    private val transcriptWatches = mutableMapOf<String, TranscriptWatch>()
    private val changeRequestWatches = mutableMapOf<String, Subscription>()

    /** Sessions created here, shown until the host's chat row arrives. */
    val placeholders = mutableMapOf<String, ThreadSummary>()

    /** Model/access picked on the phone for a session, used on its next send. */
    val overrides = mutableMapOf<String, Pair<ModelChoice, AccessMode>>()

    /**
     * The account's row changed (signed in or out, the computer came online
     * or went), or the pairing's saved details did. A different pairing gets
     * a new connection instead ([LiveBackend.start]).
     */
    fun update(paired: PairedHost?, device: AccountDevice?) {
        val cameOnline = device?.online == true && this.device?.online != true
        val leftAccount = device == null && this.device != null
        this.paired = paired
        this.device = device
        updateRoute()
        if (leftAccount && viaRelay) {
            // Signed out: the relay link isn't this phone's to keep.
            stop()
            start()
        } else if (link == null && cameOnline) {
            reconnectNow()
        }
    }

    /** The paired Cloud computer's id (`cc-…`), when this is one. */
    val cloudComputerId: String? get() = paired?.cloudComputerId

    private val fallbackName: String get() = paired?.name ?: device?.name ?: "Computer"

    /** What the phone calls this computer (not a Cloud computer's account name). */
    private val hostName: String get() = deviceName?.takeIf { it.isNotEmpty() } ?: fallbackName

    private val lastKnownSeen: Instant
        get() = lastSeen ?: device?.lastSeenMs?.let(Instant::ofEpochMilli) ?: paired?.pairedAt ?: Instant.EPOCH

    // Lifecycle

    fun start() {
        updateRoute()
        runJob = scope.launch { runLoop() }
    }

    private fun updateRoute() = route.set(backend.account.takeIf { device?.online == true })

    fun stop() {
        runJob?.cancel()
        runJob = null
        teardown()
    }

    fun reconnectNow() {
        wake.trySend(Unit)
    }

    private suspend fun runLoop() {
        var delay = 1_000L
        while (currentCoroutineContext().isActive) {
            // Nothing to dial: a computer of the account that isn't online, a
            // revoked pairing, a Cloud computer that isn't running. Wait
            // until that changes (`update`, `reconnectNow`).
            val reason = idleReason
            if (reason == null) {
                delay = runOnce(delay)
                continue
            }
            error = reason.ifEmpty { null }
            // At launch the account hasn't said yet whether it is online.
            val asking = reason.isEmpty() && device != null && !backend.accountAsked
            state = if (asking) LinkState.Connecting else LinkState.Offline(lastKnownSeen)
            backend.scheduleRebuild()
            sleep(3_600_000L)
        }
    }

    /** Why there is no point dialing now (empty: just offline), or null. */
    private val idleReason: String?
        get() {
            val direct = paired != null && !pairingRevoked
            val relay = device != null && backend.account != null
            cloudComputerId?.let { computer ->
                val state = backend.accountCloud?.computers?.firstOrNull { it.id == computer }?.state
                if (state != null && state != "ready") return ""
            }
            if (direct || (relay && device?.online == true)) return null
            if (paired != null && pairingRevoked && !relay) {
                return "$fallbackName no longer accepts this phone. Pair again from its Settings → Remote access."
            }
            return ""
        }

    private companion object {
        /** A connection that held this long and then ended is dialed again at once: usually the phone slept or the network moved, not the computer. */
        const val HELD_NANOS = 10_000_000_000L
    }

    /** One connection, from dialing to its end. Returns the next retry's delay. */
    private suspend fun runOnce(delay: Long): Long {
        var next = delay
        state = LinkState.Connecting
        backend.scheduleRebuild()
        try {
            val (link, path) = connectAny()
            this.link = link
            viaRelay = path == LinkPath.Relay
            error = null
            state = LinkState.Connected(path, link.roundTripMs().toInt())
            val connected = System.nanoTime()
            lastSeen = Instant.now()
            next = 1_000L
            refreshAccess()
            bootstrap(link)
            backend.scheduleRebuild()
            val reason = link.closed()
            // `stale`: it didn't survive the phone's sleep or a network change.
            if (reason == "stale" || System.nanoTime() - connected > HELD_NANOS) {
                teardown()
                return next
            }
            error = if (reason == "closed") null else reason
        } catch (cancelled: CancellationException) {
            // Stopped meanwhile: a later run owns the connection's state.
            throw cancelled
        } catch (failure: LinkException) {
            error = describe(failure)
        } catch (failure: Exception) {
            error = failure.message ?: failure.toString()
        }
        teardown()
        state = LinkState.Offline(lastKnownSeen)
        backend.scheduleRebuild()
        if (idleReason != null) return next
        sleep(next)
        return minOf(next * 2, 30_000L)
    }

    /** Wait `milliseconds`, or less when [reconnectNow] asks. An ask from before the wait doesn't count. */
    private suspend fun sleep(milliseconds: Long) {
        wake.tryReceive()
        withTimeoutOrNull(milliseconds) { wake.receive() }
    }

    /**
     * The fastest way that works ([connectComputer]): Direct Link where the
     * phone paired with it, each address most recently successful first; for
     * one of the account's computers also where the account lists it, and the
     * account relay a moment later.
     */
    private suspend fun connectAny(): Pair<Link, LinkPath> {
        val account = backend.account
        val route = paired?.takeIf { !pairingRevoked }?.let { PairedRoute(it.addresses, it.hostKey) }
        val link = try {
            connectComputer(id, backend.identity.privateKey(), route, account, this.route)
        } catch (error: LinkException.Revoked) {
            pairingRevoked = true
            throw error
        } finally {
            // WB-1: keep what it learned, even from a refused dial.
            account?.let { backend.store.addDlPins(it.dlPins()) }
        }
        if (link.pairingRefused()) pairingRevoked = true
        if (link.isRelay()) return link to LinkPath.Relay
        val address = link.address()
        if (paired?.addresses?.contains(address) == true) backend.store.promote(address, id)
        return link to LiveMapping.linkPath(address)
    }

    private fun teardown() {
        accessRead?.cancel()
        accessRead = null
        reportedScopes = null
        backend.workspace?.let { it.projectAccess = it.projectAccess - id }
        cloud = cloud.copy(access = CloudAccess.Unknown)
        cloudPoll?.cancel()
        cloudPoll = null
        relayedStats.clear()
        relayedCatalogs.clear()
        hostCatalogLoaded = false
        subscriptions.forEach { it.cancel(); it.close() }
        subscriptions.clear()
        bridges.forEach { it.close() }
        bridges.clear()
        for (watch in transcriptWatches.values) {
            watch.subscription?.let { it.cancel(); it.close() }
            watch.subscription = null
        }
        changeRequestWatches.values.forEach { it.cancel(); it.close() }
        changeRequestWatches.clear()
        // End it even if a call still holds the object (as iOS must).
        link?.disconnect()
        link?.close()
        link = null
        viaRelay = false
    }

    // Streams

    private fun applyDevices(items: kotlinx.serialization.json.JsonElement) {
        val devices = items.objects.mapNotNull(WireDevice::decode)
        devices.firstOrNull { it.id == id }?.let {
            deviceName = it.name
            platform = it.platform
            capabilities = it.capabilities
        }
        allRelayed = devices.filter { it.isRelayed }
        refilterRelayed()
    }

    private fun applySpaces(items: kotlinx.serialization.json.JsonElement) {
        spaces = items.objects.mapNotNull(WireSpace::decode).associateBy { it.id }
    }

    private fun applyChats(items: kotlinx.serialization.json.JsonElement) {
        allChats = items.objects.mapNotNull(WireChat::decode).associateBy { it.id }
        refilterChats()
    }

    private fun applyPreferences(json: String) {
        hive = hiveBugs(json)
        sandboxRows = dev.halterio.android.link.ffi.sandboxRecords(json)
        snoozes = sidebarSnoozes(json).groupBy { it.sessionId }.mapValues { (_, rows) -> rows.maxOf { it.untilMs } }
    }

    /** The sessions are the last launch's ([restore]): what runs or waits isn't known until the computer has sent these. */
    private val savedUntil = mutableSetOf<String>()

    /** Show what the last launch knew until the computer answers (`mobile-link`'s `saved`). */
    fun restore(last: SavedComputer) {
        runCatching {
            applyDevices(parseJson(last.devices))
            applySpaces(parseJson(last.spaces))
            applyChats(parseJson(last.chats))
            applyPreferences(last.preferences)
        }
        savedUntil += listOf("WatchChats", "WatchSessions")
    }

    /** For the next launch. Not from a connection that was replaced or forgotten meanwhile. */
    private fun keep(stream: SavedStream, json: String) {
        if (backend.connections[id] === this) backend.saved?.keep(id, stream, json)
    }

    private suspend fun bootstrap(link: Link) {
        watch(link, "WatchDevices", SavedStream.DEVICES, ::applyDevices)
        watch(link, "WatchSpaces", SavedStream.SPACES, ::applySpaces)
        watch(link, "WatchChats", SavedStream.CHATS, ::applyChats)
        watch(link, "WatchSessions") { items ->
            sessions = items.objects.mapNotNull(WireSession::decode).associateBy { it.chatId }
            followPendingQuestions()
        }
        watch(link, "WatchCheckoutDiffStats") { items ->
            diffStats = items.objects.mapNotNull(WireDiffStat::decode).associateBy { it.checkoutId }
        }
        // The Hive (H5): the bugs are rows of the sidebar preferences.
        val preferences = StreamBridge(scope) { json ->
            applyPreferences(json)
            keep(SavedStream.PREFERENCES, json)
            backend.scheduleRebuild()
        }
        try {
            subscriptions += link.subscribe("WatchSidebarPreferences", "{}", preferences)
            bridges += preferences
        } catch (error: LinkException) {
            preferences.close()
        }
        loadCatalog(link)
        // The distros' agents join only now: loadCatalog replaces the whole
        // catalog, so an earlier distro load would be lost (W7c).
        hostCatalogLoaded = true
        loadDistroCatalogs(link)
        transcriptWatches.keys.toList().forEach { startTranscript(it) }
        refreshCloud()
        pollCloud()
    }

    /**
     * Cloud is the account's: a phone that only paired sees a computer's own
     * sessions and its WSL distros', never its Cloud computers'.
     */
    private val usesCloud: Boolean get() = backend.account != null

    private fun refilterRelayed() {
        relayed = allRelayed.filter { usesCloud || !it.isCloudComputer }.associateBy { it.id }
        refilterChats()
        watchRelayedStats()
        val link = link
        if (hostCatalogLoaded && link != null && distros.any { it.id !in relayedCatalogs }) scope.launch { loadDistroCatalogs(link) }
    }

    /** The WSL distros this computer relays (W7c), by name: not its Cloud computers, which have their own flow. */
    private val distros: List<RelayedDevice>
        get() = relayedDistros(id, relayed.values.map { RelayedDevice(it.id, it.name, it.capabilities) })

    /** A distro's agents and models join the catalog, as a Cloud computer's do, for New session's model menu. */
    private suspend fun loadDistroCatalogs(link: Link) {
        for (distro in distros) {
            if (!relayedCatalogs.add(distro.id)) continue
            loadRelayedCatalog(link, distro.id)
        }
        backend.scheduleRebuild()
    }

    /** Signed in to Halterio or out of it: Cloud comes or goes. */
    fun accountChanged() {
        refilterRelayed()
        if (usesCloud) {
            if (link == null) return
            scope.launch {
                refreshCloud()
                pollCloud()
            }
        } else {
            cloudPoll?.cancel()
            cloudPoll = null
            cloud = CloudState()
            waking.clear()
            backend.scheduleRebuild()
        }
    }

    /** The host's own chats and its relayed devices' (MC1). */
    private fun refilterChats() {
        chats = allChats.filterValues { it.deviceId == id || it.deviceId in relayed }
        placeholders.keys.retainAll { it !in chats }
        syncChangeRequestWatches()
    }

    /** Diff stats are made on the device that holds the checkout: watch a relayed device's through the host. */
    private fun watchRelayedStats() {
        val link = link ?: return
        for (device in relayed.keys) {
            if (!relayedStats.add(device)) continue
            val bridge = StreamBridge(scope) { json ->
                val stats = runCatching { parseJson(json) }.getOrNull()?.objects?.mapNotNull(WireDiffStat::decode) ?: return@StreamBridge
                for (stat in stats) relayedDiffStats[stat.checkoutId] = stat
                backend.scheduleRebuild()
            }
            scope.launch {
                val subscription = try {
                    link.subscribe("WatchCheckoutDiffStats", Wire.json("targetDeviceId" to device), bridge)
                } catch (error: Exception) {
                    bridge.close()
                    // Tried again with the next device list.
                    if (this@HostConnection.link === link) relayedStats.remove(device)
                    return@launch
                }
                if (this@HostConnection.link === link) {
                    subscriptions += subscription
                    bridges += bridge
                } else {
                    subscription.cancel()
                    subscription.close()
                    bridge.close()
                }
            }
        }
    }

    // Cloud (MC1)

    /** Ask the host for the account's Cloud computers; how it answers says whether this phone may use Cloud through it. */
    suspend fun refreshCloud() {
        val link = link ?: return
        // Cloud belongs to the signed-in account, and a Cloud computer has
        // no Cloud of its own to offer.
        if (!usesCloud || cloudComputerId != null) return
        val answer = try {
            val list = WireCloudComputers.decode(parseJson(link.call("CloudComputers", "{}")) as? JsonObject ?: JsonObject(emptyMap()))
            val computers = list.computers.map { it.model }.filter { it.state != "deleting" }
            CloudState(
                access = when {
                    !list.available -> CloudAccess.Unavailable(CloudUnavailable.NOT_SIGNED_IN)
                    computers.isEmpty() -> CloudAccess.Unavailable(CloudUnavailable.NO_CLOUD_COMPUTER)
                    else -> CloudAccess.Available
                },
                computers = computers,
            )
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (refused: LinkException.Rpc) {
            cloud.refused(cloudRefusal(refused.reason))
        } catch (failure: Exception) {
            CloudState()
        }
        if (this.link !== link || !usesCloud) return
        cloud = answer
        loadCloudCatalogs(link)
        backend.scheduleRebuild()
    }

    /**
     * Refresh every few seconds while a Cloud computer is busy or a session waits on one, else now and then.
     * Each refresh is a request from the computer to the edge, so none while the app is in the background, and
     * none once the computer's answer can't change on this link: without `cloud`, or on an older Halterio (a
     * grant or an update closes the link, and the reconnect asks again).
     */
    private fun pollCloud() {
        cloudPoll?.cancel()
        if (!usesCloud || cloudComputerId != null || cloud.access.isFinalRefusal) return
        cloudPoll = scope.launch {
            while (isActive) {
                val busy = cloud.computers.any { it.status.busy } || waking.isNotEmpty()
                delay(if (busy) 3_000L else 30_000L)
                if (!appInForeground()) continue
                refreshCloud()
                if (cloud.access.isFinalRefusal) return@launch
            }
        }
    }

    /** The agents of each running Cloud computer join the catalog, for New session's model menu (the host refuses an agent not signed in there). */
    private suspend fun loadCloudCatalogs(link: Link) {
        for (computer in cloud.computers) {
            val device = computer.deviceId ?: continue
            if (!computer.status.running || !relayedCatalogs.add(device)) continue
            loadRelayedCatalog(link, device)
        }
    }

    /** `ListHarnesses` and `ListModels` on a device the host relays. */
    private suspend fun loadRelayedCatalog(link: Link, device: String) {
        val harnesses = runCatching {
            parseJson(link.call("ListHarnesses", Wire.json("targetDeviceId" to device))).objects.mapNotNull(WireHarness::decode)
        }.getOrNull() ?: return
        for (harness in harnesses) {
            if (!harness.installed || !harness.enabled) continue
            val models = runCatching {
                parseJson(link.call("ListModels", Wire.json("harness" to harness.id, "targetDeviceId" to device))).objects
                    .mapNotNull(AgentCatalog::model)
            }.getOrNull() ?: continue
            // Merged into the catalog as it is now, not a copy from before the
            // calls, so another load finishing meanwhile isn't overwritten.
            catalog = catalog + AgentCatalog(listOf(agentInfo(harness)), mapOf(harness.id to models))
            models.forEach { modelLabels[it.id] = it.label }
        }
    }

    /** Agents whose models were asked for on demand, once per link. */
    private val modelsAsked = mutableSetOf<String>()

    /** One agent's models, for a picker tab that has none (a disabled agent a session still uses). */
    suspend fun loadModels(agent: String) {
        val link = link ?: return
        if (catalog.models(agent).isNotEmpty() || !modelsAsked.add(agent)) return
        val models = runCatching { parseJson(link.call("ListModels", Wire.json("harness" to agent))).objects.mapNotNull(AgentCatalog::model) }
            .getOrNull() ?: run { modelsAsked.remove(agent); return }
        catalog = catalog + AgentCatalog(models = mapOf(agent to models))
        models.forEach { modelLabels[it.id] = it.label }
        backend.scheduleRebuild()
    }

    private fun agentInfo(harness: WireHarness) =
        AgentInfo(harness.id, harness.name, harness.reasoningLevels, harness.enabled, harness.installed, harness.enforcesSandbox)

    /**
     * The device a chat runs on when it isn't this computer (a Cloud computer
     * or a WSL distro it relays): a call about it carries `targetDeviceId`.
     * null for this computer's own.
     */
    fun target(chatId: String): String? = chats[chatId]?.deviceId?.takeIf { it.isNotEmpty() && it != id }

    /** The Cloud computer a chat runs on, when it runs on one. */
    private fun cloudComputerOf(chatId: String): CloudComputer? {
        val device = chats[chatId]?.deviceId ?: placeholders[chatId]?.computerId ?: return null
        if (device == id) return null
        return cloud.computers.firstOrNull { it.deviceId == device }
    }

    /**
     * `createChat {cloud: true}`: the host picks (or takes) the Cloud
     * computer, wakes it, clones and fetches, and answers with the placement;
     * the first run then goes to the computer in that worktree.
     */
    suspend fun createCloud(
        id: String, spaceId: String?, branch: String, computerId: String?,
        model: ModelChoice, access: AccessMode, prompt: String,
        /** A repository no project covers (`owner/name`), which the host clones on the Cloud computer (engine PR #218). */
        githubRepo: String? = null,
        staging: Staging? = null,
    ) {
        val (sandbox, _) = LiveMapping.sandbox(access)
        val config = mapOf(
            "harness" to model.wireHarness, "sandbox" to sandbox, "modelOptions" to model.modelOptions,
            "model" to model.modelId, "reasoning" to model.wireReasoning,
        )
        val wanted = computerId ?: placeholders[id]?.computerId
        cloud.computers.firstOrNull { it.deviceId == wanted }?.takeIf { !it.status.running }?.let { waking[id] = it.name }
        val placement = try {
            val reply = call(
                "Mutate", "op" to "createChat", "chatId" to id, "cloud" to true, "spaceId" to spaceId, "deviceId" to computerId,
                "githubRepo" to (if (spaceId == null) githubRepo else null),
                "config" to config, "branch" to (if (spaceId == null && githubRepo == null) null else branch),
            )
            val parsed = WireCloudPlacement.decode(reply) ?: throw LiveException("The computer answered oddly.")
            // An engine that doesn't know `githubRepo` yet places a session with no project.
            if (spaceId == null && githubRepo != null && parsed.spaceId == null) {
                throw LiveException("Halterio on ${host.name} needs an update to open GitHub repositories on a Cloud computer.")
            }
            parsed
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            waking.remove(id)
            placeholders[id]?.let { placeholders[id] = it.copy(indicator = ChatIndicator.Errored, activity = cloudFailure(failure.message ?: "")) }
            backend.scheduleRebuild()
            staging?.done?.completeExceptionally(LiveException(cloudFailure(failure.message ?: "")))
            return
        }
        waking.remove(id)
        placeholders[id]?.let { placeholder ->
            placeholders[id] = placeholder.copy(
                computerId = placement.deviceId,
                computerName = cloud.computers.firstOrNull { it.deviceId == placement.deviceId }?.name ?: placeholder.computerName,
                activity = "Starting…",
            )
        }
        backend.scheduleRebuild()
        val paths = stage(id, staging, placement.deviceId?.takeIf { it != this.id }) ?: return
        run(id, Attachments.withAttachments(prompt, paths), placeholders[id], placement.worktree, target = placement.deviceId, cwd = placement.cwd ?: "~", attachments = paths)
        staging?.done?.complete(Unit)
    }

    /**
     * A new chat's files, uploaded to the device it runs on before its first run. On a
     * failure the chat is deleted again and New session gets the sentence; null then.
     */
    private suspend fun stage(chatId: String, staging: Staging?, target: String?): List<String>? {
        if (staging == null || staging.files.isEmpty()) return emptyList()
        return try {
            uploadAll(staging.files, target, staging.progress)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            placeholders.remove(chatId)
            backend.scheduleRebuild()
            runCatching { call("Mutate", "op" to "deleteChat", "chatId" to chatId) }
            staging.done.completeExceptionally(failure)
            null
        }
    }

    /** What a failed Cloud session start says on its row (mobile-link's words: the host's own sentences that say what to do are kept, raw errors aren't). */
    private fun cloudFailure(message: String): String = cloudStartFailure(message, host.name, backend.device.name)

    /** Subscribe; each item is parsed and applied on the main thread, in order. */
    private suspend fun watch(
        link: Link, method: String, stream: SavedStream? = null, apply: (kotlinx.serialization.json.JsonElement) -> Unit,
    ) {
        val bridge = StreamBridge(scope) { json ->
            val value = runCatching { parseJson(json) }.getOrNull() ?: return@StreamBridge
            apply(value)
            savedUntil -= method
            if (stream != null) keep(stream, json)
            backend.scheduleRebuild()
        }
        try {
            subscriptions += link.subscribe(method, "{}", bridge)
            bridges += bridge
        } catch (error: LinkException) {
            bridge.close()
        }
    }

    /**
     * `WatchCheckoutChangeRequest` is per checkout (`{cwd, branch}`): follow
     * the checkouts of the most recent live chats, like the desktop sidebar.
     */
    private fun syncChangeRequestWatches() {
        val link = link ?: return
        val recent = chats.values.filter { !it.archived && it.cwd != null }
            .sortedByDescending { it.lastMessageAt ?: Instant.MIN }
            .take(20)
        // A relayed device's checkout is resolved there (MC1).
        val wanted = recent.associate {
            val target = if (it.deviceId == id) null else it.deviceId
            "${target ?: ""}\u0000${it.cwd}\u0000${it.branch ?: ""}" to Checkout(it.cwd!!, it.branch, target)
        }
        for (key in changeRequestWatches.keys.toList()) {
            if (key !in wanted) changeRequestWatches.remove(key)?.let { it.cancel(); it.close() }
        }
        for ((key, checkout) in wanted) {
            if (key in changeRequestWatches) continue
            val bridge = StreamBridge(scope) { json ->
                val status = (runCatching { parseJson(json) }.getOrNull() as? JsonObject)?.let(WireCheckoutChangeRequest::decode)
                    ?: return@StreamBridge
                changeRequests[status.checkoutId] = status.changeRequest
                backend.scheduleRebuild()
            }
            scope.launch {
                val subscription = try {
                    link.subscribe(
                        "WatchCheckoutChangeRequest",
                        Wire.json("cwd" to checkout.cwd, "branch" to checkout.branch, "targetDeviceId" to checkout.target),
                        bridge,
                    )
                } catch (error: Exception) {
                    bridge.close()
                    return@launch
                }
                if (this@HostConnection.link === link && key !in changeRequestWatches) {
                    changeRequestWatches[key] = subscription
                    bridges += bridge
                } else {
                    subscription.cancel()
                    subscription.close()
                    bridge.close()
                }
            }
        }
    }

    private suspend fun loadCatalog(link: Link) {
        val harnesses = try {
            parseJson(link.call("ListHarnesses", "{}")).objects.mapNotNull(WireHarness::decode)
        } catch (failure: LinkException) {
            // Keep what was loaded before; say why only when there's nothing.
            if (catalog.agents.isEmpty()) catalog = AgentCatalog(state = AgentCatalog.State.Failed(describe(failure)))
            backend.scheduleRebuild()
            return
        }
        val models = mutableMapOf<String, List<CatalogModel>>()
        for (harness in harnesses) {
            if (!harness.installed || !harness.enabled) continue
            val list = runCatching {
                parseJson(link.call("ListModels", Wire.json("harness" to harness.id))).objects.mapNotNull(AgentCatalog::model)
            }.getOrNull() ?: continue
            models[harness.id] = list
            list.forEach { modelLabels[it.id] = it.label }
        }
        catalog = AgentCatalog(harnesses.map(::agentInfo), models)
        backend.scheduleRebuild()
    }

    // Transcripts

    fun isWatchingTranscript(chatId: String): Boolean = transcriptWatches[chatId]?.reasons?.contains(WatchReason.Open) == true

    fun watchTranscript(chatId: String, reason: WatchReason) {
        val watch = transcriptWatches.getOrPut(chatId) { TranscriptWatch() }
        watch.reasons += reason
        if (watch.subscription == null) startTranscript(chatId)
    }

    fun unwatchTranscript(chatId: String, reason: WatchReason) {
        val watch = transcriptWatches[chatId] ?: return
        watch.reasons -= reason
        if (watch.reasons.isEmpty()) {
            watch.subscription?.let { it.cancel(); it.close() }
            transcriptWatches.remove(chatId)
        }
    }

    /**
     * Frames from the chat's watch, in order. A desync (the tripwire)
     * resubscribes for a fresh reset and drops the rest: they belong to the
     * stream being replaced. False then.
     */
    internal fun receiveTranscript(frames: List<WireTranscriptFrame>, chatId: String): Boolean {
        val transcript = transcripts[chatId] ?: WireTranscript()
        for (frame in frames) {
            if (transcript.apply(frame) == WireTranscript.Outcome.Desync) {
                transcriptWatches[chatId]?.let { watch ->
                    watch.subscription?.let { it.cancel(); it.close() }
                    watch.subscription = null
                }
                startTranscript(chatId)
                return false
            }
        }
        transcripts[chatId] = transcript
        backend.scheduleRebuild()
        return true
    }

    private fun startTranscript(chatId: String) {
        val link = link ?: return
        // Frames decode off the main thread; each batch lands in one hop.
        var bridge: DecodedStreamBridge<WireTranscriptFrame>? = null
        bridge = DecodedStreamBridge(scope, ::decodeTranscriptFrame) { frames ->
            if (!receiveTranscript(frames, chatId)) bridge?.close()
        }
        scope.launch {
            // `openingTail`: the last parts first, then the whole history
            // ([WireTranscript.apply]). Older engines ignore it.
            val params = Wire.json("chatId" to chatId, "knownParts" to hiveKnownParts(), "openingTail" to true)
            val subscription = try {
                link.subscribe("WatchDocMessages", params, bridge)
            } catch (error: Exception) {
                bridge.close()
                return@launch
            }
            val watch = transcriptWatches[chatId]
            if (watch != null && this@HostConnection.link === link) {
                watch.subscription?.let { it.cancel(); it.close() }
                watch.subscription = subscription
                bridges += bridge
            } else {
                subscription.cancel()
                subscription.close()
                bridge.close()
            }
        }
    }

    /** Chats waiting on a question get their transcript watched, so it can be answered from the list. */
    private fun followPendingQuestions() {
        for ((chatId, session) in sessions) {
            val waiting = session.status == "awaitingInput"
            val following = transcriptWatches[chatId]?.reasons?.contains(WatchReason.Pending) == true
            if (waiting && !following) watchTranscript(chatId, WatchReason.Pending)
            if (!waiting && following) unwatchTranscript(chatId, WatchReason.Pending)
        }
    }

    // Screen models

    /** Best effort, in parallel with bootstrap. No reply from an old link can change a new one's grant. */
    internal fun refreshAccess(): Job? {
        val current = link ?: return null
        accessRead?.takeIf { it.isActive }?.let { return it }
        return scope.launch {
            val answer = try {
                grantedScopes(current.call("EngineInfo", Wire.json("includeGrantedScopes" to true)))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // A failed refresh leaves the last answer from this same connection intact.
                return@launch
            }
            if (!isActive || link !== current || reportedScopes == answer) return@launch
            reportedScopes = answer
            backend.scheduleRebuild()
        }.also { accessRead = it }
    }

    val host: Host
        get() {
            // A Cloud computer goes by the name the account gave it.
            val cloudName = cloudComputerId?.let { computer -> backend.accountCloud?.computers?.firstOrNull { it.id == computer }?.name }
            val platform = if (link == null && deviceName == null) device?.platform ?: this.platform else this.platform
            val access = hostAccess(
                reported = reportedScopes,
                pairing = paired?.takeUnless { viaRelay || pairingRevoked }?.scopes,
                signedIn = usesCloud,
                cloudComputer = cloudComputerId != null,
                cloud = cloud.access,
            )
            return Host(
                id = id,
                name = cloudName ?: deviceName?.takeIf { cloudComputerId == null && it.isNotEmpty() } ?: fallbackName,
                kind = when {
                    cloudComputerId != null -> HostKind.Cloud
                    platform == "linux" -> HostKind.Server
                    else -> HostKind.Laptop
                },
                platform = if (platform == "macos") "macOS" else platform.capitalizedFirst(),
                link = state,
                scopes = access.scopes,
                scopeSource = access.source,
                projects = projects,
                addresses = paired?.addresses.orEmpty(),
                fingerprint = paired?.fingerprint.orEmpty(),
                paired = paired != null,
                onAccount = device != null,
                cloudComputerId = cloudComputerId,
                distros = distros.map { RelayedComputer(it.id, it.name) },
            )
        }

    /** Its own projects, then each WSL distro's under the distro's name (`projectSections`, W7c). */
    private val projects: List<Project>
        get() {
            val rows = spaces.values.map { ProjectRow(it.id, it.deviceId, it.displayName, it.deleted) }
            return projectSections(id, distros, rows).flatMap { section -> section.projectIds.mapNotNull { spaces[it] }.map(::project) }
        }

    private fun project(space: WireSpace): Project {
        val branches = chats.values
            .filter { it.spaceId == space.id }
            .sortedByDescending { it.lastMessageAt ?: Instant.MIN }
            .mapNotNull { it.branch }
            .filter { !it.startsWith("halterio/") }
            .distinct()
            .ifEmpty { listOf("main") }
        val distro = if (space.deviceId == id) null else relayed[space.deviceId]?.takeUnless { it.isCloudComputer }
        return Project(
            space.id, space.displayName, branches, githubRepo = space.githubRepo,
            computerId = distro?.id, computerName = distro?.name, path = space.path.takeIf { it.isNotEmpty() },
        )
    }

    val threads: List<ThreadSummary>
        get() {
            // One project per space, not one per chat (each reads every chat).
            val projects = mutableMapOf<String, Project>()
            return chats.values.map { chat -> thread(chat, projects) }
        }

    private fun thread(chat: WireChat, projects: MutableMap<String, Project>): ThreadSummary {
        val project = chat.spaceId?.let { spaces[it] }?.let { space -> projects.getOrPut(space.id) { project(space) } } ?: Project.None
        val config = chat.config
        val harness = LiveMapping.harness(config?.harness ?: "claude-code")
        val modelId = config?.model
        val model = ModelChoice(
            harness = harness,
            model = modelId?.let { modelLabels[it] } ?: modelId ?: "Default",
            reasoning = config?.reasoning,
            harnessId = config?.harness, modelId = modelId,
            // The session's own options ride along on each run (fast mode, ultracode, context window).
            modelOptions = config?.modelOptions.orEmpty(),
        )
        val stats = chat.checkoutId?.let { diffStats[it] ?: relayedDiffStats[it] }
        val pr = chat.checkoutId?.let { changeRequests[it] }
        val transcript = transcripts[chat.id]
        val indicator = LiveMapping.indicator(sessions[chat.id], chat)
        val onComputer = chat.deviceId != id
        val computer = if (onComputer) cloud.computers.firstOrNull { it.deviceId == chat.deviceId } else null
        val wakingName = waking[chat.id] ?: computer?.takeIf { it.state == "starting" }?.name
        var activity: String? = null
        if (wakingName != null) {
            activity = cloudWakingText(wakingName)
        } else if (indicator == ChatIndicator.Working && transcript != null) {
            LiveMapping.activity(transcript.entries)?.let { activity = "${it.verb.label} ${it.subject}" }
        }
        return ThreadSummary(
            id = chat.id,
            hostId = id,
            project = project,
            title = chat.title.ifEmpty { chat.lastMessagePreview?.takeUnless { previewWords(it).first }?.let(Workspace::title) ?: "New session" },
            branch = chat.branch,
            additions = stats?.additions ?: 0,
            deletions = stats?.deletions ?: 0,
            model = model,
            access = LiveMapping.access(config?.sandbox ?: "workspace-write"),
            indicator = if (chat.id in waking) ChatIndicator.Working else indicator,
            activity = activity,
            updatedAt = chat.lastMessageAt ?: chat.createdAt ?: Instant.EPOCH,
            pending = if (indicator == ChatIndicator.AwaitingInput) transcript?.let { LiveMapping.pendingRequest(it.entries, harness) } else null,
            pullRequest = pr?.number,
            pullRequestUrl = pr?.url,
            archived = chat.archived,
            parentId = chat.parentChatId,
            continuedFrom = chat.continuedFrom,
            continuedTo = chat.continuedTo,
            computerId = if (onComputer) chat.deviceId else null,
            // "Ubuntu (WSL) on Gaming PC": every Windows computer may have one (W7c).
            computerName = computer?.name ?: relayed[chat.deviceId]?.let { device ->
                if (device.isCloudComputer) device.name else relayedDeviceName(device.name, hostName)
            },
            onCloudComputer = cloudComputerId != null || computer != null || relayed[chat.deviceId]?.isCloudComputer == true,
            // A hand-off reads "From <title>: …" (H16).
            preview = chat.lastMessagePreview?.let { previewWords(it).second ?: it },
            saved = savedUntil.isNotEmpty(),
        )
    }

    val pullRequestListings: List<PullRequestListing>
        get() {
            val seen = mutableSetOf<String>()
            return chats.values.mapNotNull { chat ->
                val pr = chat.checkoutId?.let { changeRequests[it] } ?: return@mapNotNull null
                if (!seen.add(pr.url)) return@mapNotNull null
                PullRequestListing(pr.url, id, pr.number, pr.title, chat.lastMessageAt ?: Instant.EPOCH)
            }
        }

    // Actions

    suspend fun call(method: String, vararg params: Pair<String, Any?>): String {
        val link = link ?: throw WorkspaceException.offline(host.name)
        try {
            return link.call(method, Wire.json(*params))
        } catch (error: LinkException) {
            throw LiveException(describe(error))
        }
    }

    /** `target`: the device the chat runs on when the host can't know it yet (a Cloud session just placed); otherwise the host routes by chat id. */
    suspend fun command(chatId: String, payload: Map<String, Any?>, target: String? = null): Boolean = try {
        val link = link ?: throw WorkspaceException.offline(host.name)
        // Signed with this phone's key, so the chat's host can check it came
        // from here (one-connection-model.md §5.2). Without the key file the
        // command goes unsigned, as from an older app.
        val params = Wire.json("chatId" to chatId, "command" to payload, "targetDeviceId" to target)
        val sealed = runCatching {
            sealQueueCommand(backend.identity.privateKey(), backend.identity.signingSeed(), params)
        }.getOrDefault(params)
        try {
            link.call("QueueCommand", sealed)
        } catch (error: LinkException) {
            throw LiveException(describe(error))
        }
        true
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (failure: Exception) {
        error = failure.message
        backend.scheduleRebuild()
        false
    }

    suspend fun send(text: String, chatId: String, steer: Boolean, thread: ThreadSummary?) {
        // A write to a session on an asleep Cloud computer wakes it (the host
        // starts it); say so on the row meanwhile.
        cloudComputerOf(chatId)?.takeIf { !it.status.running }?.let {
            waking[chatId] = it.name
            backend.scheduleRebuild()
            pollCloud()
        }
        try {
            val busy = sessions[chatId]?.status == "working"
            when {
                busy && steer -> command(chatId, mapOf("kind" to "steer", "prompt" to text, "messageId" to newId()))
                busy -> runCatching { call("QueueMessage", "chatId" to chatId, "text" to text, "holdForTurnEnd" to false) }
                else -> run(chatId, text, thread, null)
            }
        } finally {
            if (waking.remove(chatId) != null) backend.scheduleRebuild()
        }
    }

    /** Why files can't be queued on this chat's computer: an engine from before `message-queue-attachments-v1`. A computer that said nothing is taken at its word. */
    fun queueBlocked(chatId: String): String? {
        val cap = "message-queue-attachments-v1"
        val hostCaps = capabilities
        val device = target(chatId)?.let { relayed[it] }
        val name = device?.name ?: host.name
        if ((hostCaps != null && cap !in hostCaps) || (device != null && device.capabilities.isNotEmpty() && cap !in device.capabilities)) {
            return "Files can’t be queued on $name yet: it needs a newer Halterio. Send them when this turn ends."
        }
        return null
    }

    /**
     * Upload the files to the device the chat runs on, then run with them, or queue them
     * while a turn runs (`QueueMessage {attachments}`). Throws with a sentence to show.
     * Returns the message's text as the transcript shows it.
     */
    suspend fun sendFiles(text: String, chatId: String, files: List<DraftAttachment>, thread: ThreadSummary?, progress: (Float) -> Unit): String {
        val busy = sessions[chatId]?.status == "working"
        if (busy) queueBlocked(chatId)?.let { throw LiveException(it) }
        cloudComputerOf(chatId)?.takeIf { !it.status.running }?.let {
            waking[chatId] = it.name
            backend.scheduleRebuild()
            pollCloud()
        }
        try {
            val paths = uploadAll(files, target(chatId), progress)
            val prompt = Attachments.withAttachments(text, paths)
            if (busy) {
                call("QueueMessage", "chatId" to chatId, "text" to text, "attachments" to paths, "holdForTurnEnd" to false)
            } else if (!run(chatId, prompt, thread, null, attachments = paths)) {
                throw LiveException(error ?: "The computer didn’t take it.")
            }
            return Attachments.split(prompt).text
        } finally {
            if (waking.remove(chatId) != null) backend.scheduleRebuild()
        }
    }

    /** Each file in turn; `progress` gets the share of all their bytes sent so far. */
    private suspend fun uploadAll(files: List<DraftAttachment>, target: String?, progress: (Float) -> Unit): List<String> {
        val total = files.sumOf { it.size.toLong() }.coerceAtLeast(1)
        var sent = 0L
        return files.map { file ->
            try {
                upload(file, target) { bytes ->
                    sent += bytes
                    progress((sent.toFloat() / total).coerceIn(0f, 1f))
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                throw LiveException("Couldn’t send ${file.name}. ${failure.message.orEmpty()}".trim())
            }
        }
    }

    /**
     * `UploadChunk` × n in 510 000-byte chunks (three in flight, each tried up to three
     * times on a dropped connection), then `UploadCommit` → the path on the computer.
     */
    private suspend fun upload(file: DraftAttachment, target: String?, sent: (Int) -> Unit): String {
        val link = link ?: throw WorkspaceException.offline(host.name)
        val uploadId = newId()
        val ranges = Attachments.chunks(file.bytes.size)
        val next = java.util.concurrent.atomic.AtomicInteger(0)
        coroutineScope {
            repeat(minOf(Attachments.WINDOW, ranges.size)) {
                launch {
                    while (true) {
                        val seq = next.getAndIncrement()
                        if (seq >= ranges.size) break
                        val range = ranges[seq]
                        val data = java.util.Base64.getEncoder().encodeToString(file.bytes.copyOfRange(range.first, range.last + 1))
                        val params = Wire.json("uploadId" to uploadId, "seq" to seq, "data" to data, "targetDeviceId" to target)
                        var attempt = 1
                        while (true) {
                            try {
                                link.call("UploadChunk", params)
                                break
                            } catch (failure: LinkException) {
                                val dropped = failure is LinkException.Unreachable || failure is LinkException.Closed
                                if (attempt >= Attachments.TRIES || !dropped) throw LiveException(describe(failure))
                                delay(50L * attempt * (seq + 1))
                                attempt++
                            }
                        }
                        sent(range.last + 1 - range.first)
                    }
                }
            }
        }
        val reply = call("UploadCommit", "uploadId" to uploadId, "fileName" to file.name, "targetDeviceId" to target)
        return (runCatching { parseJson(reply) }.getOrNull() as? JsonObject)?.str("path")
            ?: throw LiveException("The computer answered the upload oddly.")
    }

    /** `ReadAttachmentChunk` from 0 until `done`: an attached image's bytes. */
    suspend fun readAttachment(path: String, chatId: String): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        var offset = 0L
        repeat(1_000) {
            val reply = call("ReadAttachmentChunk", "path" to path, "offset" to offset, "targetDeviceId" to target(chatId))
            val chunk = parseJson(reply) as? JsonObject ?: throw LiveException("The computer answered oddly.")
            val data = chunk.str("data") ?: throw LiveException("The computer answered oddly.")
            out.write(java.util.Base64.getDecoder().decode(data))
            val nextOffset = (chunk["nextOffset"] as? kotlinx.serialization.json.JsonPrimitive)?.content?.toLongOrNull()
            if (chunk.bool("done", false) || nextOffset == null || nextOffset <= offset) return out.toByteArray()
            offset = nextOffset
        }
        throw LiveException("That image is too large to show here.")
    }

    /** `ListCommands`, plus skills with a slash command (`ListSkills`), on the chat's device or New session's project. */
    suspend fun slashCommands(place: SlashPlace): List<SlashRow> {
        val link = link ?: return emptyList()
        val chatId = place.chatId
        val params = Wire.json(
            "harness" to place.harness, "chatId" to chatId, "spaceId" to place.spaceId,
            "targetDeviceId" to (chatId?.let { target(it) } ?: place.spaceId?.let { spaces[it]?.deviceId }?.takeIf { it != id }),
        )
        val commands = SlashCommands.decodeCommands(parseJson(link.call("ListCommands", params)))
        val skills = runCatching { SlashCommands.decodeSkills(parseJson(link.call("ListSkills", params))) }.getOrDefault(emptyList())
        return SlashCommands.rows(commands, skills)
    }

    private suspend fun run(
        chatId: String, prompt: String, thread: ThreadSummary?, worktree: Map<String, Any?>?,
        target: String? = null, cwd: String? = null, attachments: List<String> = emptyList(),
    ): Boolean {
        val chat = chats[chatId]
        val model = thread?.model
        val access = thread?.access ?: LiveMapping.access(chat?.config?.sandbox ?: "workspace-write")
        val (sandbox, autoApprove) = LiveMapping.sandbox(access)
        val spaceId = chat?.spaceId ?: thread?.project?.id
        val space = spaceId?.takeIf { it.isNotEmpty() }?.let { spaces[it] }
        val request = mapOf(
            "prompt" to prompt,
            "harness" to (model?.wireHarness ?: chat?.config?.harness ?: "claude-code"),
            // The picked options; a session not changed on the phone passes its own through.
            "modelOptions" to (model?.modelOptions ?: chat?.config?.modelOptions.orEmpty()),
            "cwd" to (cwd ?: chat?.cwd ?: space?.path ?: "~"),
            "sandbox" to sandbox,
            "autoApprove" to autoApprove,
            "model" to (model?.modelId ?: chat?.config?.model),
            "reasoning" to (model?.wireReasoning ?: chat?.config?.reasoning),
            "worktree" to worktree,
            "attachments" to attachments.takeIf { it.isNotEmpty() },
        )
        val ok = command(chatId, mapOf("kind" to "run", "messageId" to newId(), "request" to request), target)
        overrides.remove(chatId)
        return ok
    }

    /** Only answer the request that was displayed, including on the lock screen. */
    suspend fun respond(chatId: String, decision: Workspace.Decision, requestId: String): Boolean {
        val entries = transcripts[chatId]?.entries ?: return false
        val pending = LiveMapping.pendingRequest(entries, Harness.Other) ?: return false
        if (pending.id != requestId) return false
        val answers = pending.answersFor(decision)?.takeIf { it.isNotEmpty() } ?: return false
        return command(
            chatId,
            mapOf(
                "kind" to "respondInput",
                "requestId" to pending.id,
                "answers" to answers.map { mapOf("questionId" to it.questionId, "labels" to it.labels) },
            ),
        )
    }

    /**
     * A session on GitHub repository `repo` on this Cloud computer, which the
     * phone reaches itself: what a desktop does for it (the engine's
     * `computer_checkout`). Clone it once (GitHub access comes from the vault
     * through the computer's own identity), fetch, make it a project there,
     * then run in a fresh worktree from GitHub's default branch.
     */
    suspend fun createFromGithub(id: String, repo: GithubRepo, model: ModelChoice, access: AccessMode, prompt: String, staging: Staging? = null) {
        val (sandbox, _) = LiveMapping.sandbox(access)
        val config = mapOf(
            "harness" to model.wireHarness, "sandbox" to sandbox, "modelOptions" to model.modelOptions,
            "model" to model.modelId, "reasoning" to model.wireReasoning,
        )
        val space = try {
            githubCheckout(repo.fullName).also {
                call("Mutate", "op" to "createChat", "chatId" to id, "spaceId" to it.id, "config" to config)
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            placeholders[id]?.let {
                placeholders[id] = it.copy(indicator = ChatIndicator.Errored, activity = "Couldn’t open ${repo.fullName}: ${failure.message}")
            }
            backend.scheduleRebuild()
            staging?.done?.completeExceptionally(LiveException("Couldn’t open ${repo.fullName}: ${failure.message}"))
            return
        }
        placeholders[id]?.let {
            placeholders[id] = it.copy(
                project = Project(space.id, space.displayName, listOf(repo.defaultBranch), githubRepo = repo.fullName),
                activity = "Starting…",
            )
        }
        backend.scheduleRebuild()
        val worktree = mapOf("repoPath" to space.path, "base" to "origin/${repo.defaultBranch}", "spaceId" to space.id)
        val paths = stage(id, staging, null) ?: return
        run(id, Attachments.withAttachments(prompt, paths), placeholders[id], worktree, cwd = space.path, attachments = paths)
        staging?.done?.complete(Unit)
    }

    /**
     * A Cloud computer gets GitHub access only to the repositories a person's
     * app named (C-02), so that goes to Halterio before a clone there. Best
     * effort: what is missing shows in the computer's own answer. Nothing for
     * a computer of the person's own.
     */
    internal suspend fun allowCloudRepo(url: String) {
        val computer = cloudComputerId ?: return
        val account = backend.account ?: return
        try {
            account.allowCloudRepo(computer, url)
        } catch (error: LinkException) {
            Log.w("halterio", "couldn't give the Cloud computer access to a repository: ${describe(error)}")
        }
    }

    /** The computer's project for `repo`: the one it has, else a fresh clone. */
    private suspend fun githubCheckout(repo: String): WireSpace {
        fun known(matches: (WireSpace) -> Boolean): WireSpace? =
            spaces.values.filter { !it.deleted && it.deviceId == this.id && matches(it) }.minByOrNull { it.id }
        val url = "https://github.com/$repo.git"
        allowCloudRepo(url)
        val path = known { it.githubRepo.equals(repo, ignoreCase = true) }?.path ?: run {
            val reply = call(
                "CloneRepo", "url" to url, "targetDeviceId" to this.id,
                // `acme/app` beside `me/app`, not refused.
                "ownerFallback" to true,
            )
            (runCatching { parseJson(reply) }.getOrNull() as? JsonObject)?.str("path")
                ?: throw LiveException("The computer answered the clone oddly.")
        }
        // The worktree then starts from what the clone had.
        runCatching { call("FetchAll", "repoPath" to path, "targetDeviceId" to this.id) }
            .onFailure { if (it is CancellationException) throw it }
        known { it.path == path }?.let { return it }
        val minted = newId()
        call("Mutate", "op" to "createSpace", "spaceId" to minted, "deviceId" to this.id, "path" to path, "gitDetected" to true)
        // A project already at that path keeps its id: use the row the computer shows once it does.
        repeat(50) {
            known { it.path == path }?.let { return it }
            delay(200)
        }
        return WireSpace(minted, this.id, path, null, repo, false)
    }

    /**
     * `createChat` in a project, or project-less (`deviceId` only: the host
     * runs it in `~`), then the first run.
     */
    suspend fun create(
        id: String, spaceId: String?, branch: String, newWorktree: Boolean,
        model: ModelChoice, access: AccessMode, prompt: String, staging: Staging? = null,
    ) {
        val (sandbox, _) = LiveMapping.sandbox(access)
        val config = mapOf(
            "harness" to model.wireHarness, "sandbox" to sandbox, "modelOptions" to model.modelOptions,
            "model" to model.modelId, "reasoning" to model.wireReasoning,
        )
        try {
            if (spaceId != null) {
                call(
                    "Mutate", "op" to "createChat", "chatId" to id, "spaceId" to spaceId, "config" to config,
                    "branch" to (if (newWorktree) null else branch),
                )
            } else {
                call("Mutate", "op" to "createChat", "chatId" to id, "deviceId" to this.id, "config" to config)
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            placeholders[id]?.let { placeholders[id] = it.copy(indicator = ChatIndicator.Errored, activity = failure.message) }
            backend.scheduleRebuild()
            staging?.done?.completeExceptionally(failure)
            return
        }
        val space = spaceId?.let { spaces[it] }
        val worktree = if (newWorktree && space != null) mapOf("repoPath" to space.path, "base" to branch, "spaceId" to spaceId) else null
        // A distro's project (W7c): name the distro, as the Cloud placement
        // does, since the host may not have the new chat's row from it yet.
        val target = placeholders[id]?.computerId
        val paths = stage(id, staging, target) ?: return
        run(id, Attachments.withAttachments(prompt, paths), placeholders[id], worktree, target = target, attachments = paths)
        staging?.done?.complete(Unit)
    }

    private fun newId() = UUID.randomUUID().toString().lowercase()

    private data class Checkout(val cwd: String, val branch: String?, val target: String?)
}

/**
 * Bridges a UniFFI stream (called on a link thread) to the main thread, in
 * order: transcript deltas only make sense applied one after another.
 */
/** A `WatchDocMessages` frame from its JSON; null when it doesn't parse (skipped, as any bad frame). */
internal fun decodeTranscriptFrame(json: String): WireTranscriptFrame? =
    (runCatching { parseJson(json) }.getOrNull() as? JsonObject)?.let { runCatching { WireTranscriptFrame.decode(it) }.getOrNull() }

/**
 * A watch whose frames decode off the main thread: JSON → [T] on
 * [Dispatchers.Default], then one hop to the main thread for every frame that
 * arrived meanwhile, in order. A frame that doesn't decode is skipped.
 */
class DecodedStreamBridge<T : Any>(
    scope: CoroutineScope,
    private val decode: (String) -> T?,
    private val deliver: (List<T>) -> Unit,
) : StreamListener, AutoCloseable {
    private val channel = Channel<String>(Channel.UNLIMITED)

    init {
        scope.launch(Dispatchers.Default) {
            for (first in channel) {
                val batch = mutableListOf(first)
                while (true) batch += channel.tryReceive().getOrNull() ?: break
                val items = batch.mapNotNull(decode)
                if (items.isNotEmpty()) withContext(Dispatchers.Main.immediate) { deliver(items) }
            }
        }
    }

    override fun onItem(json: String) {
        channel.trySend(json)
    }

    override fun onEnd(error: String?) {
        channel.close()
    }

    override fun close() {
        channel.close()
    }
}

class StreamBridge(scope: CoroutineScope, private val deliver: (String) -> Unit) : StreamListener, AutoCloseable {
    private val channel = Channel<String>(Channel.UNLIMITED)

    init {
        // `deliver`, not `onItem`: inside this class `onItem(json)` is the
        // listener method below, which would feed the channel back into itself.
        scope.launch { for (json in channel) deliver(json) }
    }

    override fun onItem(json: String) {
        channel.trySend(json)
    }

    override fun onEnd(error: String?) {
        channel.close()
    }

    override fun close() {
        channel.close()
    }
}
