import Foundation
import Testing
@testable import Halterio

/// Cloud through a paired computer (MC1) end to end: the phone, signed in to
/// Halterio (Cloud is the account's: signed out there is none), pairs with a
/// "desktop" engine that holds the `cloud` grant for it, sees its Cloud
/// computer, starts a Cloud session there, reads the reply, sends a follow-up,
/// and stops and starts the computer. Runs only when given an offer
/// (`scripts/ios/live-cloud-smoke.sh`: the desktop engine is signed in to a fake
/// edge whose one Cloud computer is another local engine, paired over loopback).
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["HALTERIO_TEST_CLOUD_OFFER"] != nil))
struct LiveCloudTests {
    @Test(.timeLimit(.minutes(3)))
    func startsACloudSessionThroughTheComputer() async throws {
        let offer = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_CLOUD_OFFER"])
        let directory = FileManager.default.temporaryDirectory.appending(path: "live-cloud-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let (workspace, live) = LiveBackend.makeWorkspace(in: directory)

        // 1. Pair; the script approves with `cloud`.
        let host = try await live.pair(offer: offer)
        #expect(host.scopes.contains("cloud"))

        // 1b. Only paired, the phone has no Cloud, whatever the grant.
        try await waitUntil("the computer connected") { workspace.host(host.id)?.link.isOnline == true }
        try await Task.sleep(for: .seconds(1))
        #expect(workspace.cloud(host.id).access == .unknown)
        #expect(workspace.host(host.id)?.scopes.contains(.cloud) == false)
        #expect(workspace.threads.filter(\.onCloudComputer).isEmpty)
        // Signed in to the account the computer is on, Cloud comes with it.
        let edge = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_CLOUD_EDGE"])
        live.setAccount(Account.dev(edgeUrl: edge, userId: "rig-user", orgId: "rig-org"))

        // 2. The computer answers CloudComputers: one Cloud computer.
        try await waitUntil("Cloud through the computer") {
            workspace.host(host.id)?.link.isOnline == true && workspace.cloud(host.id).access == .available
        }
        let computer = try #require(workspace.cloud(host.id).computers.first)
        let device = try #require(computer.deviceID)
        #expect(workspace.host(host.id)?.scopes.contains(.cloud) == true)
        #expect(workspace.cloudUnavailableLine(workspace.host(host.id)) == nil)
        #expect(workspace.defaultCloudComputer(hostID: host.id, project: nil)?.deviceID == device)

        // 3. A Cloud session goes through the computer's placement
        // (ResolveCloudComputer, the Cloud computer's agents): the mock agent
        // is never "signed in" on a Cloud computer, so the computer refuses it
        // and the row says so in the computer's words.
        let mock = ModelChoice(harness: .other, model: "Mock", reasoning: "medium", harnessID: "mock")
        let refused = workspace.createCloudThread(
            hostID: host.id, project: nil, branch: "main", computerID: nil,
            model: mock, access: .acceptEdits, prompt: "cloud smoke: placed?"
        )
        #expect(!refused.isEmpty)
        try await waitUntil("the computer's answer to the Cloud session") {
            workspace.thread(refused)?.indicator == .errored
        }
        #expect(workspace.thread(refused)?.activity?.contains("isn’t signed in on \(computer.name)") == true
            || workspace.thread(refused)?.activity?.contains("isn't signed in on \(computer.name)") == true)

        // 3b. A session on the Cloud computer, as the desktop's composer makes
        // with the computer picked, driven from the phone by chat id.
        let connection = try #require(live.connections[host.id])
        let id = UUID().uuidString.lowercased()
        _ = try await connection.call("Mutate", [
            "op": "createChat", "chatId": id, "deviceId": device,
            "config": ["harness": "mock", "sandbox": "workspace-write", "modelOptions": [String: Any]()],
        ])
        try await waitUntil("the Cloud computer's chat row") {
            live.connections[host.id]?.chats[id]?.deviceId == device
        }
        workspace.open(id)
        workspace.setModel(mock, for: id)
        workspace.send("cloud smoke: report in", to: id)
        try await waitUntil("the first reply from the Cloud computer") {
            let rows = workspace.transcripts[id] ?? []
            return rows.contains { if case .assistant = $0 { true } else { false } }
                && workspace.thread(id)?.indicator != .working
        }
        let thread = try #require(workspace.thread(id))
        #expect(thread.computerID == device)
        #expect(workspace.placeName(of: thread) == computer.name)

        // 4. A follow-up, by chat id through the computer.
        workspace.send("and again", to: id)
        try await waitUntil("the follow-up reply") {
            let rows = workspace.transcripts[id] ?? []
            let users = rows.filter { if case .user = $0 { true } else { false } }.count
            let replies = rows.filter { if case .assistant = $0 { true } else { false } }.count
            return users == 2 && replies >= 2 && workspace.thread(id)?.indicator != .working
        }

        // 5. Stop and start the Cloud computer through the computer.
        await workspace.cloudComputer(.stop, computer.id, hostID: host.id)
        try await waitUntil("stopped") { workspace.cloud(host.id).computers.first?.state == "stopped" }
        await workspace.cloudComputer(.start, computer.id, hostID: host.id)
        try await waitUntil("running again") { workspace.cloud(host.id).computers.first?.state == "ready" }
        #expect(workspace.cloudErrors[computer.id] == nil)

        // 6. Settle it on the Cloud computer, then forget the computer here.
        workspace.archive(id)
        try await waitUntil("archived on the Cloud computer") { live.connections[host.id]?.chats[id]?.archived == true }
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
