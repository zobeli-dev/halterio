package dev.halterio.android

import dev.halterio.android.design.MarkdownParser
import dev.halterio.android.design.MarkdownParser.Align
import dev.halterio.android.design.MarkdownParser.Block
import dev.halterio.android.design.MarkdownParser.Marker
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.ChangeRequestAssessment
import dev.halterio.android.model.ChangeRequestCI
import dev.halterio.android.model.ChangeRequestCheck
import dev.halterio.android.model.ChangeRequestDetail
import dev.halterio.android.model.CiState
import dev.halterio.android.model.HandoffPrompt
import dev.halterio.android.model.MergeMethod
import dev.halterio.android.model.PullRequestHandoff
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun detail(name: String) = ChangeRequestDetail.decode(parseJson(fixture(name)) as JsonObject)

/** `get-change-request-*.json` are `GetChangeRequest` replies recorded from a real engine (2026-10-28). */
class ChangeRequestDecodingTests {
    @Test fun decodesAMergedPullRequestWithoutChecks() {
        val pr = detail("get-change-request-54")
        assertEquals(54, pr.number)
        assertEquals("zobeli-dev/halterio", pr.repository)
        assertEquals(ChangeRequestDetail.Lifecycle.Merged, pr.lifecycle)
        assertEquals(6324, pr.additions)
        assertEquals(56, pr.deletions)
        assertEquals(65, pr.changedFileCount)
        assertEquals(CiState.NoChecks, pr.effectiveCI.state)
        assertEquals("No checks reported", pr.effectiveCI.state.label)
        assertEquals("main", pr.baseRefName)
        assertEquals("feat/ios-app", pr.headRefName)
        assertEquals("danielss-dev", pr.author)
        assertEquals(true, pr.viewerDidAuthor)
        assertEquals(emptyList<Any>(), pr.reviewThreads)
        assertTrue(pr.body.contains("## Summary"))
    }

    @Test fun decodesChecks() {
        val pr = detail("get-change-request-51")
        assertEquals(listOf("core-tests", "ui-tests", "linux-browser"), pr.statusCheckRollup.map { it.displayName })
        assertEquals(
            listOf(ChangeRequestCheck.Outcome.Passed, ChangeRequestCheck.Outcome.Passed, ChangeRequestCheck.Outcome.Skipped),
            pr.statusCheckRollup.map { it.outcome },
        )
        assertEquals(CiState.Passed, pr.ci.state)
        assertEquals(CiState.Passed, ChangeRequestCI.from(pr.statusCheckRollup).state)
    }

    @Test fun toleratesMissingFieldsLikeSerdeDefault() {
        val pr = ChangeRequestDetail.decode(parseJson("""{"number": 3, "ci": {"state": "somethingNew"}}""") as JsonObject)
        assertEquals(3, pr.number)
        assertEquals(CiState.Unknown, pr.ci.state)
        assertNull(pr.reviewThreads)
        assertEquals(ChangeRequestDetail.Lifecycle.Open, pr.lifecycle)
    }
}

/** Ports of `change_request_assessment` rules. */
class ChangeRequestAssessmentTests {
    private fun check(conclusion: String, status: String = "COMPLETED") =
        ChangeRequestCheck(name = conclusion, rawStatus = status, conclusion = conclusion)

    @Test fun ciRollupFromChecks() {
        assertEquals(CiState.NoChecks, ChangeRequestCI.from(emptyList()).state)
        assertEquals(CiState.Failed, ChangeRequestCI.from(listOf(check("SUCCESS"), check("FAILURE"))).state)
        assertEquals(CiState.Pending, ChangeRequestCI.from(listOf(check("SUCCESS"), check("", "IN_PROGRESS"))).state)
        assertEquals(CiState.Skipped, ChangeRequestCI.from(listOf(check("SKIPPED"), check("NEUTRAL"))).state)
        assertEquals(CiState.Passed, ChangeRequestCI.from(listOf(check("SUCCESS"), check("SKIPPED"))).state)
    }

    @Test fun blockersAndHandoffsFollowTheDesktop() {
        var pr = ChangeRequestDetail(
            state = "OPEN", headRefOid = "a".repeat(40), ci = ChangeRequestCI(CiState.Failed, 2),
            reviewDecision = "CHANGES_REQUESTED", mergeable = "CONFLICTING", viewerDidAuthor = true, viewerReviewRequested = false,
        )
        val assessment = ChangeRequestAssessment(pr)
        assertEquals(
            listOf(ChangeRequestAssessment.Blocker.FailingCI, ChangeRequestAssessment.Blocker.ChangesRequested, ChangeRequestAssessment.Blocker.MergeConflicts),
            assessment.blockers,
        )
        assertEquals(
            listOf(PullRequestHandoff.FixChecks, PullRequestHandoff.AddressFeedback, PullRequestHandoff.ResolveConflicts, PullRequestHandoff.Review),
            assessment.handoffs,
        )
        assertTrue(assessment.missing.isEmpty())

        pr = pr.copy(state = "MERGED")
        assertTrue(ChangeRequestAssessment(pr).handoffs.isEmpty())
        pr = pr.copy(state = "OPEN", isDraft = true)
        assertFalse(PullRequestHandoff.Review in ChangeRequestAssessment(pr).handoffs)
    }
}

