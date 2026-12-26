package dev.halterio.android.model

/**
 * The sidebar's attention groups, ported from `halterio_proto::view`
 * (`AttentionGroup`, `attention_group`). Declaration order is urgency order.
 */
enum class AttentionGroup(val label: String) {
    /** Asking for input, failed, or finished and not seen yet. */
    NeedsYou("Needs you"),
    Running("Running"),

    /** Everything else. */
    Recent("Recent");

    companion object {
        fun of(indicator: ChatIndicator): AttentionGroup = when (indicator) {
            ChatIndicator.AwaitingInput, ChatIndicator.Errored, ChatIndicator.Completed -> NeedsYou
            ChatIndicator.Working -> Running
            ChatIndicator.Idle -> Recent
        }

        /**
         * The open row stays in the group it was drawn in: it may move up to a
         * more urgent group, never down, until another row is opened.
         */
        fun of(indicator: ChatIndicator, held: AttentionGroup?): AttentionGroup {
            val current = of(indicator)
            return if (held != null && held < current) held else current
        }
    }
}

/** How the session list is grouped (the desktop's View → Organize). */
enum class Organization(val label: String) {
    Attention("By attention"),
    Project("By project"),
    Computer("By computer"),
}

data class ThreadSection(
    val id: String,
    val title: String,
    val group: AttentionGroup?,
    val threads: List<ThreadSummary>,
)

object ThreadSections {
    /** Rows by recency, id as the tiebreak (`view::sort_active`). */
    val recency: Comparator<ThreadSummary> =
        compareByDescending<ThreadSummary> { it.updatedAt }.thenBy { it.id }

    /** Groups in urgency (or name) order; rows by recency inside a group. */
    fun make(
        threads: List<ThreadSummary>,
        organization: Organization,
        hosts: List<Host>,
        held: Map<String, AttentionGroup> = emptyMap(),
        /** Status as attention sees it (a parent with a blocked side chat needs you). */
        attention: Map<String, ChatIndicator> = emptyMap(),
    ): List<ThreadSection> {
        val sorted = threads.filter { !it.archived }.sortedWith(recency)
        return when (organization) {
            Organization.Attention -> {
                val grouped = sorted.groupBy { AttentionGroup.of(attention[it.id] ?: it.indicator, held[it.id]) }
                AttentionGroup.entries.mapNotNull { group ->
                    val rows = grouped[group].orEmpty()
                    if (rows.isEmpty()) null else ThreadSection("attention-${group.ordinal}", group.label, group, rows)
                }
            }
            Organization.Project -> {
                val grouped = sorted.groupBy { it.project.name }
                grouped.keys.sorted().map { ThreadSection("project-$it", it, null, grouped.getValue(it)) }
            }
            Organization.Computer -> {
                val grouped = sorted.groupBy { it.hostId }
                hosts.mapNotNull { host ->
                    val rows = grouped[host.id].orEmpty()
                    if (rows.isEmpty()) null else ThreadSection("computer-${host.id}", host.name, null, rows)
                }
            }
        }
    }
}
