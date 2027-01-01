import Foundation
import Testing
@testable import Halterio

/// The composer against a real engine over Direct Link (mock harness): the
/// agents and models arrive per computer, a session's `createChat` config
/// keeps the picked model options, files upload and come back, and a slash
/// command reaches the host as a prompt. Runs only with an offer
/// (`scripts/ios/live-smoke.sh`).
@MainActor
@Suite(.enabled(if: ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"] != nil))
struct LiveComposerTests {
    @Test(.timeLimit(.minutes(3)))
    func modelOptionsFilesAndSlashCommandsReachTheHost() async throws {
        let offer = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"])
        let directory = FileManager.default.temporaryDirectory.appending(path: "live-composer-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let (workspace, live) = LiveBackend.makeWorkspace(in: directory)
        let host = try await live.pair(offer: offer)
        try await waitUntil("connected with projects") {
            guard let h = workspace.host(host.id) else { return false }
            return h.link.isOnline && !h.projects.isEmpty
        }
        let project = try #require(workspace.host(host.id)?.projects.first)

        // 1. The computer's agents and models, per computer.
        try await waitUntil("the catalog") { workspace.catalog(host: host.id)?.status == .loaded }
        let catalog = try #require(workspace.catalog(host: host.id))
        #expect(!catalog.agents.isEmpty)

        // 2. A session whose config keeps the picked options (the wire bug:
        // `modelOptions` was always `{}`).
        let mock = ModelChoice(
            harness: .other, model: "Mock", reasoning: "medium", harnessID: "mock",
            modelOptions: ["fastMode": "on", "contextWindow": "1m"]
        )
        let id = workspace.createThread(
            hostID: host.id, project: project, branch: "main", newWorktree: false,
            model: mock, access: .acceptEdits, prompt: "composer smoke: options"
        )
        workspace.open(id)
        try await waitUntil("the host's chat row") { live.connections[host.id]?.chats[id] != nil }
        #expect(live.connections[host.id]?.chats[id]?.config?.modelOptions == ["fastMode": "on", "contextWindow": "1m"])
        try await waitUntil("the first reply") { replies(workspace, id) >= 1 && workspace.thread(id)?.indicator != .working }
        // The session's own options come back into its model choice.
        #expect(workspace.thread(id)?.model.modelOptions == ["fastMode": "on", "contextWindow": "1m"])

        // 3. Files: uploaded to the computer, sent with the trailer, read back.
        let image = DemoComposer.sampleImage(size: CGSize(width: 64, height: 48))
        let log = Data(repeating: 0x61, count: 600_000) // two chunks
        try await workspace.send("composer smoke: files", attachments: [
            ComposerAttachment(name: "image-1.png", data: image, isImage: true),
            ComposerAttachment(name: "big.log", data: log, isImage: false),
        ], to: id)
        try await waitUntil("the message with files") {
            userTexts(workspace, id).contains { Attachments.split($0).paths.count == 2 }
        }
        let sent = try #require(userTexts(workspace, id).first { Attachments.split($0).paths.count == 2 })
        let message = Attachments.split(sent)
        #expect(message.text == "composer smoke: files")
        #expect(message.paths[0].hasSuffix("image-1.png"))
        #expect(message.paths[1].hasSuffix("big.log"))
        #expect(try await workspace.attachment(message.paths[0], threadID: id) == image)
        #expect(try await live.connections[host.id]!.readAttachment(message.paths[1], chatID: id) == log)
        try await waitUntil("the reply to the files") { replies(workspace, id) >= 2 && workspace.thread(id)?.indicator != .working }

        // 4. The "/" list loads (or is empty for the mock agent) without an
        // error, and a slash command is sent as the prompt.
        await workspace.loadSlashRows(hostID: host.id, harness: "mock", threadID: id, spaceID: nil)
        #expect(workspace.cachedSlashRows(hostID: host.id, harness: "mock", threadID: id, spaceID: nil) != nil)
        workspace.send("/compact", to: id)
        try await waitUntil("/compact on the host") { userTexts(workspace, id).contains("/compact") }
        try await waitUntil("its turn ends") { workspace.thread(id)?.indicator != .working }

        workspace.archive(id)
        workspace.close(id)
        live.forget(host.id)
    }

    private func userTexts(_ workspace: Workspace, _ id: String) -> [String] {
        (workspace.transcripts[id] ?? []).compactMap { if case let .user(_, text) = $0 { text } else { nil } }
    }

    private func replies(_ workspace: Workspace, _ id: String) -> Int {
        (workspace.transcripts[id] ?? []).filter { if case .assistant = $0 { true } else { false } }.count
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
