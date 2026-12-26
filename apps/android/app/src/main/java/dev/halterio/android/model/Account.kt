package dev.halterio.android.model

import dev.halterio.android.link.ffi.AccountProviders
import dev.halterio.android.link.ffi.CloudAgentUse
import kotlinx.coroutines.CancellationException

// The Halterio account on the phone (docs/design/mobile-app.md §4.10). Signed
// in, the phone is one more device of the account: it lists the account's
// computers and reaches each through the account, and it manages Cloud
// computers through Halterio itself, with no computer in between. Port of the
// iOS `Model/Account.swift`.

/** Who is signed in, and to which workspace. */
data class AccountInfo(
    val userId: String,
    val email: String,
    val name: String?,
    val workspaceId: String,
    val workspaceName: String,
) {
    /** What the account goes by on screen: the name, else the address. */
    val label: String get() = name?.takeIf { it.isNotEmpty() } ?: email
}

/** A size a new Cloud computer may have at the cloud provider it goes to. */
data class CloudMachine(
    /** `default`, `large`, `xlarge`. */
    val id: String,
    val vcpu: Int,
    val memoryGb: Int,
) {
    val title: String
        get() = when (id) {
            "large" -> "Large"
            "xlarge" -> "Extra large"
            else -> "Standard"
        }

    val detail: String get() = "$vcpu vCPU · $memoryGb GB"
}

/** The account's Cloud computers, as Halterio lists them (MC2). */
data class AccountCloud(
    /** False until the first answer, and when Cloud isn't offered to the account. */
    val available: Boolean = false,
    val loaded: Boolean = false,
    val computers: List<CloudComputer> = emptyList(),
    /** How many Cloud computers an account may have, at an edge from before [agentUse]. 0: there is nothing to make one on. */
    val limit: Int = 0,
    val machines: List<CloudMachine> = emptyList(),
    /** Computers the phone is pairing with now, by id. */
    val connecting: Set<String> = emptySet(),
    /** The cloud providers they are made at; null until read. */
    val providers: AccountProviders? = null,
    /** How the person lets agents use Cloud, as Halterio keeps it. null on an edge from before it, whose [limit] still counts. */
    val agentUse: CloudAgentUse? = null,
    /** Changes to it that Halterio kept. An answer asked for before the last one still has the old numbers. */
    val useSaves: Int = 0,
) {
    /** Halterio kept a change made here. */
    fun saved(use: CloudAgentUse) = copy(agentUse = use, useSaves = useSaves + 1)

    /** What an answer says of it, asked for when [useSaves] was [asked]. null: an edge from before the setting. */
    fun read(use: CloudAgentUse?, asked: Int) = if (asked == useSaves) copy(agentUse = use) else this

    val canAdd: Boolean
        get() = available && limit > 0 && (agentUse != null || computers.size < limit) && (providers?.makesComputers ?: true)
}

/** An agent's sign-in on a computer (`ListAgentAccounts`). */
data class AgentAccountRow(
    val id: String,
    val harness: Harness,
    /** The account's address, or how it is signed in. */
    val label: String,
    val active: Boolean,
)

/**
 * A sign-in under way on a computer (`StartAgentLogin`): the page to open,
 * then either a code from that page to paste back, or a code to type into it.
 */
data class AgentLogin(
    val id: String,
    val url: String,
    /** A device code to enter on the page (Codex); the computer finishes the sign-in by itself once it is entered. */
    val userCode: String? = null,
) {
    /** The page shows a code to paste back into the app. */
    val takesPastedCode: Boolean get() = userCode == null
}

/** The Cloud computer a paired host is, when it is one the phone reaches itself. */
/**
 * Signed in to Halterio. Cloud is the account's: signed out, the phone only
 * knows the computers it paired with, and shows no Cloud at all.
 */
val Workspace.signedIn: Boolean get() = accountCloud != null

fun Workspace.accountComputer(host: Host): CloudComputer? {
    val id = host.cloudComputerId ?: return null
    return accountCloud?.computers?.firstOrNull { it.id == id }
}

/** The host the phone reaches a Cloud computer through, once it paired. */
fun Workspace.cloudHost(computerId: String): Host? = hosts.firstOrNull { it.cloudComputerId == computerId }

/** Computers listed on the Computers tab: a Cloud computer the phone reaches itself has its card in the Cloud section instead. */
val Workspace.listedHosts: List<Host> get() = hosts.filter { !it.isCloudComputer }

// Actions

suspend fun Workspace.refreshAccountCloud() {
    backend?.refreshAccount(this)
}

/** Start or stop one of the account's Cloud computers. */
suspend fun Workspace.accountCloudComputer(action: CloudAction, computerId: String) {
    val backend = backend ?: return
    // Show the step at once; Halterio's answer replaces it.
    accountCloud?.let { cloud ->
        val step = if (action == CloudAction.Start) "starting" else "stopping"
        accountCloud = cloud.copy(computers = cloud.computers.map { if (it.id == computerId) it.copy(state = step, failedAction = null) else it })
    }
    try {
        backend.accountCloudComputer(action, computerId, this)
        cloudErrors = cloudErrors - computerId
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        cloudErrors = cloudErrors + (computerId to (error.message ?: "Halterio couldn’t do that. Try again in a moment."))
    }
    refreshAccountCloud()
}

/** Add a Cloud computer of size `machine` (null: the provider's smallest). Returns what went wrong, if anything. */
suspend fun Workspace.addCloudComputer(machine: String?): String? {
    val backend = backend ?: return null
    return try {
        backend.addCloudComputer(machine, this)
        refreshAccountCloud()
        null
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        error.message ?: "Halterio couldn’t do that. Try again in a moment."
    }
}
