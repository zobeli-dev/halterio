package dev.halterio.android.model

import dev.halterio.android.link.ffi.CloudComputerCandidate
import dev.halterio.android.link.ffi.CloudComputerStatus
import dev.halterio.android.link.ffi.CloudUnavailable
import dev.halterio.android.link.ffi.cloudComputerStatus
import dev.halterio.android.link.ffi.cloudNotOfferedText
import dev.halterio.android.link.ffi.cloudUnavailableText
import dev.halterio.android.link.ffi.pickCloudComputer

// Cloud on the phone through a paired computer (MC1, docs/design/mobile-app.md
// §4.5a): the computer lists the account's Cloud computers, starts and stops
// them, and places Cloud sessions, all checked against this phone's `cloud`
// scope there. The words and rules both phone apps share come from
// `crates/mobile-link` (`cloudComputerStatus`, `pickCloudComputer`,
// `cloudRefusal`, `cloudUnavailableText`). Port of the iOS `Model/Cloud.swift`.

/** One of the account's Cloud computers, as a paired computer lists it (`CloudComputers`). */
data class CloudComputer(
    /** `cc-…`, what `CloudComputerStart` / `Stop` take. */
    val id: String,
    /** Its engine's device id: what its sessions' rows and calls name. null until the computer is paired with it. */
    val deviceId: String?,
    /** "Cloud computer", "Cloud computer 2", … */
    val name: String,
    /** `default`, `large`, `xlarge`. */
    val machine: String,
    /** `ready`, `stopped`, `starting`, `stopping`, `updating`, `provisioning`, `deleting`, `error`. */
    val state: String,
    val failedAction: String? = null,
) {
    /** Its row's label, and which of Start and Stop it offers (shared rule). */
    val status: CloudComputerStatus by lazy { cloudComputerStatus(state, failedAction) }

    /** "Large" for the bigger sizes; the default size says nothing. */
    val sizeLabel: String?
        get() = when (machine) {
            "large" -> "Large"
            "xlarge" -> "Extra large"
            else -> null
        }
}

/** What a paired computer can do with Cloud for this phone. */
sealed interface CloudAccess {
    /** Not asked yet, or the computer is offline. */
    data object Unknown : CloudAccess

    /** The phone may use Cloud through it (it holds `cloud`, the computer is signed in and has a Cloud computer). */
    data object Available : CloudAccess

    data class Unavailable(override val reason: CloudUnavailable) : CloudAccess

    val isAvailable: Boolean get() = this == Available

    /**
     * A refusal that stays as long as the link does: no `cloud` scope, or a Halterio from before it. Granting
     * the scope or updating the computer closes the link.
     */
    val isFinalRefusal: Boolean
        get() = reason == CloudUnavailable.MISSING_SCOPE || reason == CloudUnavailable.HOST_TOO_OLD

    /** A host that got as far as checking its sign-in or Cloud computers accepted this phone's scope. */
    val scopeGranted: Boolean?
        get() = when {
            isFinalRefusal -> false
            isAvailable || reason == CloudUnavailable.NOT_SIGNED_IN || reason == CloudUnavailable.NO_CLOUD_COMPUTER -> true
            else -> null
        }

    /** Why not, when it can't. */
    val reason: CloudUnavailable? get() = null
}

/** A paired computer's Cloud, as last asked. */
data class CloudState(val access: CloudAccess = CloudAccess.Unknown, val computers: List<CloudComputer> = emptyList()) {
    /**
     * What stands after the computer refused to list them. One that couldn't say (Halterio in trouble for a
     * moment) leaves what was known.
     */
    fun refused(reason: CloudUnavailable): CloudState =
        if (reason == CloudUnavailable.OTHER && access != CloudAccess.Unknown) this else CloudState(CloudAccess.Unavailable(reason))
}

enum class CloudAction { Start, Stop }

/** Paired computer `hostId`'s Cloud. */
fun Workspace.cloud(hostId: String): CloudState = cloudStates[hostId] ?: CloudState()

/** The Cloud computer a session runs on, when it runs on one. */
fun Workspace.cloudComputer(thread: ThreadSummary): CloudComputer? {
    val device = thread.computerId ?: return null
    return cloud(thread.hostId).computers.firstOrNull { it.deviceId == device }
}

