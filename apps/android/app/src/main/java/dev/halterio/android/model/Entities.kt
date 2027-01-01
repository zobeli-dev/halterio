package dev.halterio.android.model

import dev.halterio.android.R
import dev.halterio.android.link.ffi.ContinuationLink
import java.time.Instant

/** The sidebar dot's state (`halterio_proto::view::ChatIndicator`). */
enum class ChatIndicator {
    Idle,
    Working,
    AwaitingInput,
    Errored,

    /** A finished turn nobody has looked at yet. */
    Completed,
}

enum class Harness(val displayName: String, val wireId: String) {
    ClaudeCode("Claude Code", "claude-code"),
    Codex("Codex", "codex"),
    Pi("Pi", "pi"),
    Grok("Grok CLI", "grok"),
    Cursor("Cursor", "cursor"),
    OpenCode("OpenCode", "opencode"),

    /** A harness this app has no mark for (`mock`, newer adapters). */
    Other("Agent", "mock");

    companion object {
        /** The mark for a wire harness id. */
        fun of(id: String): Harness = when (id) {
            "claude-code", "claude" -> ClaudeCode
            "codex" -> Codex
            "pi" -> Pi
            "grok", "grok-cli" -> Grok
            "cursor", "cursor-agent" -> Cursor
            "opencode" -> OpenCode
            else -> Other
        }
    }

    /** The desktop's provider mark (`crates/ui/assets/icons`), as a vector drawable. */
    val mark: Int?
        get() = when (this) {
            ClaudeCode -> R.drawable.claude_mark
            Codex -> R.drawable.openai_mark
            Pi -> R.drawable.pi_mark
            Grok -> R.drawable.grok_mark
            Cursor -> R.drawable.cursor_mark
            OpenCode -> R.drawable.opencode_mark
            Other -> null
        }
}


/**
 * What the agent may do without asking. Labels follow the desktop composer.
 *
 * No "Ask before edits": no agent asks over Halterio's connection, so it ran
 * exactly like Accept edits. Its wire value (`workspace-write` without
 * auto-approve) reads as Accept edits ([dev.halterio.android.link.LiveMapping.access]).
 */
enum class AccessMode(val label: String, val short: String) {
    ReadOnly("Read only", "Read only"),
    AcceptEdits("Accept edits", "Edits"),
    FullAccess("Full access", "Full"),
    ;

    companion object {
        /**
         * The modes to offer: Read only only on an agent that holds it (the
         * engine refuses it elsewhere), or when it is already chosen, so the
         * menu never widens access by itself.
         */
        fun offered(enforcesSandbox: Boolean, current: AccessMode): List<AccessMode> =
            entries.filter { it != ReadOnly || enforcesSandbox || current == ReadOnly }
    }
}

/**
 * A session's agent, model, effort and model options. Wire values throughout:
 * `reasoning` is the raw level from the full ladder (`low` … `max`,
 * `ultrathink`, `xhigh`, `minimal`, …; null for the agent's default) and
 * `modelOptions` the option selections (`fastMode`, `ultracode`,
 * `contextWindow`, Codex's `serviceTier`), sent back unchanged.
 */
data class ModelChoice(
    val harness: Harness,
    /** Display label. */
    val model: String,
    val reasoning: String?,
    val harnessId: String? = null,
    val modelId: String? = null,
    val modelOptions: Map<String, String> = emptyMap(),
) {
    val wireHarness: String get() = harnessId ?: harness.wireId
    val wireReasoning: String? get() = reasoning

    /** "High", "X-High"; empty for the agent's default. */
    val effortLabel: String get() = reasoning?.let(ModelPicker::reasoningLabel).orEmpty()
}

data class Project(
    val id: String,
    val name: String,
    val branches: List<String>,
    /** The GitHub repository (`owner/name`) the project's checkout is of. */
    val githubRepo: String? = null,
    /**
     * Set on a project of a WSL distro the computer relays (W7c): the
     * distro's device id and name. New session lists it with that name; a
     * session there runs on the distro, through the computer.
     */
    val computerId: String? = null,
    val computerName: String? = null,
    /** Its folder on the computer, in the computer's own notation. */
    val path: String? = null,
) {
    val isNone: Boolean get() = id.isEmpty()

    val monogram: String
        get() {
            val parts = name.split('-', '_', ' ').filter { it.isNotEmpty() }
            val letters = if (parts.size > 1) parts.take(2).map { it.first() }.joinToString("") else name.take(2)
            return letters.uppercase()
        }

    companion object {
        /** A session outside any project: it runs in the computer's home folder. */
        val None = Project(id = "", name = "No project", branches = emptyList())
    }
}

