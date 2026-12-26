package dev.halterio.android.model

import dev.halterio.android.link.Wire
import dev.halterio.android.link.bool
import dev.halterio.android.link.int
import dev.halterio.android.link.obj
import dev.halterio.android.link.objects
import dev.halterio.android.link.str
import kotlinx.serialization.json.JsonObject
import java.time.Instant

// Mirrors of `halterio_proto::entities` change-request types, as the engine
// sends them for `GetChangeRequest` (camelCase JSON). Every field tolerates
// absence like the Rust side's `#[serde(default)]`, so older engines decode.

/** `change_request_assessment::CiState`; unknown strings decode as [Unknown]. */
enum class CiState(val wire: String, val label: String) {
    NoChecks("noChecks", "No checks reported"),
    Pending("pending", "CI pending"),
    Passed("passed", "CI passed"),
    Skipped("skipped", "CI skipped"),
    Failed("failed", "CI failing"),
    Unknown("unknown", "CI unavailable");

    companion object {
        fun of(wire: String?): CiState = entries.firstOrNull { it.wire == wire } ?: Unknown
    }
}

data class ChangeRequestCI(val state: CiState = CiState.Unknown, val totalCount: Int = 0) {
    companion object {
        fun decode(o: JsonObject?) = ChangeRequestCI(CiState.of(o?.str("state")), o?.int("totalCount") ?: 0)

        /** `ChangeRequestCi::from_checks`. */
        fun from(checks: List<ChangeRequestCheck>): ChangeRequestCI {
            val statuses = checks.map { it.status }
            val state = when {
                checks.isEmpty() -> CiState.NoChecks
                statuses.any(ChangeRequestCheck::failed) -> CiState.Failed
                statuses.any { it !in listOf("SUCCESS", "NEUTRAL", "SKIPPED") } -> CiState.Pending
                statuses.all { it in listOf("NEUTRAL", "SKIPPED") } -> CiState.Skipped
                else -> CiState.Passed
            }
            return ChangeRequestCI(state, checks.size)
        }
    }
}

data class ChangeRequestCheck(
    val name: String = "",
    val context: String = "",
    val rawStatus: String = "",
    val conclusion: String = "",
    val state: String = "",
    val detailsUrl: String = "",
    val targetUrl: String = "",
) {
    enum class Outcome { Passed, Failed, Skipped, Pending }

    /** `check_status`: the first of conclusion, state, status that's set. */
    val status: String get() = listOf(conclusion, state, rawStatus).firstOrNull { it.isNotEmpty() }?.uppercase() ?: ""

    val outcome: Outcome
        get() = when {
            failed(status) -> Outcome.Failed
            status == "SUCCESS" -> Outcome.Passed
            status == "NEUTRAL" || status == "SKIPPED" -> Outcome.Skipped
            else -> Outcome.Pending
        }

    val displayName: String get() = name.ifEmpty { context }
    val link: String get() = detailsUrl.ifEmpty { targetUrl }
    val id: String get() = displayName + link

    companion object {
        fun failed(status: String): Boolean =
            status in listOf("FAILURE", "ERROR", "TIMED_OUT", "ACTION_REQUIRED", "CANCELLED", "STARTUP_FAILURE")

        fun decode(o: JsonObject) = ChangeRequestCheck(
            name = o.str("name", ""), context = o.str("context", ""), rawStatus = o.str("status", ""),
            conclusion = o.str("conclusion", ""), state = o.str("state", ""),
            detailsUrl = o.str("detailsUrl", ""), targetUrl = o.str("targetUrl", ""),
        )
    }
}

data class ChangeRequestComment(
    val id: String = "",
    val url: String = "",
    val viewerDidAuthor: Boolean = false,
    val author: String = "",
    val body: String = "",
    /** Reviews: `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, …; empty for comments. */
    val state: String = "",
    val createdAt: String = "",
    val submittedAt: String = "",
) {
    val date: Instant? get() = Wire.date(submittedAt.ifEmpty { createdAt })

    companion object {
        fun decode(o: JsonObject) = ChangeRequestComment(
            id = o.str("id", ""), url = o.str("url", ""), viewerDidAuthor = o.bool("viewerDidAuthor", false),
            author = o.obj("author")?.str("login") ?: "", body = o.str("body", ""), state = o.str("state", ""),
            createdAt = o.str("createdAt", ""), submittedAt = o.str("submittedAt", ""),
        )
    }
}

