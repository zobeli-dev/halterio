package dev.halterio.android.link

import dev.halterio.android.link.ffi.handoffDisplay
import dev.halterio.android.link.ffi.isHiveKickoff
import dev.halterio.android.link.ffi.SandboxToolInput
import dev.halterio.android.link.ffi.sandboxTool
import dev.halterio.android.model.SandboxToolLine
import dev.halterio.android.model.HiveProposal
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DiffFile
import dev.halterio.android.model.DiffLine
import dev.halterio.android.model.Harness
import dev.halterio.android.model.LinkPath
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.ToolLine
import dev.halterio.android.model.Attachments
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import java.time.Instant

/** Wire data → screen models. Pure, so it is tested without a host. */
object LiveMapping {
    // Catalog words

    fun harness(id: String): Harness = Harness.of(id)

    /** `SandboxLevel` + `autoApprove` → the composer's access words. */
    fun access(sandbox: String): AccessMode = when (sandbox) {
        "read-only" -> AccessMode.ReadOnly
        "danger-full-access" -> AccessMode.FullAccess
        else -> AccessMode.AcceptEdits
    }

    fun sandbox(access: AccessMode): Pair<String, Boolean> = when (access) {
        AccessMode.ReadOnly -> "read-only" to false
        AccessMode.AcceptEdits -> "workspace-write" to true
        AccessMode.FullAccess -> "danger-full-access" to true
    }

    /** Unread finished turns surface as Needs you (`ChatIndicator::Completed`). */
    fun indicator(session: WireSession?, chat: WireChat): ChatIndicator = when (session?.status) {
        "working" -> ChatIndicator.Working
        "awaitingInput" -> ChatIndicator.AwaitingInput
        "errored" -> ChatIndicator.Errored
        else -> {
            val finished = session?.lastTurnFinishedAt
            if (finished != null && finished > (chat.lastSeenAt ?: Instant.MIN)) ChatIndicator.Completed else ChatIndicator.Idle
        }
    }

    fun linkPath(address: String): LinkPath {
        // A full URL is a public address (a Cloud computer's `wss://…`).
        if (address.startsWith("wss://") || address.startsWith("ws://")) return LinkPath.Internet
        val host = address.split(":").dropLast(1).joinToString(":").trim('[', ']')
        if (host == "127.0.0.1" || host == "localhost" || host == "::1") return LinkPath.Loopback
        val octets = host.split(".").mapNotNull { it.toIntOrNull() }
        if (octets.size == 4 && octets[0] == 100 && octets[1] in 64..127) return LinkPath.Tailnet
        if (host.startsWith("fd7a:115c:a1e0") || host.endsWith(".ts.net")) return LinkPath.Tailnet
        return LinkPath.Lan
    }

    // Transcript

    /**
     * Engine entries → the transcript rows the session screen draws. Tool
     * parts in a row become one activity rail; reasoning stays on the host.
     */
    fun transcript(entries: List<WireEntry>): List<TranscriptEntry> {
        val rows = mutableListOf<TranscriptEntry>()
        for (entry in entries) {
            when (entry.role) {
                "user" -> {
                    val text = entry.parts.filter { it.kind == "text" }.mapNotNull { it.text }.joinToString("\n")
                    if (isHiveKickoff(text)) {
                        rows += TranscriptEntry.Kickoff(entry.id)
                    } else if (text.isNotEmpty()) {
                        // Handed to a bug from another session (H16): "From <title>" over the body, not the header.
                        // The attachment trailer becomes chips; image parts join them (the web's rows.ts).
                        val split = Attachments.split(text)
                        val images = entry.parts.filter { it.kind == "image" }.mapNotNull { it.path }.filter { it !in split.paths }
                        rows += TranscriptEntry.User(entry.id, handoffDisplay(split.text) ?: split.text, split.paths + images)
                    }
                }
                "system" -> {
                    // A bug proposes a bug (asked for with `knownParts`).
                    for (part in entry.parts) {
                        if (part.kind != "hiveProposal") continue
                        val name = part.name?.takeIf { it.isNotEmpty() } ?: continue
                        rows += TranscriptEntry.HiveProposal(
                            "${entry.id}/${part.id}",
                            HiveProposal(name, part.purpose, part.species, part.spaceIds, part.githubRepos),
                        )
                    }
                }
                "assistant" -> {
                    var tools = mutableListOf<ToolLine>()
                    var toolsId = ""
                    fun flush() {
                        if (tools.isNotEmpty()) rows += TranscriptEntry.Tools(toolsId, tools)
                        tools = mutableListOf()
                    }
                    for (part in entry.parts) {
                        when (part.kind) {
                            "tool" -> {
                                if (tools.isEmpty()) toolsId = "${entry.id}/${part.id}"
                                toolLine(part, entry)?.let { tools += it }
                            }
                            "text" -> {
                                flush()
                                if (!part.text.isNullOrEmpty()) rows += TranscriptEntry.Assistant("${entry.id}/${part.id}", part.text)
                            }
                            "error" -> {
                                flush()
                                rows += TranscriptEntry.Assistant("${entry.id}/${part.id}", "**Error:** ${part.message ?: "the run failed"}")
                            }
                            "html" -> {
                                // Pages need a web view and a file read, which this app doesn't have yet.
                                flush()
                                rows += TranscriptEntry.Assistant(
                                    "${entry.id}/${part.id}",
                                    "Page: ${part.name ?: "untitled"}. Open it on a computer.",
                                )
                            }
                        }
                    }
                    flush()
                }
            }
        }
        return rows
    }

