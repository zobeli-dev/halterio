package dev.halterio.android.model

import dev.halterio.android.link.ffi.AccountProviders
import dev.halterio.android.link.ffi.CloudComputerNeed
import dev.halterio.android.link.ffi.CloudConnection
import dev.halterio.android.link.ffi.CloudDisconnect
import dev.halterio.android.link.ffi.CloudMachineUse
import dev.halterio.android.link.ffi.CloudProvider
import dev.halterio.android.link.ffi.CloudProviderSignIn
import dev.halterio.android.link.ffi.CloudProviderSignInStep
import kotlinx.coroutines.CancellationException

// The person's cloud provider accounts on the phone
// (docs/design/cloud-providers.md): where the account's Cloud computers and
// sandboxes are made. The rules and words come from `crates/mobile-link`
// (`AccountProviders`), the same for both apps; it hands over no price and no
// billing page, which the phones don't show. Port of the iOS
// `Model/CloudProviders.swift`.

/** Nothing is connected (not so on an edge from before cloud providers). */
val AccountProviders.nothingConnected: Boolean get() = available && connections.isEmpty()

fun AccountProviders.provider(id: String): CloudProvider? = providers.firstOrNull { it.id == id }

/** Those the account hasn't connected. */
val AccountProviders.others: List<CloudProvider> get() = providers.filter { provider -> connections.none { it.provider == provider.id } }

/** The account's cloud providers, once read; null signed out and on an edge from before them, which shows nothing of them. */
val Workspace.cloudProviders: AccountProviders? get() = accountCloud?.providers?.takeIf { it.available }

/** Cloud has nowhere to run yet: no provider is connected. */
val Workspace.needsCloudProvider: Boolean get() = accountCloud?.providers?.nothingConnected == true

/**
 * Why a new Cloud session has no computer to run on, and the step that helps: connect a provider that makes them,
 * or let Halterio back into the one connected. Null with a Cloud computer in the account.
 */
val Workspace.cloudComputerNeed: CloudComputerNeed? get() = accountCloud?.takeIf { it.computers.isEmpty() }?.providers?.computerNeed

/**
 * No provider that makes Cloud computers is offered to the account, and none of them is left: nothing the person
 * does on a computer helps.
 */
val Workspace.cloudNotOffered: Boolean get() = accountCloud?.takeIf { it.computers.isEmpty() }?.providers?.offersComputers == false

// Actions

/** Connect `provider` with an API key. Returns what went wrong, if anything. */
suspend fun Workspace.connectCloudProvider(provider: String, key: String): String? =
    providerChange { it.connectCloudProvider(provider, key, this) }

/** Start signing in at `provider`: the page to open. */
suspend fun Workspace.startCloudProviderSignIn(provider: String): CloudProviderSignIn =
    (backend ?: throw WorkspaceException("Sign in to Halterio first.")).startCloudProviderSignIn(provider, this)

/** How that sign-in stands; once it landed, with the providers read again. */
suspend fun Workspace.cloudProviderSignInStep(signIn: CloudProviderSignIn): CloudProviderSignInStep {
    val step = backend?.cloudProviderSignInStep(signIn, this) ?: return CloudProviderSignInStep.Waiting
    if (step is CloudProviderSignInStep.Connected) refreshAccountCloud()
    return step
}

/** Make new machines of this kind in another connected account. */
suspend fun Workspace.setCloudMachinePlace(what: CloudMachineUse, connectionId: String): String? =
    providerChange { it.setCloudMachinePlace(what, connectionId, this) }

/**
 * Disconnect a provider. `forget` leaves Halterio's machines in it; without
 * it, an account that still holds some isn't disconnected.
 */
suspend fun Workspace.disconnectCloudProvider(connection: CloudConnection, forget: Boolean): CloudDisconnect {
    val backend = backend ?: throw WorkspaceException("Sign in to Halterio first.")
    val outcome = backend.disconnectCloudProvider(connection, forget, this)
    if (outcome is CloudDisconnect.Done) {
        accountCloud = accountCloud?.copy(providers = outcome.providers)
        refreshAccountCloud()
    }
    return outcome
}

private suspend fun Workspace.providerChange(change: suspend (WorkspaceBackend) -> AccountProviders): String? {
    val backend = backend ?: return null
    return try {
        val providers = change(backend)
        accountCloud = accountCloud?.copy(providers = providers)
        // What runs there may have changed with it.
        refreshAccountCloud()
        null
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        error.message ?: "Halterio couldn’t do that. Try again in a moment."
    }
}