data class ChangeRequestReviewThread(
    val id: String = "",
    val isResolved: Boolean = false,
    val isOutdated: Boolean = false,
    val path: String = "",
    val line: Int? = null,
    val originalLine: Int? = null,
    val comments: List<ChangeRequestComment> = emptyList(),
) {
    companion object {
        fun decode(o: JsonObject) = ChangeRequestReviewThread(
            id = o.str("id", ""), isResolved = o.bool("isResolved", false), isOutdated = o.bool("isOutdated", false),
            path = o.str("path", ""), line = o.int("line"), originalLine = o.int("originalLine"),
            comments = o.objects("comments").map(ChangeRequestComment::decode),
        )
    }
}

data class ChangeRequestFile(val path: String = "", val additions: Int = 0, val deletions: Int = 0)

/** `GetChangeRequest`'s reply (`ChangeRequestDetail`). */
data class ChangeRequestDetail(
    val title: String = "",
    val body: String = "",
    val url: String = "",
    val number: Int = 0,
    val author: String = "",
    val baseRefName: String = "",
    val baseRefOid: String = "",
    val headRefName: String = "",
    val headRefOid: String = "",
    val ci: ChangeRequestCI = ChangeRequestCI(),
    val viewerDidAuthor: Boolean? = null,
    val viewerReviewRequested: Boolean? = null,
    /** `OPEN`, `CLOSED`, `MERGED`. */
    val state: String = "",
    val isDraft: Boolean = false,
    /** `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED`, or empty. */
    val reviewDecision: String = "",
    /** `MERGEABLE`, `CONFLICTING`, `UNKNOWN`. */
    val mergeable: String = "",
    val additions: Int = 0,
    val deletions: Int = 0,
    val changedFiles: Int? = null,
    val comments: List<ChangeRequestComment> = emptyList(),
    val reviews: List<ChangeRequestComment> = emptyList(),
    /** null means unavailable, not "no feedback". */
    val reviewThreads: List<ChangeRequestReviewThread>? = null,
    val files: List<ChangeRequestFile> = emptyList(),
    val statusCheckRollup: List<ChangeRequestCheck> = emptyList(),
    val viewerLogin: String? = null,
) {
    enum class Lifecycle { Open, Draft, Merged, Closed }
    enum class Mergeability { Mergeable, Conflicting, Unknown }
    enum class ReviewDecision { Approved, ChangesRequested, ReviewRequired, Unknown }

    val lifecycle: Lifecycle
        get() = when (state.uppercase()) {
            "MERGED" -> Lifecycle.Merged
            "CLOSED" -> Lifecycle.Closed
            else -> if (isDraft) Lifecycle.Draft else Lifecycle.Open
        }

    val isOpen: Boolean get() = lifecycle == Lifecycle.Open || lifecycle == Lifecycle.Draft

    /** `owner/name` from the URL (`pull_request_handoff::repository`). */
    val repository: String get() = url.split("/").drop(3).take(2).joinToString("/")

    /** `changed_file_count`: the uncapped total when the provider sent it. */
    val changedFileCount: Int get() = changedFiles ?: files.size

    /** `Facts::from_detail`: derive CI from the checks when the rollup is unknown. */
    val effectiveCI: ChangeRequestCI
        get() = if (ci.state == CiState.Unknown && statusCheckRollup.isNotEmpty()) ChangeRequestCI.from(statusCheckRollup) else ci

    val mergeability: Mergeability
        get() = when (mergeable.uppercase()) {
            "MERGEABLE" -> Mergeability.Mergeable
            "CONFLICTING" -> Mergeability.Conflicting
            else -> Mergeability.Unknown
        }

    val decision: ReviewDecision
        get() = when (reviewDecision.uppercase()) {
            "APPROVED" -> ReviewDecision.Approved
            "CHANGES_REQUESTED" -> ReviewDecision.ChangesRequested
            "REVIEW_REQUIRED" -> ReviewDecision.ReviewRequired
            else -> ReviewDecision.Unknown
        }

    /** The latest review state per reviewer, newest first. */
    val reviewers: List<Pair<String, String>>
        get() {
            val latest = mutableMapOf<String, Pair<String, Instant>>()
            for (review in reviews) {
                if (review.author.isEmpty() || review.state == "COMMENTED" || review.state == "PENDING") continue
                val date = review.date ?: Instant.MIN
                val previous = latest[review.author]
                if (previous == null || date >= previous.second) latest[review.author] = review.state to date
            }
            return latest.entries.sortedByDescending { it.value.second }.map { it.key to it.value.first }
        }

    /** Conversation, reviews and inline thread comments, oldest first. */
    val activity: List<ActivityItem>
        get() {
            val items = comments.map { ActivityItem(it, ActivityItem.Kind.Comment) }.toMutableList()
            items += reviews.filter { it.body.isNotEmpty() || it.state != "COMMENTED" }.map { ActivityItem(it, ActivityItem.Kind.Review) }
            for (thread in reviewThreads.orEmpty()) {
                items += thread.comments.map {
                    ActivityItem(it, ActivityItem.Kind.Inline(thread.path, thread.line ?: thread.originalLine, thread.isResolved))
                }
            }
            return items.sortedBy { it.comment.date ?: Instant.MIN }
        }

    /** The newest activity, for "Updated …" when no list item says otherwise. */
    val lastActivity: Instant? get() = activity.mapNotNull { it.comment.date }.maxOrNull()

    companion object {
        fun decode(o: JsonObject) = ChangeRequestDetail(
            title = o.str("title", ""), body = o.str("body", ""), url = o.str("url", ""), number = o.int("number", 0),
            author = o.obj("author")?.str("login") ?: "",
            baseRefName = o.str("baseRefName", ""), baseRefOid = o.str("baseRefOid", ""),
            headRefName = o.str("headRefName", ""), headRefOid = o.str("headRefOid", ""),
            ci = ChangeRequestCI.decode(o.obj("ci")),
            viewerDidAuthor = o.bool("viewerDidAuthor"), viewerReviewRequested = o.bool("viewerReviewRequested"),
            state = o.str("state", ""), isDraft = o.bool("isDraft", false), reviewDecision = o.str("reviewDecision", ""),
            mergeable = o.str("mergeable", ""), additions = o.int("additions", 0), deletions = o.int("deletions", 0),
            changedFiles = o.int("changedFiles"),
            comments = o.objects("comments").map(ChangeRequestComment::decode),
            reviews = o.objects("reviews").map(ChangeRequestComment::decode),
            reviewThreads = if (o["reviewThreads"] is kotlinx.serialization.json.JsonArray) {
                o.objects("reviewThreads").map(ChangeRequestReviewThread::decode)
            } else {
                null
            },
            files = o.objects("files").map { ChangeRequestFile(it.str("path", ""), it.int("additions", 0), it.int("deletions", 0)) },
            statusCheckRollup = o.objects("statusCheckRollup").map(ChangeRequestCheck::decode),
            viewerLogin = o.str("viewerLogin"),
        )
    }
}

