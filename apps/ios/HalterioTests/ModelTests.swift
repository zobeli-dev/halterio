import Foundation
import Testing
@testable import Halterio

/// Mirrors `halterio_proto::view` tests: urgency order and the held open row.
struct AttentionGroupTests {
    @Test func indicatorsMapToTheDesktopGroups() {
        #expect(AttentionGroup.of(.awaitingInput) == .needsYou)
        #expect(AttentionGroup.of(.errored) == .needsYou)
        #expect(AttentionGroup.of(.completed) == .needsYou)
        #expect(AttentionGroup.of(.working) == .running)
        #expect(AttentionGroup.of(.idle) == .recent)
    }

    @Test func anOpenRowMovesUpButNeverDown() {
        // Opening a finished thread (completed → seen → idle) keeps it in place.
        #expect(AttentionGroup.of(.idle, held: .needsYou) == .needsYou)
        #expect(AttentionGroup.of(.working, held: .needsYou) == .needsYou)
        // A more urgent state still wins.
        #expect(AttentionGroup.of(.awaitingInput, held: .recent) == .needsYou)
        #expect(AttentionGroup.of(.idle, held: nil) == .recent)
    }

    @Test func sectionsAreUrgencyOrderedAndRecencySortedWithIDTiebreak() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        let project = Project(id: "p", name: "web-app", branches: ["main"])
        func thread(_ id: String, _ indicator: ChatIndicator, _ age: TimeInterval, archived: Bool = false) -> ThreadSummary {
            ThreadSummary(
                id: id, hostID: "h", project: project, title: id, branch: "main", additions: 0, deletions: 0,
                model: ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high"), access: .acceptEdits,
                indicator: indicator, activity: nil, updatedAt: now.addingTimeInterval(-age), archived: archived
            )
        }
        let sections = ThreadSections.make(
            [thread("b", .idle, 10), thread("a", .idle, 10), thread("run", .working, 5),
             thread("ask", .awaitingInput, 50), thread("old", .errored, 500), thread("gone", .awaitingInput, 1, archived: true)],
            organization: .attention, hosts: []
        )
        #expect(sections.map(\.group) == [.needsYou, .running, .recent])
        #expect(sections[0].threads.map(\.id) == ["ask", "old"])
        #expect(sections[2].threads.map(\.id) == ["a", "b"])
    }
}

struct FormattingTests {
    @Test func compactCountsMatchTheSidebar() {
        #expect(Formatting.compactCount(999) == "999")
        #expect(Formatting.compactCount(1000) == "1k")
        #expect(Formatting.compactCount(1234) == "1.2k")
        #expect(Formatting.compactCount(1299) == "1.2k")
        #expect(Formatting.compactCount(25_600) == "25.6k")
        #expect(Formatting.compactCount(250_000) == "250k")
    }

    @Test func ages() {
        let now = Date(timeIntervalSince1970: 1_800_000_000)
        #expect(Formatting.age(now.addingTimeInterval(-30), now: now) == "now")
        #expect(Formatting.age(now.addingTimeInterval(-4 * 60), now: now) == "4m")
        #expect(Formatting.age(now.addingTimeInterval(-3 * 3600), now: now) == "3h")
        #expect(Formatting.age(now.addingTimeInterval(-2 * 86400), now: now) == "2d")
        #expect(Formatting.lastSeen(now.addingTimeInterval(-7200), now: now) == "seen 2 h ago")
    }

    @Test func projectMonograms() {
        #expect(Project(id: "1", name: "web-app", branches: []).monogram == "WA")
        #expect(Project(id: "2", name: "api", branches: []).monogram == "AP")
        #expect(Project(id: "3", name: "design_tokens", branches: []).monogram == "DT")
    }
}

@MainActor
struct WorkspaceTests {
    @Test func anEmptyListDistinguishesPairingConnectingAndOfflineFromNoSessions() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let online = try #require(workspace.host("studio"))
        let offline = try #require(workspace.host("build-box"))
        var saved = try #require(workspace.thread("rate-limit"))
        saved.saved = true
        workspace.threads = []
        workspace.hosts = []
        #expect(workspace.emptySessions(filtered: true) == .noComputers)
        workspace.hosts = [offline]
        #expect(workspace.emptySessions(filtered: false) == .offline)
        var connecting = online
        connecting.link = .connecting
        workspace.hosts = [offline, connecting]
        #expect(workspace.emptySessions(filtered: false) == .connecting)
        workspace.hosts = [offline, online]
        #expect(workspace.emptySessions(filtered: false) == .noSessions)

