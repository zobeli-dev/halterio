package dev.halterio.android.link

import dev.halterio.android.link.ffi.Account
import dev.halterio.android.link.ffi.readCloudUse
import dev.halterio.android.model.AccountCloud
import dev.halterio.android.model.CloudComputer
import dev.halterio.android.model.CloudMachine
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonObject
import java.time.Duration
import java.time.Instant

// The signed-in Halterio account in the live backend (mobile-app.md §4.10):
// the account's computers over the account relay, and its Cloud computers
// through Halterio itself (MC2). Port of the iOS `LiveBackend+Account.swift`;
// the calls the screens make are `LiveBackend`'s own overrides.

/**
 * Sign in (`account`) or out (null). Signed out, the account's computers go,
 * and so do the pairings made through it: its Cloud computers. The caller
 * keeps the [Account] and closes it once it is no longer the backend's.
 */
fun LiveBackend.setAccount(account: Account?) {
    accountPoll?.cancel()
    accountPoll = null
    this.account = account
    // WB-1: computers seen speaking Direct Link before never get plaintext.
    account?.addDlPins(store.dlPins.toList())
    // F3-4: the account lock as this phone pinned it.
    if (store.lockPin.isNotEmpty()) account?.setAccountLockPin(store.lockPin)
    accountDevices = account?.let { saved?.signedIn(it, store.hosts.map { host -> host.id }) }.orEmpty()
    accountAsked = account == null
    cloudPairing.clear()
    cloudPairAttempts.clear()
    if (account == null) {
        accountCloud = null
        workspace?.let { it.sandbox = it.sandbox.copy(account = null) }
        for (host in store.hosts) if (host.cloudComputerId != null) store.remove(host.id)
        saved?.signedOut(store.hosts.map { it.id })
        start()
        connections.values.forEach { it.accountChanged() }
        return
    }
    accountCloud = AccountCloud()
    start()
    publishDevice(account)
    // Cloud through the computers that relay it comes with the account.
    connections.values.forEach { it.accountChanged() }
    accountPoll = scope.launch {
        while (isActive) {
            // Reads are requests to Halterio: none in the background.
            if (appInForeground()) refreshAccount()
            // Every few seconds while a Cloud computer is on its way
            // somewhere, else now and then.
            val busy = cloudPairing.isNotEmpty() || accountCloud?.computers?.any { it.status.busy } == true ||
                (sandboxes as LiveSandboxes).busy
            delay(if (busy) 3_000L else 15_000L)
        }
    }
}

/**
 * Introduce this phone to the account's computers (the account device
 * directory, one-connection-model.md §3): those with remote access on then let
 * it in over Direct Link with no QR code. Best effort: the relay works
 * without it.
 */
fun LiveBackend.publishDevice(account: Account) {
    scope.launch {
        try {
            account.publishDevice(identity.privateKey(), identity.signingSeed(), device.name, device.platform)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            android.util.Log.w("Halterio", "publishing this phone to the account failed", failure)
        }
    }
}

/** The value, or null when the call failed: offline isn't signed out. */
private suspend fun <T> attempt(call: suspend () -> T): T? = try {
    call()
} catch (cancelled: CancellationException) {
    throw cancelled
} catch (failure: Exception) {
    null
}

/** Read the account's computers and Cloud computers again. */
suspend fun LiveBackend.refreshAccount() {
    val account = account ?: return
    val useSaves = accountCloud?.useSaves ?: 0
    val (listed, cloudJson, providers) = coroutineScope {
        val devices = async { attempt { account.computers() } }
        val cloud = async { attempt { account.cloudComputers() } }
        val providers = async { attempt { account.cloudProviders() } }
        val sandboxes = async { (sandboxes as LiveSandboxes).refresh() }
        sandboxes.await()
        Triple(devices.await(), cloud.await(), providers.await())
    }
    // Signed out, or into another account, while asking.
    if (this.account !== account) return
    store.saveLockPin(account.accountLockPin())
    // A read that failed keeps what was known.
    if (listed != null && listed != accountDevices) {
        accountDevices = listed
        saved?.keepAccountDevices(listed)
    }
    if (providers != null && providers != accountCloud?.providers) accountCloud = accountCloud?.copy(providers = providers)
    val list = cloudJson?.let { runCatching { parseJson(it) }.getOrNull() as? JsonObject }?.let(WireCloudComputers::decode)
    if (list != null) {
        // Not said: an edge from before the setting.
        accountCloud = accountCloud?.read(cloudJson?.let(::readCloudUse), useSaves)
        apply(list, account)
    }
    start()
    if (!accountAsked) {
        accountAsked = true
        // Those that waited to hear whether they are online.
        connections.values.filter { it.link == null }.forEach { it.reconnectNow() }
    }
}

private fun LiveBackend.apply(list: WireCloudComputers, account: Account) {
    val cloud = accountCloud ?: AccountCloud()
    val before = cloud.computers.associate { it.id to it.state }
    val computers = list.computers.map { it.model }.filter { it.state != "deleting" }
    accountCloud = cloud.copy(
        loaded = true,
        available = list.available,
        computers = computers,
        limit = list.limit,
        machines = list.machines.map { CloudMachine(it.id, it.vcpu, it.memoryGb) },
        connecting = cloudPairing.toSet(),
    )
    // Without an answer about the account's machines the pairings stay.
    if (!list.saysWhatIsLeft) return

    // A Cloud computer the account no longer has: its pairing goes too.
    val known = list.computers.map { it.id }.toSet()
    for (host in store.hosts) {
        val computer = host.cloudComputerId ?: continue
        if (computer !in known) store.remove(host.id)
    }
    for (computer in computers) {
        if (computer.state != "ready") continue
        val host = store.hosts.firstOrNull { it.cloudComputerId == computer.id }
        if (host == null) {
            pairWithCloudComputer(computer, account)
        } else if (before[computer.id] != "ready") {
            // It just came up: dial it now rather than at the next retry.
            connections[host.id]?.reconnectNow()
        }
    }
}

/**
 * Pair this phone with a running Cloud computer of the account, so it reaches
 * it itself with no other computer online (MC2). Halterio has the computer
 * make a one-time offer; the pairing is Direct Link, end to end, as with a
 * computer the person paired by hand.
 */
private fun LiveBackend.pairWithCloudComputer(computer: CloudComputer, account: Account) {
    if (computer.id in cloudPairing) return
    // One attempt a minute.
    val last = cloudPairAttempts[computer.id]
    if (last != null && Duration.between(last, Instant.now()).seconds <= 60) return
    cloudPairing += computer.id
    cloudPairAttempts[computer.id] = Instant.now()
    accountCloud = accountCloud?.copy(connecting = cloudPairing.toSet())
    scope.launch {
        try {
            val record = account.pairCloudComputer(computer.id, identity.privateKey(), device)
            if (this@pairWithCloudComputer.account === account) {
                refuseShadowing(record.hostId, record.hostKey)
                store.upsert(
                    PairedHost(
                        record.hostId, computer.name, record.hostKey, record.fingerprint, record.addresses, record.scopes,
                        Instant.now(), cloudComputerId = computer.id,
                    ),
                )
                workspace?.let { it.cloudErrors = it.cloudErrors - computer.id }
                start()
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            if (this@pairWithCloudComputer.account === account) {
                workspace?.let { it.cloudErrors = it.cloudErrors + (computer.id to "Couldn’t connect to it. Trying again in a minute.") }
            }
        } finally {
            cloudPairing -= computer.id
            accountCloud = accountCloud?.copy(connecting = cloudPairing.toSet())
            scheduleRebuild()
        }
    }
}