    /**
     * The tool line a working session's row shows: the last line of the
     * transcript's last row when that row is tools, the same as
     * `transcript(entries).lastOrNull()`, read back from the end without
     * mapping the rest (no Rust calls, no rows).
     */
    fun activity(entries: List<WireEntry>): ToolLine? {
        for (entry in entries.asReversed()) {
            when (entry.role) {
                // Any text makes a row (the message, or a Hive kickoff).
                "user" -> {
                    val text = entry.parts.filter { it.kind == "text" }.mapNotNull { it.text }.joinToString("\n")
                    if (text.isNotEmpty()) return null
                }
                "system" -> if (entry.parts.any { it.kind == "hiveProposal" && !it.name.isNullOrEmpty() }) return null
                "assistant" -> for (part in entry.parts.asReversed()) {
                    when (part.kind) {
                        "tool" -> toolLine(part)?.let { return it }
                        "text" -> if (!part.text.isNullOrEmpty()) return null
                        "error", "html" -> return null
                    }
                }
            }
        }
        return null
    }

    /** `entry`: the message the part is in, which a sandbox run is matched by. */
    fun toolLine(part: WirePart, entry: WireEntry? = null): ToolLine? {
        val call = part.call ?: return null
        // The `halterio` server's sandbox tools read as what they do (§10.6).
        if (call.kind == "mcp" || call.kind == "unknown" || call.name?.startsWith("mcp__halterio__") == true) {
            val chip = sandboxTool(
                call.kind, call.server, call.tool, call.name,
                call.input ?: SandboxToolInput(null, null, false, null, null, null, false),
            )
            if (chip != null) {
                val messageId = entry?.id ?: ""
                return ToolLine(
                    part.id, ToolLine.Verb.Sandbox, chip.detail, failed = part.isError,
                    sandbox = SandboxToolLine(
                        chip.tool, chip.detail, chip.command, messageId, entry?.createdAt ?: 0, part.isError, "$messageId/${part.id}",
                        sandbox = chip.sandbox,
                    ),
                )
            }
        }
        val additions = part.diffStats?.sumOf { it.additions } ?: 0
        val deletions = part.diffStats?.sumOf { it.deletions } ?: 0
        val (verb, subject) = when (call.kind) {
            "exec" -> ToolLine.Verb.Ran to (call.command ?: "command")
            "readFile" -> ToolLine.Verb.Read to (call.path ?: "file")
            "writeFile", "editFile", "applyPatch" -> ToolLine.Verb.Edited to (call.path ?: part.diffStats?.firstOrNull()?.path ?: "files")
            "search", "glob" -> ToolLine.Verb.Searched to (call.pattern ?: "")
            "webFetch" -> ToolLine.Verb.Read to (call.url ?: "page")
            "webSearch" -> ToolLine.Verb.Searched to (call.query ?: "the web")
            "todo" -> return null
            "mcp" -> ToolLine.Verb.Ran to listOfNotNull(call.server, call.tool).joinToString(".")
            else -> ToolLine.Verb.Ran to (call.name ?: call.kind)
        }
        return ToolLine(part.id, verb, subject, part.output, additions, deletions, part.isError)
    }