/** Where a session runs, for its row and header: the Cloud computer's (or WSL distro's) name, else the paired computer's. */
fun Workspace.placeName(thread: ThreadSummary): String? {
    cloudComputer(thread)?.let { return it.name }
    if (thread.computerId != null) return thread.computerName
    return host(thread.hostId)?.name
}

/** The Cloud computer's name when the session runs on one, which its row marks with the cloud; null on the paired computer or a WSL distro. */
fun Workspace.cloudPlaceName(thread: ThreadSummary): String? =
    if (thread.onCloudComputer) placeName(thread) else null

/** The line where Cloud would be, when it can't be offered through `host` (null when it can). */
fun Workspace.cloudUnavailableLine(host: Host?): String? {
    val line = unavailableThrough(host) ?: return null
    // Whatever the computer says, there is nothing to put right on it.
    return if (cloudNotOffered) cloudNotOfferedText() else line
}

private fun Workspace.unavailableThrough(host: Host?): String? {
    if (host == null) return cloudUnavailableText(CloudUnavailable.NO_COMPUTER_ONLINE, "", phoneName)
    if (!host.link.isOnline) {
        if (hosts.any { it.link.isOnline && cloud(it.id).access.isAvailable }) return null
        return cloudUnavailableText(CloudUnavailable.NO_COMPUTER_ONLINE, host.name, phoneName)
    }
    return when (val access = cloud(host.id).access) {
        CloudAccess.Available -> null
        CloudAccess.Unknown -> "Asking ${host.name} about Cloud…"
        is CloudAccess.Unavailable -> cloudUnavailableText(access.reason, host.name, phoneName)
    }
}

/** The Cloud computer a new Cloud session on `hostId` goes to unless the person picks one: the desktop's rule (HC11). */
fun Workspace.defaultCloudComputer(hostId: String, project: Project?): CloudComputer? {
    val computers = cloud(hostId).computers.filter { it.deviceId != null && it.state != "deleting" }
    val candidates = computers.map { computer ->
        val sessions = threads.filter { it.computerId == computer.deviceId }
        CloudComputerCandidate(
            deviceId = computer.deviceId!!,
            name = computer.name,
            online = computer.status.running,
            running = sessions.count { it.indicator == ChatIndicator.Working }.toUInt(),
            lastUsedMs = sessions.maxOfOrNull { it.updatedAt }?.toEpochMilli(),
            hasRepo = project?.let { p -> sessions.any { it.project.name == p.name } } ?: false,
        )
    }
    val device = pickCloudComputer(candidates, null) ?: return null
    return computers.firstOrNull { it.deviceId == device }
}

// Actions

/** Ask `hostId` for its Cloud computers again. */
suspend fun Workspace.refreshCloud(hostId: String) {
    backend?.refreshCloud(hostId, this)
}

/** Start or stop a Cloud computer through paired computer `hostId`. */
suspend fun Workspace.cloudComputer(action: CloudAction, computerId: String, hostId: String) {
    val backend = backend ?: return
    // Show the step at once; the computer's answer replaces it.
    cloudStates[hostId]?.let { state ->
        if (state.computers.any { it.id == computerId }) {
            val step = if (action == CloudAction.Start) "starting" else "stopping"
            val computers = state.computers.map { if (it.id == computerId) it.copy(state = step, failedAction = null) else it }
            cloudStates = cloudStates + (hostId to state.copy(computers = computers))
        }
    }
    try {
        backend.cloudComputer(action, computerId, hostId, this)
        cloudErrors = cloudErrors - computerId
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        cloudErrors = cloudErrors + (
            computerId to if (action == CloudAction.Start) "Couldn’t start it. Try again in a moment." else "Couldn’t stop it. Try again in a moment."
            )
    }
    refreshCloud(hostId)
}

/** A new session on a Cloud computer through `hostId` (`computerId`: the Cloud computer's device id, null for the default). */
fun Workspace.createCloudThread(
    hostId: String,
    project: Project?,
    branch: String,
    computerId: String?,
    model: ModelChoice,
    access: AccessMode,
    prompt: String,
    staging: Staging? = null,
): String = backend?.createCloudThread(hostId, project, branch, computerId, model, access, prompt, this, staging) ?: ""
