import Foundation
import Testing
@testable import Halterio

/// End to end against a real engine over Direct Link: pair, read the host's
/// projects, start a thread with the mock harness, stream its reply, send a
/// follow-up, then forget the host. Runs only when given an offer
/// (`scripts/ios/live-smoke.sh` starts a host, approves the pairing and
/// passes it as `TEST_RUNNER_HALTERIO_TEST_OFFER`).
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"] != nil))
struct LiveHostTests {
    @Test(.timeLimit(.minutes(3)))
    func pairsStartsAThreadAndStreamsTheReply() async throws {
        let offer = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"])
        let directory = FileManager.default.temporaryDirectory.appending(path: "live-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let (workspace, live) = LiveBackend.makeWorkspace(in: directory)

        // 1. Pair (the script approves on the host).
        let host = try await live.pair(offer: offer)
        #expect(host.scopes.contains("drive"))

        // 2. The connection comes up and the host's projects arrive.
        try await waitUntil("connected with projects") {
            guard let h = workspace.host(host.id) else { return false }
            return h.link.isOnline && !h.projects.isEmpty
        }
        let project = try #require(workspace.host(host.id)?.projects.first)

        // 3. A new thread with the mock harness runs on the host.
        let mock = ModelChoice(harness: .other, model: "Mock", reasoning: "medium", harnessID: "mock")
        let id = workspace.createThread(
            hostID: host.id, project: project, branch: "main", newWorktree: false,
            model: mock, access: .acceptEdits, prompt: "phone smoke: report in"
        )
        #expect(!id.isEmpty)
        workspace.open(id)
        try await waitUntil("the host's chat row") { live.connections[host.id]?.chats[id] != nil }
        try await waitUntil("the first reply") {
            let rows = workspace.transcripts[id] ?? []
            return rows.contains { if case .assistant = $0 { true } else { false } }
                && workspace.thread(id)?.indicator != .working
        }
        #expect(workspace.transcripts[id]?.first == .user(id: workspace.transcripts[id]!.first!.id, text: "phone smoke: report in"))

        // 4. A follow-up is a second run in the same chat.
        workspace.send("and again", to: id)
        try await waitUntil("the follow-up reply") {
            let rows = workspace.transcripts[id] ?? []
            let users = rows.filter { if case .user = $0 { true } else { false } }.count
            let replies = rows.filter { if case .assistant = $0 { true } else { false } }.count
            return users == 2 && replies >= 2 && workspace.thread(id)?.indicator != .working
        }

        // 5. A project-less session runs too (`createChat` with only a device).
        let loose = workspace.createThread(
            hostID: host.id, project: nil, branch: "main", newWorktree: false,
            model: mock, access: .acceptEdits, prompt: "no project: report in"
        )
        workspace.open(loose)
        try await waitUntil("the project-less reply") {
            let chat = live.connections[host.id]?.chats[loose]
            let replied = (workspace.transcripts[loose] ?? []).contains { if case .assistant = $0 { true } else { false } }
            return chat != nil && chat?.spaceId == nil && replied && workspace.thread(loose)?.indicator != .working
        }
        #expect(workspace.thread(loose)?.project.isNone == true)
        workspace.archive(loose)
        workspace.close(loose)

        // 6. Archive it on the host, then forget the host here.
        workspace.archive(id)
        try await waitUntil("archived on the host") { live.connections[host.id]?.chats[id]?.archived == true }
        #expect(workspace.settled(hostFilter: host.id, search: "").contains { $0.id == id })
        workspace.restore(id)
        try await waitUntil("restored on the host") { live.connections[host.id]?.chats[id]?.archived == false }
        workspace.archive(id)
        try await waitUntil("settled again") { live.connections[host.id]?.chats[id]?.archived == true }
        workspace.close(id)
        live.forget(host.id)
        try await waitUntil("the host gone from the store") { workspace.host(host.id) == nil }
    }

    private func waitUntil(_ what: String, timeout: Duration = .seconds(60), _ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now > deadline {
                Issue.record("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}