    /** The open question the agent is waiting on: the last unresolved `input` part. */
    fun pendingRequest(entries: List<WireEntry>, harness: Harness): PendingRequest? {
        for (entry in entries.asReversed()) {
            for (part in entry.parts.asReversed()) {
                if (part.kind != "input" || part.resolved) continue
                val requestId = part.requestId ?: continue
                val question = part.questions?.firstOrNull() ?: continue
                val prompt = if (question.header.isEmpty()) question.question else "${question.header}: ${question.question}"
                val lowered = question.options.map { it.lowercase() }
                val permission = lowered.any { it.startsWith("allow") || it.startsWith("approve") || it == "yes" } &&
                    lowered.any { it.startsWith("deny") || it.startsWith("reject") || it == "no" }
                return PendingRequest(
                    id = requestId,
                    harness = harness,
                    kind = if (permission) PendingRequest.Kind.Permission(question.question) else PendingRequest.Kind.Question(prompt, question.options),
                    questionId = question.id,
                    options = question.options,
                )
            }
        }
        return null
    }

    /** The host's option label for a phone decision on a permission prompt. */
    fun label(decision: Workspace.Decision, options: List<String>): String? {
        val lowered = options.map { it.lowercase() }
        fun first(match: (String) -> Boolean): String? = lowered.indexOfFirst(match).takeIf { it >= 0 }?.let { options[it] }
        val allowish = { s: String -> s.startsWith("allow") || s.startsWith("approve") || s == "yes" }
        return when (decision) {
            is Workspace.Decision.Answer -> decision.label
            Workspace.Decision.Deny -> first { it.startsWith("deny") || it.startsWith("reject") || it == "no" }
            Workspace.Decision.AllowForThread ->
                first { (it.startsWith("allow") || it.startsWith("approve")) && ("session" in it || "always" in it || "thread" in it) }
                    ?: first(allowish)
            Workspace.Decision.Allow ->
                first { allowish(it) && "session" !in it && "always" !in it } ?: first(allowish)
        }
    }

    // Diffs

    private val metadataPrefixes = listOf("index ", "--- ", "+++ ", "new file", "deleted file", "similarity", "rename ")

    /** A unified `git diff` patch → per-file hunks for the Changes sheet. */
    fun diffFiles(patch: String, summaries: List<WireCheckoutDiff.File>): List<DiffFile> {
        val files = mutableListOf<DiffFile>()
        var path: String? = null
        var adds = 0
        var dels = 0
        var lines = mutableListOf<DiffLine>()
        var status = DiffFile.Status.Modified
        var oldLine = 0
        var newLine = 0
        fun flush() {
            path?.let { files += DiffFile(it, adds, dels, lines, status) }
        }
        for (line in patch.split("\n")) {
            when {
                line.startsWith("diff --git ") -> {
                    flush()
                    val p = line.substringAfterLast(" b/", line)
                    val summary = summaries.firstOrNull { it.path == p }
                    path = p
                    adds = summary?.additions ?: 0
                    dels = summary?.deletions ?: 0
                    lines = mutableListOf()
                    status = DiffFile.Status.Modified
                }
                path != null && lines.isEmpty() && DiffFile.Status.ofPatchHeader(line) != null ->
                    status = DiffFile.Status.ofPatchHeader(line) ?: status
                line.startsWith("@@") -> {
                    // @@ -a,b +c,d @@
                    val numbers = line.split(" ").drop(1).take(2)
                    oldLine = numbers.getOrNull(0)?.drop(1)?.split(",")?.firstOrNull()?.toIntOrNull() ?: 0
                    newLine = numbers.getOrNull(1)?.drop(1)?.split(",")?.firstOrNull()?.toIntOrNull() ?: 0
                    if (path != null) lines += DiffLine(DiffLine.Kind.Hunk, null, line)
                }
                path != null && !(lines.isEmpty() && metadataPrefixes.any { line.startsWith(it) }) -> when {
                    line.startsWith("+") -> lines += DiffLine(DiffLine.Kind.Added, newLine++, line)
                    line.startsWith("-") -> lines += DiffLine(DiffLine.Kind.Removed, oldLine++, line)
                    line.startsWith(" ") -> {
                        lines += DiffLine(DiffLine.Kind.Context, newLine, line)
                        oldLine++
                        newLine++
                    }
                }
            }
        }
        flush()
        // Files the patch left out (binary, truncated) still show their counts.
        for (summary in summaries) {
            if (files.none { it.path == summary.path }) files += DiffFile(summary.path, summary.additions, summary.deletions, emptyList())
        }
        return files
    }
}
