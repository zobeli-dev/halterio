package dev.halterio.android.link

import dev.halterio.android.link.ffi.ContinuationLink
import dev.halterio.android.link.ffi.SandboxToolInput
import dev.halterio.android.model.AgentAccountRow
import dev.halterio.android.model.CloudComputer
import dev.halterio.android.model.RequestOptionDetail
import dev.halterio.android.model.RequestQuestion
import kotlinx.serialization.json.JsonObject
import java.time.Instant

// Mirrors of the engine's RPC payloads, as sampled from a real engine
// (`WatchSpaces`, `WatchChats`, `WatchSessions`, `WatchDocMessages`, …).
// Every field tolerates absence, like the Rust side's `#[serde(default)]`.

data class WireSpace(
    val id: String,
    val deviceId: String,
    val path: String,
    val name: String?,
    val githubRepo: String?,
    val deleted: Boolean,
) {
    /** A project without a name is its folder's: the computer's path, which may be a Windows one (`D:\Git\app`). */
    val displayName: String
        get() = name?.takeIf { it.isNotEmpty() } ?: dev.halterio.android.model.RemotePath.name(path).ifEmpty { path }

    companion object {
        fun decode(o: JsonObject): WireSpace? = o.str("id")?.let {
            WireSpace(it, o.str("deviceId", ""), o.str("path", ""), o.str("name"), o.str("githubRepo"), o.str("deletedAt") != null)
        }
    }
}

data class WireChatConfig(
    val harness: String,
    val model: String?,
    val reasoning: String?,
    val sandbox: String,
    /** Option selections (`fastMode`, `ultracode`, `contextWindow`, `serviceTier`, …), passed back on each run. */
    val modelOptions: Map<String, String> = emptyMap(),
) {
    companion object {
        fun decode(o: JsonObject) = WireChatConfig(
            o.str("harness", "claude-code"), o.str("model"), o.str("reasoning"), o.str("sandbox", "workspace-write"),
            dev.halterio.android.model.ModelPicker.stringOptions(o.obj("modelOptions")),
        )
    }
}

data class WireChat(
    val id: String,
    val deviceId: String,
    val title: String,
    val archived: Boolean,
    val cwd: String?,
    val branch: String?,
    val checkoutId: String?,
    val config: WireChatConfig?,
    val lastMessagePreview: String?,
    val lastMessageAt: Instant?,
    val createdAt: Instant?,
    val lastSeenAt: Instant?,
    val spaceId: String?,
    val parentChatId: String?,
    val continuedFrom: ContinuationLink?,
    val continuedTo: ContinuationLink?,
) {
    companion object {
        fun decode(o: JsonObject): WireChat? = o.str("id")?.let {
            WireChat(
                id = it, deviceId = o.str("deviceId", ""), title = o.str("title", ""), archived = o.bool("archived", false),
                cwd = o.str("cwd"), branch = o.str("branch"), checkoutId = o.str("checkoutId"),
                config = o.obj("config")?.let(WireChatConfig::decode), lastMessagePreview = o.str("lastMessagePreview"),
                lastMessageAt = o.date("lastMessageAt"), createdAt = o.date("createdAt"), lastSeenAt = o.date("lastSeenAt"),
                spaceId = o.str("spaceId"), parentChatId = o.str("parentChatId"),
                continuedFrom = link(o.obj("continuedFrom")), continuedTo = link(o.obj("continuedTo")),
            )
        }

        /** One end of a continuation (`ChatLink`, crates/proto/src/entities.rs). One that can't be read costs the link, not the session. */
        private fun link(o: JsonObject?): ContinuationLink? {
            val chatId = o?.str("chatId") ?: return null
            val at = o.date("at") ?: return null
            return ContinuationLink(chatId, o.str("deviceName", ""), o.str("title", ""), at.toEpochMilli(), dismissed = o.str("dismissedAt") != null)
        }
    }
}

