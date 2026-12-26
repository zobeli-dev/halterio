package dev.halterio.android.model

import dev.halterio.android.link.ffi.ChatFamily
import dev.halterio.android.link.ffi.ChatNode
import dev.halterio.android.link.ffi.ChatStatus
import dev.halterio.android.link.ffi.chatFamilies

/**
 * Side chats that need the person reach them (Phase 7 O4). The rules live in
 * `crates/mobile-link/src/side_chats.rs`, shared with the iOS app: which
 * chats leave the list, how a parent is grouped while a side chat waits on an
 * answer, its rollup, its side chats' order and pills, and Stop all.
 */
object SideChats {
    /** Every thread's family, by id. */
    fun families(threads: List<ThreadSummary>): Map<String, ChatFamily> {
        if (threads.isEmpty()) return emptyMap()
        return chatFamilies(threads.map(::node)).associateBy { it.id }
    }

    fun node(thread: ThreadSummary) = ChatNode(
        id = thread.id,
        parentChatId = thread.parentId,
        archived = thread.archived,
        status = status(thread.indicator),
        branch = thread.branch,
        activityMs = thread.updatedAt.toEpochMilli(),
    )

    fun status(indicator: ChatIndicator): ChatStatus = when (indicator) {
        ChatIndicator.Idle -> ChatStatus.IDLE
        ChatIndicator.Working -> ChatStatus.WORKING
        ChatIndicator.AwaitingInput -> ChatStatus.AWAITING_INPUT
        ChatIndicator.Errored -> ChatStatus.ERRORED
        ChatIndicator.Completed -> ChatStatus.COMPLETED
    }

    fun indicator(status: ChatStatus): ChatIndicator = when (status) {
        ChatStatus.IDLE -> ChatIndicator.Idle
        ChatStatus.WORKING -> ChatIndicator.Working
        ChatStatus.AWAITING_INPUT -> ChatIndicator.AwaitingInput
        ChatStatus.ERRORED -> ChatIndicator.Errored
        ChatStatus.COMPLETED -> ChatIndicator.Completed
    }
}

/** What grouping and the Needs you count use (the chat's own status, or Needs you for a blocked side chat). */
val ChatFamily.attentionIndicator: ChatIndicator get() = SideChats.indicator(attention)