        // Even when every computer is offline, a no-match search over
        // the saved list can get back to it with a single tap.
        workspace.hosts = [offline]
        workspace.threads = [saved]
        #expect(workspace.emptySessions(filtered: true) == .filtered)
        #expect(workspace.sections(organization: .attention, hostFilter: nil, search: "#219").first?.threads.first?.saved == true)
    }

    @Test func sessionSearchMatchesEveryWordWithinOneRowAcrossGroupsAndShelves() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        func listed(_ query: String, on host: String? = nil) -> [String] {
            workspace.sections(organization: .attention, hostFilter: host, search: query).flatMap(\.threads).map(\.id)
        }

        #expect(listed(" \n\t ") == listed(""))
        #expect(listed("  #54\tHALTERIO  feat/ios-app ") == ["ios-app"])
        #expect(listed("feat/ios-app #54", on: "air").isEmpty)
        #expect(listed("fix/token-refresh #54").isEmpty)
        #expect(listed("rate-limit #219", on: "build-box") == ["rate-limit"]) // offline
        #expect(workspace.hiveSection(hostFilter: nil, search: "Quill docs-site").map(\.id) == ["hive-quill"])
        #expect(workspace.snoozed(hostFilter: nil, search: "main web-app #214").map(\.id) == ["review-214"])
        workspace.archive("docs-search")
        #expect(workspace.settled(hostFilter: "studio", search: "main layout docs-site").map(\.id) == ["docs-search"])
    }

    @Test func allowClearsTheRequestAndRunsTheTurn() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.thread("fix-auth")?.pending != nil)
        workspace.respond(to: "fix-auth", .allow)
        #expect(workspace.thread("fix-auth")?.pending == nil)
        #expect(workspace.thread("fix-auth")?.indicator == .working)
        try await waitUntil { workspace.thread("fix-auth")?.indicator != .working }
        // Not open on screen, so the finished turn is unseen.
        #expect(workspace.thread("fix-auth")?.indicator == .completed)
    }

    @Test func sendingWhileRunningQueuesUnlessSteering() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.send("also update the docs", to: "dark-mode")
        #expect(workspace.queued["dark-mode"] == ["also update the docs"])
        let before = workspace.transcripts["dark-mode"]?.count ?? 0
        workspace.send("use the system setting instead", to: "dark-mode", steer: true)
        #expect(workspace.transcripts["dark-mode"]?.count == before + 1)
    }

    @Test func aFinishedTurnOnScreenIsSeenAndTheQueueDrains() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.open("docs-search")
        workspace.send("first", to: "docs-search")
        workspace.send("second", to: "docs-search")
        #expect(workspace.queued["docs-search"] == ["second"])
        try await waitUntil {
            workspace.queued["docs-search"]?.isEmpty == true && workspace.thread("docs-search")?.indicator == .idle
        }
        let users = workspace.transcripts["docs-search"]?.compactMap { entry -> String? in
            if case let .user(_, text) = entry { return text }
            return nil
        }
        #expect(users?.suffix(2) == ["first", "second"])
    }

    @Test func settledSessionsListApartAndComeBackWhenContinued() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.archive("docs-search")
        #expect(workspace.settled(hostFilter: nil, search: "").map(\.id) == ["docs-search"])
        #expect(!workspace.sections(organization: .attention, hostFilter: nil, search: "").flatMap(\.threads).contains { $0.id == "docs-search" })
        #expect(workspace.settled(hostFilter: nil, search: "layout").count == 1)
        workspace.send("one more thing", to: "docs-search")
        #expect(workspace.settled(hostFilter: nil, search: "").isEmpty)
    }

    @Test func newThreadsGetAWorktreeBranchAndStartRunning() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let project = workspace.host("studio")!.projects[0]
        let id = workspace.createThread(
            hostID: "studio", project: project, branch: "main", newWorktree: true,
            model: ModelChoice(harness: .codex, model: "GPT-5.5", reasoning: "low"), access: .acceptEdits,
            prompt: "Write an e2e test for the sign-out flow on Safari\nand run it"
        )
        let thread = workspace.thread(id)
        #expect(thread?.title == "Write an e2e test for the sign-out flow on Safari")
        #expect(thread?.branch == "halterio/write-an-e2e-test")
        #expect(thread?.indicator == .working)
    }

    private func waitUntil(_ condition: @MainActor () -> Bool) async throws {
        for _ in 0 ..< 200 where !condition() {
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(condition())
    }
}