data class WireSession(
    val chatId: String,
    val deviceId: String,
    /** `idle`, `working`, `awaitingInput`, `errored`. */
    val status: String,
    val updatedAt: Instant?,
    val lastTurnFinishedAt: Instant?,
) {
    companion object {
        fun decode(o: JsonObject): WireSession? = o.str("chatId")?.let {
            WireSession(it, o.str("deviceId", ""), o.str("status", "idle"), o.date("updatedAt"), o.obj("lastTurnOutcome")?.date("finishedAt"))
        }
    }
}

data class WireDevice(
    val id: String,
    val name: String,
    val platform: String,
    /**
     * `relayed-device`: the host reaches it for this phone (a WSL distro, or
     * with `cloud-computer` one of its Cloud computers, MC1).
     */
    val capabilities: List<String> = emptyList(),
    val lastSeenAt: Instant? = null,
) {
    val isRelayed: Boolean get() = "relayed-device" in capabilities
    val isCloudComputer: Boolean get() = "cloud-computer" in capabilities

    companion object {
        fun decode(o: JsonObject): WireDevice? = o.str("id")?.let {
            WireDevice(it, o.str("name", ""), o.str("platform", ""), o.strings("capabilities"), o.date("lastSeenAt"))
        }
    }
}

/**
 * `CloudComputers` (MC1): the account's Cloud computers, through a paired
 * computer. `available` is false when that computer isn't signed in. From
 * Halterio itself (the signed-in account, MC2) it also says how many an
 * account may have (`limit`), at an edge that doesn't say how agents use Cloud
 * (`readCloudUse`), and the sizes a new one may have (`machines`).
 */
data class WireCloudComputers(
    val computers: List<Computer>,
    val available: Boolean,
    val limit: Int = 0,
    val machines: List<Machine> = emptyList(),
    /** From Halterio itself: no cloud provider is connected and no Cloud computer is left, so one the phone still knows is gone. */
    val nothingLeft: Boolean = false,
) {
    /** It says which Cloud computers the account has, if only that it has none. An edge without Cloud says nothing about them. */
    val saysWhatIsLeft: Boolean get() = available || nothingLeft

    data class Machine(val id: String, val vcpu: Int, val memoryGb: Int) {
        companion object {
            fun decode(o: JsonObject): Machine? = o.str("id")?.let { Machine(it, o.int("vcpu", 0), o.int("memoryGb", 0)) }
        }
    }

    data class Computer(
        val id: String,
        val name: String,
        val state: String,
        val machine: String,
        val deviceId: String?,
        val failedAction: String?,
    ) {
        val model: CloudComputer get() = CloudComputer(id, deviceId, name, machine, state, failedAction)

        companion object {
            fun decode(o: JsonObject): Computer? = o.str("id")?.let {
                Computer(
                    it, o.str("name", "Cloud computer"), o.str("state", "stopped"), o.str("machine", "default"),
                    o.str("deviceId"), o.str("failedAction"),
                )
            }
        }
    }

    companion object {
        fun decode(o: JsonObject) = WireCloudComputers(
            o.objects("computers").mapNotNull(Computer::decode), o.bool("available", false),
            o.int("limit", 0), o.objects("machines").mapNotNull(Machine::decode), o.bool("nothingLeft", false),
        )
    }
}

/**
 * `AgentAccountsSnapshot` (`ListAgentAccounts` and the sign-in calls'
 * replies): who each agent is signed in as on a computer.
 */
data class WireAgentAccounts(val accounts: List<Account>) {
    data class Account(
        val id: String,
        val harness: String,
        val email: String?,
        val displayName: String?,
        val planLabel: String?,
        val active: Boolean,
    ) {
        val model: AgentAccountRow
            get() = AgentAccountRow(
                id, LiveMapping.harness(harness),
                listOfNotNull(email ?: displayName, planLabel).filter { it.isNotEmpty() }.joinToString(" · "),
                active,
            )

        companion object {
            fun decode(o: JsonObject): Account? = o.str("id")?.let {
                Account(it, o.str("harness", ""), o.str("email"), o.str("displayName"), o.str("planLabel"), o.bool("active", false))
            }
        }
    }