class HandoffPromptTests {
    @Test fun reviewPromptCarriesIdentityAndCommands() {
        val pr = detail("get-change-request-54")
        val prompt = HandoffPrompt.make(PullRequestHandoff.Review, pr)
        assertTrue(prompt.startsWith("Pull request #54 in zobeli-dev/halterio: iOS app, phase iOS-1"))
        assertTrue(prompt.contains("Branch: feat/ios-app → main"))
        assertTrue(prompt.contains("`gh pr checkout 54 --repo zobeli-dev/halterio`"))
        assertTrue(prompt.contains("Observed source commit: ${pr.headRefOid}"))
        assertTrue(prompt.contains("`gh pr diff 54 --repo zobeli-dev/halterio`"))
    }

    @Test fun mergeNamesTheMethodAndRefusesToBypassProtection() {
        val prompt = HandoffPrompt.merge(detail("get-change-request-51"), MergeMethod.Squash)
        assertTrue(prompt.contains("`gh pr merge 51 --repo zobeli-dev/halterio --squash`"))
        assertTrue(prompt.contains("Don't use `--admin`"))
    }

    @Test fun untrustedTextIsFlattened() {
        // Backticks, newlines and bidi overrides can't reach the agent.
        assertEquals("Fix rm -rf evil", HandoffPrompt.plain("Fix `rm -rf`\n‮evil"))
        assertEquals(200, HandoffPrompt.plain("x".repeat(500)).length)
        assertEquals("feat/whoamiok", HandoffPrompt.refName("feat/$(whoami);ok"))
    }
}

class MarkdownBlocksTests {
    @Test fun parsesTheBlocksPullRequestsUse() {
        val blocks = MarkdownParser.parse(
            listOf(
                "## Summary", "", "- **Design**: one", "- [x] done", "  - nested", "1. first", "",
                "```rust", "let a = 1;", "```", "> quoted", "", "text that", "wraps",
            ).joinToString("\n"),
        )
        assertEquals(
            listOf(
                Block.Heading(2, "Summary"),
                Block.Item(Marker.Bullet, "**Design**: one", 0),
                Block.Item(Marker.Task(true), "done", 0),
                Block.Item(Marker.Bullet, "nested", 1),
                Block.Item(Marker.Number(1), "first", 0),
                Block.Code("let a = 1;"),
                Block.Quote("quoted"),
                Block.Paragraph("text that wraps"),
            ),
            blocks,
        )
    }

    @Test fun parsesTables() {
        val blocks = MarkdownParser.parse(
            listOf(
                "**Measured** with a benchmark:", "",
                "| Chat size | Before | After |", "|---|:---:|--:|",
                "| 150 prompts | 0.55 ms | `a \\| b` |", "| 500 prompts | **8.4 ms** |", "after",
            ).joinToString("\n"),
        )
        assertEquals(
            listOf(
                Block.Paragraph("**Measured** with a benchmark:"),
                Block.Table(
                    listOf("Chat size", "Before", "After"),
                    listOf(Align.Leading, Align.Center, Align.Trailing),
                    listOf(listOf("150 prompts", "0.55 ms", "`a | b`"), listOf("500 prompts", "**8.4 ms**", "")),
                ),
                Block.Paragraph("after"),
            ),
            blocks,
        )
    }

    @Test fun pipesWithoutADelimiterRowStayText() {
        assertEquals(listOf(Block.Paragraph("a | b c | d")), MarkdownParser.parse("a | b\nc | d"))
        // A header and delimiter row that disagree aren't a table.
        assertEquals(listOf(Block.Paragraph("| a | b | |---|")), MarkdownParser.parse("| a | b |\n|---|"))
    }

    @Test fun wrappedItemsFencesAndHeadings() {
        val blocks = MarkdownParser.parse(
            listOf("- first item", "  wraps here", "2) second", "~~~", "```kept```", "~~~", "## Title ##").joinToString("\n"),
        )
        assertEquals(
            listOf(
                Block.Item(Marker.Bullet, "first item wraps here", 0),
                Block.Item(Marker.Number(2), "second", 0),
                Block.Code("```kept```"),
                Block.Heading(2, "Title"),
            ),
            blocks,
        )
    }
}
