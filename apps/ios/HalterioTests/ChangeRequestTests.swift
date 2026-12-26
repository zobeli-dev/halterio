import Foundation
import Testing
@testable import Halterio

private final class FixtureToken {}

private func fixture(_ name: String) throws -> ChangeRequestDetail {
    let url = try #require(Bundle(for: FixtureToken.self).url(forResource: name, withExtension: "json"))
    return try JSONDecoder().decode(ChangeRequestDetail.self, from: Data(contentsOf: url))
}

/// `get-change-request-*.json` are `GetChangeRequest` replies recorded from a
/// real engine (2026-10-28), so these pin the wire contract.
struct ChangeRequestDecodingTests {
    @Test func decodesAMergedPullRequestWithoutChecks() throws {
        let pr = try fixture("get-change-request-54")
        #expect(pr.number == 54)
        #expect(pr.repository == "zobeli-dev/halterio")
        #expect(pr.lifecycle == .merged)
        #expect(pr.additions == 6324 && pr.deletions == 56)
        #expect(pr.changedFileCount == 65)
        #expect(pr.effectiveCI.state == .noChecks)
        #expect(pr.effectiveCI.state.label == "No checks reported")
        #expect(pr.baseRefName == "main" && pr.headRefName == "feat/ios-app")
        #expect(pr.author.login == "danielss-dev")
        #expect(pr.viewerDidAuthor == true)
        #expect(pr.reviewThreads == [])
        #expect(pr.body.contains("## Summary"))
    }

    @Test func decodesChecks() throws {
        let pr = try fixture("get-change-request-51")
        #expect(pr.statusCheckRollup.map(\.displayName) == ["core-tests", "ui-tests", "linux-browser"])
        #expect(pr.statusCheckRollup.map(\.outcome) == [.passed, .passed, .skipped])
        #expect(pr.ci.state == .passed)
        #expect(ChangeRequestCI.from(checks: pr.statusCheckRollup).state == .passed)
    }

