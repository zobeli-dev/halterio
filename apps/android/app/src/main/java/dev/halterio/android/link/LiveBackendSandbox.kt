package dev.halterio.android.link

import dev.halterio.android.link.ffi.LinkException
import dev.halterio.android.link.ffi.SandboxOutputPage
import dev.halterio.android.link.ffi.SandboxRunInfo
import dev.halterio.android.link.ffi.SandboxRuns
import dev.halterio.android.link.ffi.SandboxSettings
import dev.halterio.android.link.ffi.SandboxWatchItem
import dev.halterio.android.link.ffi.StreamListener
import dev.halterio.android.link.ffi.Subscription
import dev.halterio.android.link.ffi.accountSandboxes
import dev.halterio.android.link.ffi.accountSandboxesPollMs
import dev.halterio.android.link.ffi.sandboxOutputPage
import dev.halterio.android.link.ffi.sandboxRunReply
import dev.halterio.android.link.ffi.sandboxRunsReply
import dev.halterio.android.link.ffi.sandboxSettings
import dev.halterio.android.link.ffi.sandboxWatchItem
import dev.halterio.android.model.SandboxBackend
import dev.halterio.android.model.SandboxEdgeAction
import dev.halterio.android.model.SandboxWatch
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.WorkspaceException
import dev.halterio.android.model.sandboxHostName
import dev.halterio.android.model.sandboxRecord
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch

// Cloud sandboxes in the live backend (docs/design/cloud-sandboxes.md §10.1): a
// session's calls go to the computer its calls already go to, with
// `targetDeviceId` naming the sandbox's host when that is another device (a
// Cloud computer a paired computer relays); the account's list and its Start,
// Stop and Delete go to the edge, which answers while the host sleeps.

class LiveSandboxes(private val backend: LiveBackend) : SandboxBackend {
    /** The connection a session's sandbox calls go to, and the device they name. */
    private fun route(threadId: String, workspace: Workspace): Pair<HostConnection, String?> {
        val connection = backend.connectionForThread(threadId)
            ?: throw WorkspaceException("${workspace.sandboxHostName(threadId)} can’t be reached right now.")
        val host = workspace.sandboxRecord(threadId)?.hostDeviceId
        val target = host?.takeIf { it != connection.id } ?: connection.target(threadId)
        return connection to target
    }

    private suspend fun call(threadId: String, method: String, workspace: Workspace, vararg params: Pair<String, Any?>): String {
        val (connection, target) = route(threadId, workspace)
        return connection.call(method, "chatId" to threadId, "targetDeviceId" to target, *params)
    }

    override suspend fun sandboxRuns(threadId: String, sandbox: String?, workspace: Workspace): SandboxRuns =
        sandboxRunsReply(threadId, call(threadId, "CloudSandboxRuns", workspace, "sandbox" to sandbox))
            ?: throw LiveException("The computer answered without the sandbox.")

    override suspend fun sandboxOutput(
        threadId: String, runId: String, offset: ULong, limit: ULong, workspace: Workspace, fromEnd: Boolean,
    ): SandboxOutputPage =
        sandboxOutputPage(
            call(
                threadId, "CloudSandboxOutput", workspace,
                "runId" to runId, "offset" to offset.toLong(), "limit" to limit.toLong(), "fromEnd" to fromEnd.takeIf { it },
            ),
            runId, offset,
        )
            ?: throw LiveException("The computer answered without the output.")

    override fun watchSandboxRun(
        threadId: String, runId: String, offset: ULong, workspace: Workspace,
        onItem: (SandboxWatchItem) -> Unit, onDown: (String?) -> Unit,
    ): SandboxWatch {
        val (connection, target) = runCatching { route(threadId, workspace) }.getOrNull() ?: run {
            onDown("${workspace.sandboxHostName(threadId)} can’t be reached.")
            return SandboxWatch {}
        }
        val link = connection.link ?: run {
            onDown("${workspace.sandboxHostName(threadId)} can’t be reached.")
            return SandboxWatch {}
        }
        var ended = false
        var cancelled = false
        var subscription: Subscription? = null
        val listener = OrderedListener(backend) { event ->
            when (event) {
                is OrderedListener.Event.Item -> {
                    val item = sandboxWatchItem(event.json) ?: return@OrderedListener
                    if (ended) return@OrderedListener
                    if (item is SandboxWatchItem.End) ended = true
                    onItem(item)
                }
                is OrderedListener.Event.End -> if (!ended && !cancelled) onDown(event.error)
            }
        }
        val params = Wire.json("chatId" to threadId, "runId" to runId, "offset" to offset.toLong(), "targetDeviceId" to target)
        val job = backend.scope.launch {
            try {
                val made = link.subscribe("WatchCloudSandboxRun", params, listener)
                if (cancelled) made.cancel() else subscription = made
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: LinkException) {
                onDown(describe(error))
            }
        }
        return SandboxWatch {
            cancelled = true
            job.cancel()
            subscription?.cancel()
            listener.close()
        }
    }

