package dev.halterio.android.model

import dev.halterio.android.link.ffi.HiveBugRow
import dev.halterio.android.link.ffi.HiveCrewRow
import dev.halterio.android.link.ffi.HiveMember
import dev.halterio.android.link.ffi.hiveSearchRows

/** One search rule for Sessions, its shelves and the Hive. Each word can match a different field, as on the web. */
internal class SessionFilter(private val hostId: String?, search: String) {
    private val words = if (search.isBlank()) emptyList() else search.trim().lowercase().split(whitespace)
    val hasQuery: Boolean get() = words.isNotEmpty()

    fun includes(thread: ThreadSummary): Boolean = hostId == null || thread.hostId == hostId

    fun matches(thread: ThreadSummary, name: String = thread.title): Boolean {
        if (!includes(thread)) return false
        if (words.isEmpty()) return true
        val pr = thread.pullRequest?.let { "#$it" }.orEmpty()
        val text = "$name\n${thread.project.name}\n${thread.branch.orEmpty()}\n$pr".lowercase()
        return words.all { it in text }
    }

    private companion object {
        val whitespace = Regex("[\\s\\p{Z}]+")
    }
}

/**
 * The full live Hive, prepared once per workspace snapshot when a search needs it.
 * Keep the shared titles, statuses and order even for rows behind “more”.
 */
internal class HiveSearch(rows: List<HiveBugRow>, bugs: List<HiveMember>, threads: List<ThreadSummary>) {
    private val sessions: Map<String, ThreadSummary>
    private val fullRows: List<HiveBugRow>

    init {
        val ids = rows.flatMap { listOf(it.id) + it.threadIds + it.crewIds }.toSet()
        sessions = threads.asSequence().filter { !it.archived && it.id in ids }.associateBy { it.id }
        fullRows = if (rows.any { it.more > 0u }) {
            hiveSearchRows(bugs, Hive.chats(threads), System.currentTimeMillis())
        } else {
            rows
        }
    }

    fun matching(filter: SessionFilter): List<HiveBugRow> {
        fun hit(child: HiveCrewRow): Boolean = sessions[child.id]?.let { filter.matches(it, child.title) } == true
        return fullRows.mapNotNull { row ->
            val lead = sessions[row.id]?.takeIf(filter::includes) ?: return@mapNotNull null
            val conversations = row.threads.filter(::hit)
            val crew = row.crew.filter(::hit)
            if (conversations.isEmpty() && crew.isEmpty() && !filter.matches(lead, row.name)) return@mapNotNull null
            row.copy(threads = conversations, crew = crew, more = 0u)
        }
    }
}

/** A saved list can still be searched while offline. Without one, wait for a computer's answer before suggesting New session. */
internal enum class EmptySessions { NoComputers, Connecting, Offline, NoSessions, Filtered }

internal fun Workspace.emptySessions(filtered: Boolean): EmptySessions = when {
    hosts.isEmpty() -> EmptySessions.NoComputers
    threads.isEmpty() && hosts.none { it.link.isOnline } ->
        if (hosts.any { it.link is LinkState.Connecting }) EmptySessions.Connecting else EmptySessions.Offline
    filtered -> EmptySessions.Filtered
    else -> EmptySessions.NoSessions
}
