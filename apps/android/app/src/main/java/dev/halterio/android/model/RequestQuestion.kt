package dev.halterio.android.model

/** The information to review before answering. Details and labels have the same indices. */
data class RequestQuestion(
    val id: String,
    val prompt: String,
    val options: List<String>,
    val optionDetails: List<RequestOptionDetail> = emptyList(),
    val multiSelect: Boolean = false,
    val multiline: Boolean = false,
    val prefill: String? = null,
) {
    val needsReview: Boolean get() = options.isEmpty() || multiSelect || multiline || prefill != null ||
        optionDetails.any { it.description != null || it.preview != null }
}

data class RequestOptionDetail(val description: String? = null, val preview: String? = null)
data class RequestAnswer(val questionId: String, val labels: List<String>)

/** Only offer shortcuts when they describe all the original choices and their scopes. */
internal enum class ApprovalOption {
    Deny, Allow, Session;

    companion object {
        fun of(label: String): ApprovalOption? = when (label.trim().lowercase()) {
            "deny", "deny once", "reject", "reject once", "no" -> Deny
            "allow", "allow once", "approve", "approve once", "yes" -> Allow
            "allow for session", "allow for this session", "allow for thread", "allow for this thread",
            "approve for session", "approve for this session", "approve for thread", "approve for this thread" -> Session
            else -> null
        }

        fun canSummarize(options: List<String>, header: String): Boolean {
            val kinds = options.mapNotNull(::of).toSet()
            if (kinds.size != options.size || Allow !in kinds || Deny !in kinds) return false
            // Codex uses Yes / No for permissions. A poll or plan can use the same words.
            return options.none { it.trim().lowercase() in listOf("yes", "no") } ||
                header.trim().lowercase() in listOf("approve command", "approve file change", "approve permissions", "permission", "approval")
        }

        fun label(decision: Workspace.Decision, options: List<String>): String? {
            val choice = when (decision) {
                Workspace.Decision.Deny -> Deny
                Workspace.Decision.Allow -> Allow
                Workspace.Decision.AllowForThread -> Session
                else -> return null
            }
            return options.singleOrNull { of(it) == choice }
        }
    }
}

/** Check the same questions on tap and just before delivery to the computer. */
internal fun PendingRequest.answersFor(decision: Workspace.Decision): List<RequestAnswer>? {
    if (kind is PendingRequest.Kind.Permission) {
        if (decision is Workspace.Decision.Answer || decision is Workspace.Decision.Answers) return null
        // The scripted demo doesn't have wire IDs or a label list.
        if (questionId == null && options.isEmpty()) return emptyList()
        val label = ApprovalOption.label(decision, options) ?: return null
        return listOf(RequestAnswer(questionId ?: return null, listOf(label)))
    }
    return when (decision) {
        is Workspace.Decision.Answer -> {
            val question = questions.singleOrNull() ?: return null
            if (needsReview || decision.label !in question.options) return null
            listOf(RequestAnswer(question.id, listOf(decision.label)))
        }
        is Workspace.Decision.Answers -> {
            if (decision.items.isEmpty() || decision.items.map { it.questionId } != questions.map { it.id }) return null
            for ((q, answer) in questions.zip(decision.items)) {
                if (answer.labels.isEmpty()) return null
                if (answer.labels.size > 1 && (!q.multiSelect || !q.options.containsAll(answer.labels))) return null
                if (!q.multiline && answer.labels.any { it.isBlank() }) return null
            }
            decision.items
        }
        else -> null
    }
}
