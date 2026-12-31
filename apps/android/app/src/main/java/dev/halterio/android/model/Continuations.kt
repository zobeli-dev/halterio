package dev.halterio.android.model

import dev.halterio.android.link.ffi.ContinuationLines
import dev.halterio.android.link.ffi.ContinuationNode
import dev.halterio.android.link.ffi.continuationLines

/**
 * A session that went on as a new one on another computer (DAN-130). What its
 * screen says (the header's "Continued from Mac mini", the More menu's rows to
 * the other end) is `crates/mobile-link/src/continuation.rs`, shared with the
 * iOS app.
 */
fun Workspace.continuation(threadId: String): ContinuationLines? {
    // Most sessions have no link, so only the ends of one cross over.
    val ends = threads.flatMap { listOfNotNull(it.continuedFrom, it.continuedTo) }.map { it.chatId }.toSet()
    if (ends.isEmpty()) return null
    val nodes = threads.filter { it.continuedFrom != null || it.continuedTo != null || it.id in ends }
    if (nodes.none { it.id == threadId }) return null
    return continuationLines(
        nodes.map { ContinuationNode(it.id, it.title, placeName(it), it.continuedFrom, it.continuedTo) },
    ).firstOrNull { it.id == threadId }
}