    companion object {
        fun decode(o: JsonObject) = WireAgentAccounts(o.objects("accounts").mapNotNull(Account::decode))
    }
}

/** `AgentLoginStart`: a sign-in under way on a computer. */
data class WireAgentLogin(val loginId: String, val url: String, val mode: String, val pasteUrl: String?, val userCode: String?) {
    /**
     * The page to open on the phone. A sign-in that expects a loopback
     * callback on the computer can't finish in a phone's browser: its paste
     * page is the one that works from anywhere.
     */
    val page: String get() = if (mode == "browser") pasteUrl ?: url else url

    companion object {
        fun decode(o: JsonObject): WireAgentLogin? = o.str("loginId")?.let {
            WireAgentLogin(it, o.str("url", ""), o.str("mode", "browser"), o.str("pasteUrl"), o.str("userCode"))
        }
    }
}

/** `AgentLoginPoll`. */
data class WireAgentLoginPoll(val status: String, val message: String?) {
    companion object {
        fun decode(o: JsonObject) = WireAgentLoginPoll(o.str("status", "pending"), o.str("message"))
    }
}

/**
 * `Mutate createChat {cloud: true}`'s reply: where the computer placed the
 * session, and the worktree its first run creates (`CloudChatPlacement`).
 */
data class WireCloudPlacement(
    val deviceId: String,
    val cwd: String?,
    /** Sent back as is in the first run's `worktree`. */
    val worktree: JsonObject?,
    /** The project it runs in on the Cloud computer; null when it has none. */
    val spaceId: String? = null,
) {
    companion object {
        fun decode(json: String): WireCloudPlacement? {
            val o = runCatching { parseJson(json) }.getOrNull() as? JsonObject ?: return null
            val device = o.str("deviceId") ?: return null
            return WireCloudPlacement(device, o.str("cwd"), o.obj("worktree"), o.str("spaceId"))
        }
    }
}

data class WireDiffStat(val checkoutId: String, val cwd: String, val additions: Int, val deletions: Int) {
    companion object {
        fun decode(o: JsonObject): WireDiffStat? = o.str("checkoutId")?.let {
            WireDiffStat(it, o.str("cwd", ""), o.int("additions", 0), o.int("deletions", 0))
        }
    }
}

data class WireHarness(
    val id: String,
    val name: String,
    val installed: Boolean,
    val enabled: Boolean,
    val reasoningLevels: List<String>,
    /** Holds Read only at the agent level; absent (false) from older engines. */
    val enforcesSandbox: Boolean = false,
) {
    companion object {
        fun decode(o: JsonObject): WireHarness? = o.str("id")?.let {
            WireHarness(
                it, o.str("name", it), o.bool("installed", true), o.bool("enabled", true), o.strings("reasoningLevels"),
                o.bool("enforcesSandbox", false),
            )
        }
    }
}

/** `CheckoutChangeRequestStatus`: the PR resolved for one checkout. */
data class WireCheckoutChangeRequest(val checkoutId: String, val changeRequest: Summary?) {
    data class Summary(val number: Int, val title: String, val url: String)

    companion object {
        fun decode(o: JsonObject): WireCheckoutChangeRequest? = o.str("checkoutId")?.let { id ->
            val cr = o.obj("changeRequest")
            val summary = cr?.let { c ->
                val number = c.int("number")
                val url = c.str("url")
                if (number != null && url != null) Summary(number, c.str("title", ""), url) else null
            }
            WireCheckoutChangeRequest(id, summary)
        }
    }
}

data class WireCheckoutDiff(val patch: String, val files: List<File>, val truncated: Boolean) {
    data class File(val path: String, val additions: Int, val deletions: Int)

    companion object {
        fun decode(o: JsonObject) = WireCheckoutDiff(
            o.str("patch", ""),
            o.objects("files").mapNotNull { f -> f.str("path")?.let { File(it, f.int("additions", 0), f.int("deletions", 0)) } },
            o.bool("truncated", false),
        )
    }
}

// Transcripts (`WatchDocMessages`)