    override suspend fun stopSandboxRun(threadId: String, runId: String, workspace: Workspace): SandboxRunInfo =
        sandboxRunReply(call(threadId, "CloudSandboxStopRun", workspace, "runId" to runId))
            ?: throw LiveException("The computer answered without the run.")

    override suspend fun sandboxPatch(threadId: String, sandbox: String?, apply: Boolean, workspace: Workspace) {
        call(threadId, "CloudSandboxPatch", workspace, "action" to if (apply) "apply" else "drop", "sandbox" to sandbox)
    }

    override suspend fun releaseSandbox(threadId: String, sandbox: String?, delete: Boolean, workspace: Workspace) {
        call(threadId, "CloudSandboxRelease", workspace, "delete" to delete, "sandbox" to sandbox)
    }

    /** A computer's switches: asked of the computer itself, or through the one that relays it. */
    private suspend fun settingsCall(deviceId: String, method: String, vararg params: Pair<String, Any?>): SandboxSettings {
        val direct = backend.connections[deviceId]
        val connection = direct ?: backend.connections.values.firstOrNull { c -> c.chats.values.any { it.deviceId == deviceId } }
            ?: throw WorkspaceException.notFound
        val json = connection.call(method, "targetDeviceId" to if (direct == null) deviceId else null, *params)
        return sandboxSettings(json) ?: throw LiveException("The computer answered without its settings.")
    }

    override suspend fun sandboxSettings(deviceId: String, workspace: Workspace): SandboxSettings =
        settingsCall(deviceId, "GetCloudSandboxSettings")

    override suspend fun setSandboxSettings(deviceId: String, enabled: Boolean, workspace: Workspace): SandboxSettings =
        settingsCall(deviceId, "SetCloudSandboxSettings", "enabled" to enabled)

    override suspend fun accountSandbox(action: SandboxEdgeAction, id: String, workspace: Workspace) {
        val account = backend.account ?: throw LiveException("Sign in to Halterio on this phone to do that.")
        try {
            when (action) {
                SandboxEdgeAction.Start -> account.startCloudSandbox(id)
                SandboxEdgeAction.Stop -> account.stopCloudSandbox(id)
                SandboxEdgeAction.Delete -> account.deleteCloudSandbox(id)
            }
        } catch (error: LinkException) {
            throw LiveException(describe(error))
        }
    }

    override suspend fun refreshAccountSandboxes(workspace: Workspace) = refresh()

    /** Read the account's sandboxes again. A read that fails keeps what was known; an edge without sandboxes reads as none. */
    suspend fun refresh() {
        val account = backend.account ?: return
        val json = try {
            account.cloudSandboxes()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            return
        }
        if (backend.account !== account) return
        val workspace = backend.workspace ?: return
        val list = accountSandboxes(json)
        if (workspace.sandbox.account != list) workspace.sandbox = workspace.sandbox.copy(account = list)
    }

    /** Whether the account poll should come back at the busy rate. */
    val busy: Boolean
        get() {
            val workspace = backend.workspace ?: return false
            return accountSandboxesPollMs(workspace.sandbox.account, workspace.sandbox.records.values.toList()) <= 3_000uL
        }
}

/** A stream's items and its end, in order, on the backend's main scope (as [StreamBridge]). */
private class OrderedListener(backend: LiveBackend, private val deliver: (Event) -> Unit) : StreamListener, AutoCloseable {
    sealed interface Event {
        data class Item(val json: String) : Event
        data class End(val error: String?) : Event
    }

    private val channel = Channel<Event>(Channel.UNLIMITED)

    init {
        backend.scope.launch { for (event in channel) deliver(event) }
    }

    override fun onItem(json: String) {
        channel.trySend(Event.Item(json))
    }

    override fun onEnd(error: String?) {
        channel.trySend(Event.End(error))
        channel.close()
    }

    override fun close() {
        channel.close()
    }
}
