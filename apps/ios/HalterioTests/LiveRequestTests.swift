import Foundation
import Testing
@testable import Halterio

/// Pair with a scratch host running HALTERIO_HARNESS=mock HALTERIO_MOCK_QUESTION=1.
/// See scripts/ios/live-smoke.sh and crates/harness/src/mock.rs::question_script.
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"] != nil))
struct LiveRequestTests {
    @Test(.timeLimit(.minutes(3)))
    func sendsEveryAnswerAndWaitsForTheHostsReply() async throws {
        let offer = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"])
        let directory = FileManager.default.temporaryDirectory.appending(path: "questions-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let (workspace, live) = LiveBackend.makeWorkspace(store: PairedHostStore(directory: directory))
        let host = try await live.pair(offer: offer)
        defer { live.forget(host.id) }
        try await waitFor("the test host to connect") { workspace.host(host.id)?.link.isOnline == true }
        let mock = ModelChoice(harness: .other, model: "Mock", reasoning: "medium", harnessID: "mock")
        let id = workspace.createThread(
            hostID: host.id, project: nil, branch: "main", newWorktree: false,
            model: mock, access: .acceptEdits, prompt: "Check mobile question delivery"
        )
        try #require(!id.isEmpty)
        workspace.open(id)
        defer { workspace.close(id) }
        try await waitFor("both questions from the mock agent") { workspace.thread(id)?.pending != nil }
        let request = try #require(workspace.thread(id)?.pending)
        try #require(request.questions.map(\.id) == ["q-sync", "q-gates"])
        #expect(request.needsReview)
        #expect(request.questions.last?.multiSelect == true)
        let answers = [
            RequestAnswer(questionID: "q-sync", labels: ["Event-driven fold with coalesced commits"]),
            RequestAnswer(questionID: "q-gates", labels: ["Unit tests", "Golden screenshots"]),
        ]
        let accepted = await workspace.respondNow(to: id, .answers(answers), requestID: request.id)
        try #require(accepted)

        // The local card disappearing only means the response was queued.
        // Check what the agent actually received, including both selections.
        try await waitFor("the mock agent to echo every selected label") {
            (workspace.transcripts[id] ?? []).contains { row in
                guard case let .assistant(_, text) = row else { return false }
                return answers.flatMap(\.labels).allSatisfy(text.contains)
            } && workspace.thread(id)?.pending == nil
        }
        workspace.archive(id)
        try await waitFor("the host to archive the test session") { live.connections[host.id]?.chats[id]?.archived == true }
    }

    private func waitFor(_ what: String, _ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(45)
        while !condition() {
            if ContinuousClock.now > deadline {
                Issue.record("Timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}