data class ActivityItem(val comment: ChangeRequestComment, val kind: Kind) {
    sealed interface Kind {
        data object Comment : Kind
        data object Review : Kind
        data class Inline(val path: String, val line: Int?, val resolved: Boolean) : Kind
    }

    val id: String get() = comment.id + kind.toString()
}

/** `change_request_assessment::Facts::assess`. */
class ChangeRequestAssessment(detail: ChangeRequestDetail) {
    enum class Blocker(val label: String) {
        FailingCI("CI failing"),
        ChangesRequested("Changes requested"),
        MergeConflicts("Merge conflicts"),
    }

    val blockers = mutableListOf<Blocker>()
    val missing = mutableListOf<String>()
    val handoffs = mutableListOf<PullRequestHandoff>()

    init {
        val ci = detail.effectiveCI
        if (!validHead(detail.headRefOid)) missing += "Current commit unavailable"
        if (ci.state == CiState.Unknown) missing += "CI unavailable"
        if (detail.mergeability == ChangeRequestDetail.Mergeability.Unknown) missing += "Mergeability unknown"
        if (detail.decision == ChangeRequestDetail.ReviewDecision.Unknown) missing += "No review decision reported"
        if (detail.viewerDidAuthor == null || detail.viewerReviewRequested == null) {
            missing += "Your relationship to this PR is unavailable"
        }
        if (detail.isOpen) {
            if (ci.state == CiState.Failed) {
                blockers += Blocker.FailingCI
                handoffs += PullRequestHandoff.FixChecks
            }
            if (detail.decision == ChangeRequestDetail.ReviewDecision.ChangesRequested) {
                blockers += Blocker.ChangesRequested
                handoffs += PullRequestHandoff.AddressFeedback
            }
            if (detail.mergeability == ChangeRequestDetail.Mergeability.Conflicting) {
                blockers += Blocker.MergeConflicts
                handoffs += PullRequestHandoff.ResolveConflicts
            }
            if (detail.lifecycle != ChangeRequestDetail.Lifecycle.Draft) handoffs += PullRequestHandoff.Review
        }
    }

    companion object {
        fun validHead(head: String): Boolean = head.length == 40 && head.all { it.isDigit() || it.lowercaseChar() in 'a'..'f' }
    }
}
