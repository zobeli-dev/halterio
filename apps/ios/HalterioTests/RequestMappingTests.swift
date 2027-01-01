import Foundation
import Testing
@testable import Halterio

/// The Android suite uses the same wire cases, including Codex's binary approval.
struct RequestMappingTests {
    private final class Token {}

    private func request(_ id: String) throws -> PendingRequest {
        let url = try #require(Bundle(for: Token.self).url(forResource: "input-requests", withExtension: "json"))
        let entries = try Wire.decode([WireEntry].self, String(contentsOf: url, encoding: .utf8))
        return try #require(LiveMapping.pendingRequest(entries.filter { $0.id == id }, harness: .codex))
    }

    @Test func quickDecisionsRequireAnExactScope() throws {
        let binary = try request("binary")
        #expect(binary.displayPrompt == "Run pnpm test?")
        #expect(!binary.allowsSession)
        #expect(binary.answers(for: .allowForThread) == nil)
        #expect(binary.answers(for: .allow) == [RequestAnswer(questionID: "run", labels: ["Yes"])])
        #expect(binary.answers(for: .deny) == [RequestAnswer(questionID: "run", labels: ["No"])])
        #expect(binary.answers(for: .answer("Yes")) == nil)
        let scoped = try request("scoped")
        #expect(scoped.allowsSession)
        #expect(scoped.answers(for: .allow)?.first?.labels == ["Allow once"])
        #expect(scoped.answers(for: .allowForThread)?.first?.labels == ["Allow for this thread"])
        #expect(LiveMapping.label(for: .allow, options: ["Allow always", "Deny"]) == nil)
        #expect(LiveMapping.label(for: .allow, options: ["Allow for this session", "Deny"]) == nil)
    }

    @Test func customOptionsPollsAndPreviewsKeepTheirOwnWords() throws {
        for id in ["custom", "poll", "preview"] {
            let item = try request(id)
            #expect(item.questions.count == 1)
            #expect(!item.allowsSession)
            #expect(item.answers(for: .allow) == nil)
            #expect(item.answers(for: .deny) == nil)
            #expect(item.questions[0].options == item.options)
        }
        let poll = try request("poll")
        #expect(poll.answers(for: .answer("No"))?.first?.labels == ["No"])
        let preview = try request("preview")
        #expect(preview.needsReview)
        #expect(preview.answers(for: .answer("Yes")) == nil)
    }

    @Test func aFormRequiresEveryPageAndKeepsTheOriginalQuestionIDs() throws {
        let item = try request("review")
        #expect(item.needsReview)
        #expect(item.questions.map(\.id) == ["plan", "checks", "notes"])
        #expect(item.questions[0].optionDetails.first?.description == "Start with tests")
        #expect(item.questions[0].optionDetails.first?.preview == "1. Cover search\n2. Fix search")
        #expect(item.questions[1].multiSelect)
        #expect(item.questions[2].prefill == "Draft\n\nNotes")
        let answers = [
            RequestAnswer(questionID: "plan", labels: ["Yes"]),
            RequestAnswer(questionID: "checks", labels: ["Unit", "Interface"]),
            RequestAnswer(questionID: "notes", labels: [""]),
        ]
        #expect(item.answers(for: .answers(answers)) == answers)
        #expect(item.answers(for: .answers([answers[0]])) == nil)
        #expect(item.answers(for: .answers(answers.reversed())) == nil)
        #expect(item.answers(for: .answer("Yes")) == nil)
        let name = try request("ordinary")
        #expect(name.answers(for: .answers([RequestAnswer(questionID: "name", labels: ["  "])])) == nil)
        #expect(name.answers(for: .answers([RequestAnswer(questionID: "name", labels: ["Studio"])]))?.first?.labels == ["Studio"])
    }

    @MainActor
    @Test func aFailedOfflineOrReplacedApprovalCannotClearTheRequest() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let id = "fix-auth"
        let index = try #require(workspace.index(of: id))
        let pending = try request("binary")
        workspace.threads[index].pending = pending
        workspace.respond(to: id, .allowForThread, requestID: pending.id)
        #expect(workspace.thread(id)?.pending == pending)
        workspace.respond(to: id, .allow, requestID: "stale")
        #expect(workspace.thread(id)?.pending == pending)
        let hosts = workspace.hosts
        workspace.hosts = []
        #expect(await !workspace.respondNow(to: id, .allow, requestID: pending.id))
        #expect(workspace.thread(id)?.pending == pending)
        workspace.hosts = hosts
        #if DEBUG
        workspace.threads[index].pending?.id = "demo-failed"
        #expect(await !workspace.respondNow(to: id, .allow, requestID: "demo-failed"))
        #expect(workspace.responseError(id) != nil)
        #expect(!workspace.isAnswering(id))
        #expect(workspace.thread(id)?.pending?.id == "demo-failed")
        #endif
        workspace.threads[index].pending = pending
        #expect(workspace.responseError(id) == nil)
        #expect(await workspace.respondNow(to: id, .allow, requestID: pending.id))
        #expect(workspace.thread(id)?.pending == nil)
    }
}
