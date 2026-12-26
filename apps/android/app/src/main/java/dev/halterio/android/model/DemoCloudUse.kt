package dev.halterio.android.model

import dev.halterio.android.link.ffi.CloudAgentUse
import dev.halterio.android.link.ffi.CloudUseSetting
import dev.halterio.android.link.ffi.cloudAgentMaximumText
import dev.halterio.android.link.ffi.cloudUseWith

/**
 * The demo's "How agents use Cloud", the same as the iOS demo's: the setting,
 * how many of the demo's machines run (all of them in Boat), and Halterio's
 * warning about them.
 */
class DemoCloudUse(state: State) {
    /** How the account has it when the demo starts (`demoUse`). */
    enum class State {
        /** The defaults. */
        Usual,
        /** Warns from 3 machines. */
        Warning,
        /** Agents run at most 3 at once. */
        Max,
        /** Idle machines are never stopped, and no warning. */
        Never,
        /** An edge from before the setting, with its limits. */
        Old;

        companion object {
            fun of(name: String?): State? = entries.firstOrNull { it.name.equals(name, ignoreCase = true) }
        }
    }

    /** null at an older edge. */
    private var setting: CloudAgentUse? = if (state == State.Old) null else CloudAgentUse(
        maxRunning = if (state == State.Max) 3u else null,
        warnAt = when (state) {
            State.Never -> null
            State.Warning -> 3u
            else -> 8u
        },
        computerIdleMinutes = if (state == State.Never) null else 30u,
        sandboxIdleMinutes = if (state == State.Never) null else 15u,
        deleteStoppedDays = 7u, running = 0u, warning = null, note = null,
    )

    fun set(field: CloudUseSetting, value: UInt?, workspace: Workspace): CloudAgentUse? {
        setting = setting?.let { cloudUseWith(it, field, value) }
        publish(workspace)
        return workspace.accountCloud?.agentUse
    }

    /** Say what runs now, as Halterio's lists do. */
    fun publish(workspace: Workspace) {
        val cloud = workspace.accountCloud ?: return
        val sandboxes = running(workspace)
        val count = (sandboxes + cloud.computers.count { it.status.running || it.status.busy }).toUInt()
        val now = setting?.let { set ->
            val warnAt = set.warnAt
            val one = count == 1u
            set.copy(
                running = count,
                warning = if (warnAt == null || count < warnAt) null else {
                    "$count ${if (one) "machine is" else "machines are"} running in your Boat account. Boat bills you for ${if (one) "it" else "each one"}."
                },
                note = listOfNotNull(
                    "Your Boat account stops every machine after a while. Halterio keeps putting that off, but can’t rule it out."
                        .takeIf { set.computerIdleMinutes == null || set.sandboxIdleMinutes == null },
                    "Boat deletes a stopped machine after 14 days.".takeIf { (set.deleteStoppedDays ?: UInt.MAX_VALUE) > 14u },
                ).joinToString(" ").ifEmpty { null },
            )
        }
        workspace.accountCloud = cloud.read(now, cloud.useSaves)
        val account = workspace.sandbox.account ?: return
        workspace.sandbox = workspace.sandbox.copy(
            account = account.copy(
                agentUse = now, running = sandboxes.toUInt(),
                limit = if (now == null) DemoSandbox.LIMIT else 1000u,
                sessionLimit = if (now == null) DemoSandbox.SESSION_LIMIT else 1000u,
            ),
        )
    }

    /** Why agents' machines don't start: they run as many as the person lets them. */
    fun refusal(workspace: Workspace): String? {
        val most = setting?.maxRunning ?: return null
        return if (running(workspace) < most.toInt()) null else cloudAgentMaximumText(most)
    }

    private fun running(workspace: Workspace): Int =
        workspace.sandbox.account?.sandboxes.orEmpty().count { it.state in setOf("ready", "starting", "provisioning") }
}