data class WireToolCall(
    val kind: String,
    val command: String? = null,
    val path: String? = null,
    val pattern: String? = null,
    val url: String? = null,
    val query: String? = null,
    val server: String? = null,
    val tool: String? = null,
    val name: String? = null,
    /** An MCP call's input: the fields the sandbox tools use (docs/design/cloud-sandboxes.md §10.6). */
    val input: SandboxToolInput? = null,
) {
    companion object {
        fun decode(o: JsonObject): WireToolCall? = o.str("kind")?.let {
            WireToolCall(
                it, o.str("command"), o.str("path"), o.str("pattern"), o.str("url"), o.str("query"),
                o.str("server"), o.str("tool"), o.str("name"), o.obj("input")?.let(::toolInput),
            )
        }

        /** The parts of a tool call's `input` the sandbox lines read. Anything else in it is left alone. */
        fun toolInput(o: JsonObject) = SandboxToolInput(
            command = o.str("command"),
            cwd = o.str("cwd"),
            background = o.bool("background", false),
            cores = o.obj("needs")?.int("cores")?.takeIf { it > 0 }?.toUInt(),
            port = o.long("port"),
            run = o.str("run") ?: o.str("runId"),
            delete = o.bool("delete", false),
            sandbox = o.str("sandbox"),
        )
    }
}

data class WireQuestion(
    val id: String, val header: String, val question: String, val options: List<String>, val multiSelect: Boolean,
    val optionDetails: List<RequestOptionDetail> = emptyList(), val multiline: Boolean = false, val prefill: String? = null,
) {
    val page: RequestQuestion get() = RequestQuestion(
        id, if (header.isEmpty()) question else "$header: $question", options, optionDetails, multiSelect, multiline, prefill,
    )
    companion object {
        fun decode(o: JsonObject) =
            WireQuestion(
                o.str("id", ""), o.str("header", ""), o.str("question", ""), o.strings("options"), o.bool("multiSelect", false),
                o.objects("optionDetails").map { RequestOptionDetail(it.str("description"), it.str("preview")) },
                o.bool("multiline", false), o.str("prefill"),
            )
    }
}

data class WireDiffStatLine(val path: String, val additions: Int, val deletions: Int)

/** `MessagePart`, tagged by `kind`. */
data class WirePart(
    val kind: String,
    val id: String,
    val text: String? = null,
    val message: String? = null,
    val call: WireToolCall? = null,
    val isError: Boolean = false,
    val output: String? = null,
    val diffStats: List<WireDiffStatLine>? = null,
    val requestId: String? = null,
    val questions: List<WireQuestion>? = null,
    val resolved: Boolean = false,
    /** A page's title (`kind: "html"`), a proposed bug's name (`kind: "hiveProposal"`). */
    val name: String? = null,
    /** A proposed bug's (`kind: "hiveProposal"`). */
    val purpose: String? = null,
    val species: String? = null,
    val spaceIds: List<String> = emptyList(),
    val githubRepos: List<String> = emptyList(),
    /** An image part's host path (`kind: "image"`). */
    val path: String? = null,
) {
    companion object {
        fun decode(o: JsonObject) = WirePart(
            path = o.str("path"),
            kind = o.str("kind", ""), id = o.str("id", ""), text = o.str("text"), message = o.str("message"),
            call = o.obj("call")?.let(WireToolCall::decode), isError = o.bool("isError", false), output = o.str("output"),
            diffStats = if (o["diffStats"] is kotlinx.serialization.json.JsonArray) {
                o.objects("diffStats").map { WireDiffStatLine(it.str("path", ""), it.int("additions", 0), it.int("deletions", 0)) }
            } else {
                null
            },
            requestId = o.str("requestId"),
            questions = if (o["questions"] is kotlinx.serialization.json.JsonArray) o.objects("questions").map(WireQuestion::decode) else null,
            resolved = o.bool("resolved", false), name = o.str("name"),
            purpose = o.str("purpose"), species = o.str("species"), spaceIds = o.strings("spaceIds"), githubRepos = o.strings("githubRepos"),
        )
    }
}