    @Test func toleratesMissingFieldsLikeSerdeDefault() throws {
        let pr = try JSONDecoder().decode(ChangeRequestDetail.self, from: Data(#"{"number": 3, "ci": {"state": "somethingNew"}}"#.utf8))
        #expect(pr.number == 3)
        #expect(pr.ci.state == .unknown)
        #expect(pr.reviewThreads == nil)
        #expect(pr.lifecycle == .open)
    }
}

/// Ports of `change_request_assessment` rules.
struct ChangeRequestAssessmentTests {
    private func check(_ conclusion: String, status: String = "COMPLETED") -> ChangeRequestCheck {
        ChangeRequestCheck(name: conclusion, rawStatus: status, conclusion: conclusion)
    }

    @Test func ciRollupFromChecks() {
        #expect(ChangeRequestCI.from(checks: []).state == .noChecks)
        #expect(ChangeRequestCI.from(checks: [check("SUCCESS"), check("FAILURE")]).state == .failed)
        #expect(ChangeRequestCI.from(checks: [check("SUCCESS"), check("", status: "IN_PROGRESS")]).state == .pending)
        #expect(ChangeRequestCI.from(checks: [check("SKIPPED"), check("NEUTRAL")]).state == .skipped)
        #expect(ChangeRequestCI.from(checks: [check("SUCCESS"), check("SKIPPED")]).state == .passed)
    }

    @Test func blockersAndHandoffsFollowTheDesktop() throws {
        var pr = ChangeRequestDetail()
        pr.state = "OPEN"
        pr.headRefOid = String(repeating: "a", count: 40)
        pr.ci = ChangeRequestCI(state: .failed, totalCount: 2)
        pr.reviewDecision = "CHANGES_REQUESTED"
        pr.mergeable = "CONFLICTING"
        pr.viewerDidAuthor = true
        pr.viewerReviewRequested = false
        let assessment = ChangeRequestAssessment(pr)
        #expect(assessment.blockers == [.failingCI, .changesRequested, .mergeConflicts])
        #expect(assessment.handoffs == [.fixChecks, .addressFeedback, .resolveConflicts, .review])
        #expect(assessment.missing.isEmpty)

        pr.state = "MERGED"
        #expect(ChangeRequestAssessment(pr).handoffs.isEmpty)
        pr.state = "OPEN"
        pr.isDraft = true
        #expect(!ChangeRequestAssessment(pr).handoffs.contains(.review))
    }
}

struct HandoffPromptTests {
    @Test func reviewPromptCarriesIdentityAndCommands() throws {
        let pr = try fixture("get-change-request-54")
        let prompt = HandoffPrompt.make(.review, pr)
        #expect(prompt.hasPrefix("Pull request #54 in zobeli-dev/halterio: iOS app, phase iOS-1"))
        #expect(prompt.contains("Branch: feat/ios-app → main"))
        #expect(prompt.contains("`gh pr checkout 54 --repo zobeli-dev/halterio`"))
        #expect(prompt.contains("Observed source commit: \(pr.headRefOid)"))
        #expect(prompt.contains("`gh pr diff 54 --repo zobeli-dev/halterio`"))
    }

    @Test func mergeNamesTheMethodAndRefusesToBypassProtection() throws {
        let pr = try fixture("get-change-request-51")
        let prompt = HandoffPrompt.merge(pr, method: .squash)
        #expect(prompt.contains("`gh pr merge 51 --repo zobeli-dev/halterio --squash`"))
        #expect(prompt.contains("Don't use `--admin`"))
    }

    @Test func untrustedTextIsFlattened() {
        // Backticks, newlines and bidi overrides can't reach the agent.
        #expect(HandoffPrompt.plain("Fix `rm -rf`\n\u{202E}evil") == "Fix rm -rf evil")
        #expect(HandoffPrompt.plain(String(repeating: "x", count: 500)).count == 200)
        #expect(HandoffPrompt.refName("feat/$(whoami);ok") == "feat/whoamiok")
    }
}

struct MarkdownBlocksTests {
    @Test func parsesTheBlocksPullRequestsUse() {
        let blocks = MarkdownParser.parse("""
        ## Summary

        - **Design**: one
        - [x] done
          - nested
        1. first

        ```rust
        let a = 1;
        ```
        > quoted

        text that
        wraps
        """)
        #expect(blocks == [
            .heading(2, "Summary"),
            .item(.bullet, "**Design**: one", depth: 0),
            .item(.task(true), "done", depth: 0),
            .item(.bullet, "nested", depth: 1),
            .item(.number(1), "first", depth: 0),
            .code("let a = 1;"),
            .quote("quoted"),
            .paragraph("text that wraps"),
        ])
    }

    @Test func parsesTables() {
        let blocks = MarkdownParser.parse("""
        **Measured** with a benchmark:

        | Chat size | Before | After |
        |---|:---:|--:|
        | 150 prompts | 0.55 ms | `a \\| b` |
        | 500 prompts | **8.4 ms** |
        after
        """)
        #expect(blocks == [
            .paragraph("**Measured** with a benchmark:"),
            .table(
                header: ["Chat size", "Before", "After"],
                align: [.leading, .center, .trailing],
                rows: [
                    ["150 prompts", "0.55 ms", "`a | b`"],
                    ["500 prompts", "**8.4 ms**", ""],
                ]
            ),
            .paragraph("after"),
        ])
    }

    @Test func pipesWithoutADelimiterRowStayText() {
        #expect(MarkdownParser.parse("a | b\nc | d") == [.paragraph("a | b c | d")])
        // A header and delimiter row that disagree aren't a table.
        #expect(MarkdownParser.parse("| a | b |\n|---|") == [.paragraph("| a | b | |---|")])
    }

    @Test func wrappedItemsFencesAndHeadings() {
        let blocks = MarkdownParser.parse("""
        - first item
          wraps here
        2) second
        ~~~
        ```kept```
        ~~~
        ## Title ##
        """)
        #expect(blocks == [
            .item(.bullet, "first item wraps here", depth: 0),
            .item(.number(2), "second", depth: 0),
            .code("```kept```"),
            .heading(2, "Title"),
        ])
    }
}