enum class HostKind {
    Desktop,
    Laptop,
    Server,

    /** A Cloud computer this phone reaches itself (MC2). */
    Cloud,
}

enum class LinkPath(val label: String) {
    Lan("LAN"),
    Tailnet("Tailnet"),

    /** Through the signed-in Halterio account (the account relay). */
    Relay("Halterio account"),
    Loopback("This computer"),

    /** Direct Link to a public address (a Cloud computer's). */
    Internet("Internet"),
}

sealed interface LinkState {
    data class Connected(val path: LinkPath, val rttMilliseconds: Int) : LinkState
    data object Connecting : LinkState
    data class Offline(val lastSeen: Instant) : LinkState

    val isOnline: Boolean get() = this is Connected
}

/** Remote-control scopes (docs/design/remote-control.md §5.3). */
enum class Scope(val wire: String) {
    Observe("observe"),
    Drive("drive"),
    Review("review"),
    Workspace("workspace"),
    Terminal("terminal"),
    Admin("admin"),

    /** Start Cloud sessions, start and stop Cloud computers (§5.3a). */
    Cloud("cloud");

    val title: String get() = wire.replaceFirstChar { it.uppercase() }

    /** The wording of the desktop's approval sheet. */
    val summary: String
        get() = when (this) {
            Observe -> "Threads, transcripts and status."
            Drive -> "Start, steer and stop agents, answer prompts."
            Review -> "Read code changes and comment on pull requests."
            Workspace -> "Read and change files, branches and worktrees."
            Terminal -> "Open shells and type in them."
            Admin -> "Change providers, logins, updates and settings."
            Cloud -> "Start Cloud sessions and start and stop Cloud computers. They run in your cloud provider account."
        }

    companion object {
        fun of(wire: String): Scope? = entries.firstOrNull { it.wire == wire }

        /** AccountKind::Phone on a regular host. An account login alone never implies Admin. */
        val phoneDefaults = listOf(Observe, Drive, Review, Cloud)
    }
}

/** Only this connection's EngineInfo can report the current grant. */
enum class ScopeSource { Host, Pairing, AccountDefault }

data class Host(
    val id: String,
    val name: String,
    val kind: HostKind,
    val platform: String,
    val link: LinkState,
    val scopes: List<Scope>,
    val projects: List<Project>,
    val addresses: List<String>,
    /** `halterio_remote::fingerprint`: four groups of four hex digits; empty without a pairing. */
    val fingerprint: String,
    /** This phone paired with it (Direct Link): `addresses` and `fingerprint` are that pairing's. */
    val paired: Boolean = true,
    /** It is one of the signed-in Halterio account's computers, reachable through the account. */
    val onAccount: Boolean = false,
    /** The Cloud computer's id (`cc-…`) when this is one the phone paired with through the account (MC2). */
    val cloudComputerId: String? = null,
    /** The WSL distros it relays to this phone (W7c), by name. They belong to it: listed under it, never renamed or forgotten from the phone. */
    val distros: List<RelayedComputer> = emptyList(),
    val scopeSource: ScopeSource = if (paired) ScopeSource.Pairing else ScopeSource.AccountDefault,
) {
    val isCloudComputer: Boolean get() = cloudComputerId != null
}

/** A computer another computer relays to this phone: a Windows computer's WSL distro (docs/design/wsl.md §2.9). */
data class RelayedComputer(val id: String, val name: String)

data class PendingRequest(
    val id: String,
    val harness: Harness,
    val kind: Kind,
    /** Wire ids for `respondInput` (live hosts only). */
    val questionId: String? = null,
    val options: List<String> = emptyList(),
    val questions: List<RequestQuestion> = if (kind is Kind.Question) {
        listOf(RequestQuestion(questionId ?: id, kind.prompt, kind.options))
    } else emptyList(),
) {
    val displayPrompt: String get() = when (kind) {
        is Kind.Permission -> if (questionId == null) "Run ${kind.command}?" else kind.command
        is Kind.Question -> kind.prompt
    }
    val allowsSession: Boolean get() = kind is Kind.Permission &&
        ((questionId == null && options.isEmpty()) || options.any { ApprovalOption.of(it) == ApprovalOption.Session })
    val needsReview: Boolean get() = questions.size > 1 || questions.any { it.needsReview }

    sealed interface Kind {
        data class Permission(val command: String) : Kind
        data class Question(val prompt: String, val options: List<String>) : Kind
    }
}