/** `createdAt`: epoch ms; a `sandbox_run` call's run started at or after it (§10.6). */
data class WireEntry(val id: String, val role: String, val parts: List<WirePart>, val status: String, val createdAt: Long = 0) {
    companion object {
        fun decode(o: JsonObject): WireEntry? = o.str("id")?.let {
            WireEntry(it, o.str("role", ""), o.objects("parts").map(WirePart::decode), o.str("status", "complete"), o.long("createdAt") ?: 0)
        }
    }
}

/**
 * One `WatchDocMessages` frame: a full `reset`, or a delta
 * (`transcript_delta.rs::TranscriptFrame`). Asked with `openingTail`, the
 * first frame is a `reset` of only the transcript's last parts with
 * [historyPending] set; the full `reset` follows, then deltas
 * (`opening_doc_messages_stream` in the engine).
 */
data class WireTranscriptFrame(
    val reset: List<WireEntry>?,
    val upsert: List<Upsert>,
    val append: List<Append>,
    val remove: List<String>,
    val count: Int?,
    val historyPending: Boolean = false,
) {
    data class Upsert(val after: String?, val entry: WireEntry)
    data class Append(val entry: String, val part: String, val text: String, val len: Int)

    companion object {
        fun decode(o: JsonObject) = WireTranscriptFrame(
            reset = if (o["reset"] is kotlinx.serialization.json.JsonArray) o.objects("reset").mapNotNull(WireEntry::decode) else null,
            upsert = o.objects("upsert").mapNotNull { u -> u.obj("entry")?.let(WireEntry::decode)?.let { Upsert(u.str("after"), it) } },
            append = o.objects("append").mapNotNull { a ->
                val entry = a.str("entry") ?: return@mapNotNull null
                val part = a.str("part") ?: return@mapNotNull null
                Append(entry, part, a.str("text", ""), a.int("len", 0))
            },
            remove = o.strings("remove"),
            count = o.int("count"),
            historyPending = o.bool("historyPending", false),
        )
    }
}

/**
 * A transcript kept in wire form, so deltas apply exactly as the engine sends
 * them; `entries` is derived for the screens. A frame that doesn't fit
 * (desync) leaves it unchanged.
 */
class WireTranscript {
    var entries: List<WireEntry> = emptyList()
        private set

    /** Moves with every applied frame: screen rows mapped from [entries] are good while it stays. */
    var revision = 0
        private set

    /** Whether a full `reset` has arrived; until then [entries] may be only the opening tail. */
    var complete = false
        private set

    enum class Outcome { Applied, Desync }

    fun apply(frame: WireTranscriptFrame): Outcome {
        frame.reset?.let {
            // The opening tail shows until the full history arrives, and never
            // replaces one already here (a resubscribe after a desync): the
            // full reset right behind it does.
            if (frame.historyPending && complete) return Outcome.Applied
            entries = it
            complete = !frame.historyPending
            revision++
            return Outcome.Applied
        }
        val list = entries.toMutableList()
        for (id in frame.remove) list.removeAll { it.id == id }
        for (upsert in frame.upsert) {
            list.removeAll { it.id == upsert.entry.id }
            val after = upsert.after
            val at = if (after != null) list.indexOfFirst { it.id == after } else -1
            when {
                after == null -> list.add(0, upsert.entry)
                at >= 0 -> list.add(at + 1, upsert.entry)
                else -> list.add(upsert.entry)
            }
        }
        for (append in frame.append) {
            val e = list.indexOfFirst { it.id == append.entry }
            if (e < 0) return Outcome.Desync
            val p = list[e].parts.indexOfFirst { it.id == append.part }
            if (p < 0) return Outcome.Desync
            val parts = list[e].parts.toMutableList()
            val text = (parts[p].text ?: "") + append.text
            parts[p] = parts[p].copy(text = text)
            list[e] = list[e].copy(parts = parts)
            if (text.toByteArray(Charsets.UTF_8).size != append.len) return Outcome.Desync
        }
        if (frame.count != null && frame.count != list.size) return Outcome.Desync
        entries = list
        revision++
        return Outcome.Applied
    }
}
