package dev.halterio.android.model

import dev.halterio.android.link.ffi.CloudAgentUse
import dev.halterio.android.link.ffi.CloudUseSetting
import dev.halterio.android.link.ffi.cloudUseWith
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.withContext

// How agents use Cloud (docs/design/cloud-providers.md §5): the most machines
// agents may run, when to warn, and when idle machines stop. Halterio keeps it
// for the account, so a change here holds in every app. The words and choices
// come from `crates/mobile-link` (`cloudUsePage`), the same for both apps.
// Port of the iOS `Model/CloudAgentUse.swift`.

/** What was changed on this phone and isn't answered yet. */
data class CloudUseEdits(
    /** Shown at once, put back when Halterio says no. A null value: no maximum, or never. */
    val unsaved: Map<CloudUseSetting, UInt?> = emptyMap(),
    /** Of those, the ones not sent yet. */
    val queued: List<CloudUseSetting> = emptyList(),
    val saving: Boolean = false,
    /** What the last change said went wrong. */
    val error: String? = null,
)

/**
 * How agents use Cloud as it is shown: Halterio's answer, with what was changed
 * here. null without Cloud and on an edge from before the setting, which has
 * limits instead.
 */
val Workspace.cloudUse: CloudAgentUse?
    get() {
        val use = accountCloud?.takeIf { it.available }?.agentUse ?: return null
        return cloudUseEdits.unsaved.entries.fold(use) { set, (setting, value) -> cloudUseWith(set, setting, value) }
    }

/**
 * Change one thing (null: no maximum, or never). One call at a time, so the
 * last change made is the one kept; a call made while another saves returns at
 * once and that one sends it. It saves to the end when its screen closes.
 */
suspend fun Workspace.setCloudUse(setting: CloudUseSetting, value: UInt?) {
    val backend = backend ?: return
    val shown = cloudUse ?: return
    if (cloudUseWith(shown, setting, value) == shown) return
    val edits = cloudUseEdits
    cloudUseEdits = CloudUseEdits(edits.unsaved + (setting to value), edits.queued - setting + setting, saving = true)
    if (!edits.saving) withContext(NonCancellable) { saveCloudUse(backend) }
}

private suspend fun Workspace.saveCloudUse(backend: WorkspaceBackend) {
    while (true) {
        val setting = cloudUseEdits.queued.firstOrNull() ?: break
        val was = accountCloud?.agentUse ?: break
        cloudUseEdits = cloudUseEdits.copy(queued = cloudUseEdits.queued.drop(1))
        try {
            val set = backend.setCloudUse(was, setting, cloudUseEdits.unsaved[setting], this)
            accountCloud = accountCloud?.saved(set)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            // Signed out meanwhile: nothing to say it under.
            if (accountCloud != null) cloudUseEdits = cloudUseEdits.copy(error = error.message ?: "Halterio couldn’t do that. Try again in a moment.")
        }
        // Changed again meanwhile: that one is still to be sent.
        if (setting !in cloudUseEdits.queued) cloudUseEdits = cloudUseEdits.copy(unsaved = cloudUseEdits.unsaved - setting)
    }
    cloudUseEdits = cloudUseEdits.copy(saving = false)
    // What runs, and the warning, by the new numbers.
    refreshAccountCloud()
}
