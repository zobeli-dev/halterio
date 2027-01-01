import Foundation
import Testing
@testable import Halterio

/// A signed-in phone reaching a Cloud computer by itself (MC2,
/// docs/design/mobile-app.md §4.10), end to end against a real engine that
/// stands in for the Cloud computer and a fake edge that lists it and has it
/// make pairing offers (`scripts/mobile/live-account-cloud.sh --ios`). Signed
/// in, the app pairs with the running Cloud computer without being asked,
/// lists it in the Cloud section rather than among the computers, runs a
/// session there, and forgets the pairing on sign-out.
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["HALTERIO_TEST_ACCOUNT_CLOUD_EDGE"] != nil))
struct LiveAccountCloudTests {
    @Test(.timeLimit(.minutes(3)))
    func signedInPairsWithTheCloudComputerAndRunsASessionThere() async throws {
        let environment = ProcessInfo.processInfo.environment
        let edge = try #require(environment["HALTERIO_TEST_ACCOUNT_CLOUD_EDGE"])
        let bearer = try #require(environment["HALTERIO_TEST_ACCOUNT"]).split(separator: "@").map(String.init)
        try #require(bearer.count == 2)
        let directory = FileManager.default.temporaryDirectory.appending(path: "account-cloud-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let (workspace, live) = LiveBackend.makeWorkspace(in: directory)
        let store = live.store

        // 1. Signed in: Halterio lists the Cloud computer, and the phone
        // pairs with it by itself.
        live.setAccount(Account.dev(edgeUrl: edge, userId: bearer[0], orgId: bearer[1]))
        try await waitUntil("the account's Cloud computers") { workspace.accountCloud?.loaded == true }
        let computer = try #require(workspace.accountCloud?.computers.first)
        #expect(workspace.accountCloud?.available == true)
        #expect(computer.status.running)
        try await waitUntil("the Cloud computer reported the creator's permissions") {
            workspace.cloudHost(computer.id)?.link.isOnline == true &&
                workspace.cloudHost(computer.id)?.accessSource == .reported
        }
        let host = try #require(workspace.cloudHost(computer.id))
        #expect(host.isCloudComputer && host.kind == .cloud && host.paired)
        // It goes by the account's name for it, and has its card in the
        // Cloud section, not among the computers.
        #expect(host.name == computer.name)
        #expect(workspace.listedHosts.isEmpty)
        // Paired through Halterio with everything but Cloud itself.
        #expect(host.scopes.contains(.admin) && host.scopes.contains(.terminal))
        #expect(!host.scopes.contains(.cloud))
        #expect(store.hosts.first?.cloudComputerID == computer.id)
        #expect(workspace.accountCloud?.connecting.isEmpty == true)

        // 2. Its agents' sign-ins can be read (the mock agent has none).
        #expect(try await workspace.agentAccounts(hostID: host.id).isEmpty)

        // 3. A project-less session runs there.
        let mock = ModelChoice(harness: .other, model: "Mock", reasoning: "medium", harnessID: "mock")
        let id = workspace.createThread(
            hostID: host.id, project: nil, branch: "main", newWorktree: false,
            model: mock, access: .acceptEdits, prompt: "phone on its Cloud computer: report in"
        )
        workspace.open(id)
        try await waitUntil("the reply") {
            let rows = workspace.transcripts[id] ?? []
            return rows.contains { if case .assistant = $0 { true } else { false } }
                && workspace.thread(id)?.indicator != .working
        }
        let thread = try #require(workspace.thread(id))
        #expect(thread.hostID == host.id && thread.onCloudComputer)
        #expect(workspace.cloudPlaceName(of: thread) == computer.name)
        workspace.close(id)

        // 4. Stop goes through Halterio.
        await workspace.accountCloudComputer(.stop, computer.id)
        try await waitUntil("the computer stopped") {
            workspace.accountCloud?.computers.first?.state == "stopped"
        }
        #expect(workspace.cloudErrors[computer.id] == nil)

        // 5. Signed out: the Cloud computer and the phone's pairing with it go.
        live.setAccount(nil)
        try await waitUntil("everything gone") { workspace.hosts.isEmpty }
        #expect(store.hosts.isEmpty)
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