data class ThreadSummary(
    val id: String,
    val hostId: String,
    val project: Project,
    val title: String,
    val branch: String?,
    val additions: Int,
    val deletions: Int,
    val model: ModelChoice,
    val access: AccessMode,
    val indicator: ChatIndicator,
    /** The latest tool step while running ("Editing src/…", "$ cargo test"). */
    val activity: String?,
    val updatedAt: Instant,
    val pending: PendingRequest? = null,
    val pullRequest: Int? = null,
    /** The PR's URL, the key for `GetChangeRequest`. */
    val pullRequestUrl: String? = null,
    val archived: Boolean = false,
    /** The chat that started it (`parentChatId`): a side chat, kept out of the list. */
    val parentId: String? = null,
    /** The session this one continues, on another computer (DAN-130), and where its own work last went on. */
    val continuedFrom: ContinuationLink? = null,
    val continuedTo: ContinuationLink? = null,
    /**
     * Set on a session that runs on a device the host relays: one of its Cloud
     * computers (MC1) or a Windows host's WSL distro. That device's id and
     * name; `hostId` stays the paired computer the phone reaches it through.
     */
    val computerId: String? = null,
    val computerName: String? = null,
    /** Whether that device is a Cloud computer (`cloud-computer`), which its row and header mark as Cloud; a WSL distro is not. */
    val onCloudComputer: Boolean = false,
    /** Its last message as the computer previews it (a bug's line quotes it). */
    val preview: String? = null,
    /** From the last launch: its computer hasn't answered yet, so whether it runs or waits isn't known. */
    val saved: Boolean = false,
)

data class ToolLine(
    val id: String,
    val verb: Verb,
    val subject: String,
    val detail: String? = null,
    val additions: Int = 0,
    val deletions: Int = 0,
    val failed: Boolean = false,
    /** Set on the `halterio` server's sandbox tools (docs/design/cloud-sandboxes.md §10.6). */
    val sandbox: SandboxToolLine? = null,
) {
    enum class Verb(val label: String) { Read("Read"), Edited("Edited"), Ran("Ran"), Searched("Searched"), Sandbox("Sandbox") }
}

sealed interface TranscriptEntry {
    val id: String

    /** `attachments`: the host paths of the message's files (its trailer, taken off `text`). */
    data class User(override val id: String, val text: String, val attachments: List<String> = emptyList()) : TranscriptEntry
    data class Assistant(override val id: String, val text: String) : TranscriptEntry
    data class Tools(override val id: String, val lines: List<ToolLine>) : TranscriptEntry

    /**
     * The message Halterio sends a new bug so it speaks first. Nobody typed
     * it, so it isn't shown; it is kept so the session can say "Setting up".
     */
    data class Kickoff(override val id: String) : TranscriptEntry

    /**
     * A bug proposes another bug (docs/design/hive.md §7). The phone shows
     * it and says where to make it: it doesn't make bugs.
     */
    data class HiveProposal(override val id: String, val proposal: dev.halterio.android.model.HiveProposal) : TranscriptEntry
}

/** A `hiveProposal` part: agent text the host clipped, shown as text only. */
data class HiveProposal(
    val name: String,
    val purpose: String? = null,
    val species: String? = null,
    val spaceIds: List<String> = emptyList(),
    val githubRepos: List<String> = emptyList(),
)

data class DiffLine(val kind: Kind, val number: Int?, val text: String) {
    enum class Kind { Hunk, Context, Added, Removed }
}

data class DiffFile(
    val path: String,
    val additions: Int,
    val deletions: Int,
    val lines: List<DiffLine>,
    val status: Status = Status.Modified,
) {
    val id: String get() = path

    /** What happened to the file as a whole. A plain edit is [Modified]. */
    enum class Status {
        Modified, Added, Deleted, Renamed;

        /** The word after the file's name, as on the desktop; none for a plain edit. */
        val word: String?
            get() = when (this) {
                Modified -> null
                Added -> "New"
                Deleted -> "Deleted"
                Renamed -> "Renamed"
            }

        companion object {
            /** A line of a patch's file header that says what happened to the file. */
            fun ofPatchHeader(line: String): Status? = when {
                line.startsWith("new file") -> Added
                line.startsWith("deleted file") -> Deleted
                line.startsWith("rename from") || line.startsWith("rename to") -> Renamed
                else -> null
            }
        }
    }

    companion object {
        /** The lines a file's card draws before "Show all": thousands of rows stall the sheet. */
        const val LINE_CAP = 400
    }
    val directory: String get() = path.lastIndexOf('/').let { if (it < 0) "" else path.substring(0, it + 1) }
    val fileName: String get() = path.substringAfterLast('/')

    /** Lockfiles and generated files start folded, like the desktop. */
    val startsCollapsed: Boolean
        get() = fileName.endsWith(".lock") || fileName.endsWith("-lock.yaml") ||
            fileName == "package-lock.json" || lines.size > 400
}
