package dev.halterio.android.model

import dev.halterio.android.link.Wire
import dev.halterio.android.link.ffi.AccountProviders
import dev.halterio.android.link.ffi.CloudConnection
import dev.halterio.android.link.ffi.CloudMachineUse
import dev.halterio.android.link.ffi.CloudProviderSignIn
import dev.halterio.android.link.ffi.CloudProviderSignInStep
import dev.halterio.android.link.ffi.readAccountProviders
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import dev.halterio.android.link.str
import java.time.Instant
import kotlinx.serialization.json.JsonObject

/**
 * The demo account's cloud providers: the edge's own reply
 * (`demo/cloud-providers.json`, shared with the iOS demo), changed in memory
 * as the person connects and disconnects. An API key with "bad" in it is
 * turned down; a sign-in counts as done after a few asks.
 */
class DemoProviders(private val state: State, resource: (String) -> String?) {
    /** What the account has connected when the demo starts. */
    enum class State {
        /** Boat, with the demo's Cloud computers in it. */
        Connected,

        /** Nothing, and no Cloud computer yet. */
        None,

        /** Boat no longer accepts the sign-in. */
        Reconnect,

        /** Boat won't start machines. */
        Refused,

        /** Three, so there is a choice of where new machines go. */
        Several,

        /** Daytona alone, which runs no Cloud computer. */
        Sandboxes,

        /** None is offered, and none connected. */
        Unoffered,

        /** An edge from before cloud providers. */
        Old;

        /** The account has no Cloud computer. */
        val withoutComputers: Boolean get() = this == None || this == Sandboxes || this == Unoffered

        companion object {
            fun of(name: String?): State? = entries.firstOrNull { it.name.equals(name, ignoreCase = true) }
        }
    }

    private class Flow(val provider: String, var asked: Int = 0)

    private val reply = if (state == State.Old || state == State.Unoffered) null else resource("cloud-providers.json")?.let { parseJson(it) as? JsonObject }
    private val providers = reply?.objects("providers").orEmpty()

    /** Every connection the file has: one connected later is taken from here. */
    private val known = reply?.objects("connections").orEmpty()
    private var connections = when (state) {
        State.None, State.Unoffered, State.Old -> emptyList()
        State.Sandboxes -> known.filter { it.str("provider") == "daytona" }
        State.Several -> known
        State.Connected -> known.take(1)
        State.Reconnect -> known.take(1).map { it.with("status" to "needsReconnect") }
        State.Refused -> known.take(1).map { it.with("problem" to "Boat has paused starts in this account. Boat’s own site says why.") }
    }
    private val defaults = mutableMapOf<String, String>()
    private val flows = mutableMapOf<String, Flow>()

    /** As mobile-link reads the edge's reply, with what is in Boat now: the demo's machines are all there. */
    fun read(workspace: Workspace): AccountProviders {
        if (state == State.Old) return readAccountProviders("{}")
        val computers = workspace.accountCloud?.computers?.size ?: 0
        val sandboxes = workspace.sandbox.account?.sandboxes?.size ?: 0
        val counted = connections.map { if (it.str("provider") == "boat") it.with("computers" to computers, "sandboxes" to sandboxes) else it }
        return readAccountProviders(Wire.json("providers" to providers, "connections" to counted, "defaults" to defaults))
    }

    fun connect(provider: String, key: String) {
        if ("bad" in key) throw WorkspaceException("${name(provider)} doesn’t accept this API key. Check it, or make a new one.")
        add(provider, "key")
    }

    fun startSignIn(provider: String): CloudProviderSignIn {
        val id = "flow-demo-${flows.size + 1}"
        flows[id] = Flow(provider)
        return CloudProviderSignIn(id, "https://example.com/", 2u, Instant.now().plusSeconds(600).toEpochMilli())
    }

    fun step(signIn: CloudProviderSignIn): CloudProviderSignInStep {
        val flow = flows[signIn.flowId] ?: return CloudProviderSignInStep.Failed("This sign-in is over. Start again.")
        if (++flow.asked < 3) return CloudProviderSignInStep.Waiting
        add(flow.provider, "browser")
        return CloudProviderSignInStep.Connected
    }

    fun setPlace(what: CloudMachineUse, connectionId: String) {
        defaults[if (what == CloudMachineUse.COMPUTERS) "computers" else "sandboxes"] = connectionId
    }

    fun disconnect(connection: CloudConnection) {
        connections = connections.filter { it.str("provider") != connection.provider }
        defaults.values.removeAll { it == connection.id }
    }

    private fun add(provider: String, kind: String) {
        val fresh = (known.firstOrNull { it.str("provider") == provider } ?: JsonObject(emptyMap()).with(
            "id" to "cx-demo-$provider", "provider" to provider, "account" to "dani@halterio-demo.dev",
            "status" to "connected", "computers" to 0, "sandboxes" to 0,
        )).with("kind" to kind)
        val at = connections.indexOfFirst { it.str("provider") == provider }
        connections = if (at < 0) connections + fresh else connections.toMutableList().also { it[at] = fresh }
    }

    private fun name(provider: String) = providers.firstOrNull { it.str("id") == provider }?.str("name") ?: provider

    private fun JsonObject.with(vararg fields: Pair<String, Any>) =
        JsonObject(this + fields.associate { (key, value) -> key to Wire.element(value) })
}
