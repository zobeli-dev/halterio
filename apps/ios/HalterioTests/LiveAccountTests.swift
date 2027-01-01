import Foundation
import Testing
@testable import Halterio

/// End to end against a local edge in dev auth and real engines signed in to
/// it (`scripts/web/dev-rig.sh`): signed in with the rig's account, the
/// phone lists the account's computers, reaches them through the account
/// relay, starts a session on the mock agent and follows it, and loses all
/// of it again on sign-out. No pairing anywhere. Runs only when given the
/// rig (`scripts/ios/live-account-smoke.sh` passes it as
/// `TEST_RUNNER_HALTERIO_TEST_ACCOUNT_EDGE` and `…_ACCOUNT`).
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["HALTERIO_TEST_ACCOUNT_EDGE"] != nil))
struct LiveAccountTests {
    @Test(.timeLimit(.minutes(3)))
    func signedInReachesTheAccountsComputersAndRunsASession() async throws {
        let environment = ProcessInfo.processInfo.environment
        let edge = try #require(environment["HALTERIO_TEST_ACCOUNT_EDGE"])
        let bearer = try #require(environment["HALTERIO_TEST_ACCOUNT"]).split(separator: "@").map(String.init)
        try #require(bearer.count == 2)
        let directory = FileManager.default.temporaryDirectory.appending(path: "account-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let (workspace, live) = LiveBackend.makeWorkspace(in: directory)
        #expect(workspace.hosts.isEmpty)

        // 1. Signed in: the account's computers arrive and connect, with
        // nothing paired.
        live.setAccount(Account.dev(edgeUrl: edge, userId: bearer[0], orgId: bearer[1]))
        try await waitUntil("an account computer connected with projects") {
            workspace.hosts.contains { $0.link.isOnline && !$0.projects.isEmpty }
        }
        let host = try #require(workspace.hosts.first { $0.link.isOnline && !$0.projects.isEmpty })
        #expect(host.onAccount && !host.paired)
        guard case .connected(.relay, _) = host.link else {
            Issue.record("expected the account relay, got \(host.link)")
            return
        }
        // A fresh account connection gets a phone's grants. The computer's
        // reply, not the fact that the phone is signed in, supplies this list.
        try await waitUntil("access reported by the computer") {
            workspace.host(host.id)?.accessSource == .reported
        }
        let current = try #require(workspace.host(host.id))
        #expect(Set(current.scopes) == [.observe, .drive, .review, .cloud])
        #expect(workspace.addProjectBlocker(current) != nil)
        #expect(workspace.accountCloud?.loaded == true)

        // 2. A session on the mock agent runs there and streams back.
        let project = try #require(host.projects.first)
        let mock = ModelChoice(harness: .other, model: "Mock", reasoning: "medium", harnessID: "mock")
        let id = workspace.createThread(
            hostID: host.id, project: project, branch: "main", newWorktree: false,
            model: mock, access: .acceptEdits, prompt: "phone account smoke: report in"
        )
        #expect(!id.isEmpty)
        workspace.open(id)
        try await waitUntil("the computer's chat row") { live.connections[host.id]?.chats[id] != nil }
        try await waitUntil("the reply") {
            let rows = workspace.transcripts[id] ?? []
            return rows.contains { if case .assistant = $0 { true } else { false } }
                && workspace.thread(id)?.indicator != .working
        }

        // 3. Each session is listed once, though every computer of the
        // account knows about all of them.
        let ids = workspace.threads.map(\.id)
        #expect(Set(ids).count == ids.count)

        workspace.archive(id)
        try await waitUntil("settled on the computer") { live.connections[host.id]?.chats[id]?.archived == true }
        workspace.close(id)

        // 4. Signed out: the account's computers and sessions go.
        live.setAccount(nil)
        try await waitUntil("everything gone") { workspace.hosts.isEmpty && workspace.threads.isEmpty }
        #expect(workspace.accountCloud == nil)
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
