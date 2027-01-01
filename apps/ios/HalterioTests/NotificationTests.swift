import Foundation
import Testing
@testable import Halterio

/// Which session changes notify (docs/design/mobile-app.md §4.9). The same
/// cases as the Android app's `NotificationRulesTests`.
struct NotificationTests {
    typealias Snapshot = NotificationRules.Snapshot

    private static let all = NotificationPreferences(categories: Set(NotificationCategory.allCases))

    private func session(
        _ indicator: ChatIndicator, id: String = "chat-1", host: String = "studio", pending: PendingRequest? = nil, archived: Bool = false
    ) -> Snapshot {
        Snapshot(id: id, hostID: host, title: "Fix the login redirect", indicator: indicator, pending: pending, archived: archived)
    }

    private func permission(_ id: String = "req-1") -> PendingRequest {
        PendingRequest(id: id, harness: .claudeCode, kind: .permission(command: "pnpm test"))
    }

    private func plan(
        _ old: Snapshot, _ new: Snapshot, preferences: NotificationPreferences = all, onScreen: String? = nil, snoozed: Set<String> = []
    ) -> NotificationPlan {
        NotificationRules.plan(
            old: [old], new: [new],
            context: .init(preferences: preferences, onScreen: onScreen, snoozed: snoozed, computerNames: ["studio": "Studio"])
        )
    }

    // MARK: Which events notify

    @Test func aPermissionRequestIsAnswerable() throws {
        let result = plan(session(.working), session(.awaitingInput, pending: permission()))
        let event = try #require(result.deliver.first)
        #expect(event.kind == .permission(requestID: "req-1", command: "pnpm test"))
        #expect(event.category == .needsYou)
        #expect(event.computer == "Studio")
        #expect(event.body == "Wants to run pnpm test")
        #expect(event.url.absoluteString == "halterio://thread/studio/chat-1")
    }

    @Test func aQuestionOpensTheSession() throws {
        let question = PendingRequest(id: "q-1", harness: .codex, kind: .question(prompt: "Which branch?", options: ["main", "dev"]))
        let event = try #require(plan(session(.working), session(.awaitingInput, pending: question)).deliver.first)
        #expect(event.kind == .question(requestID: "q-1", prompt: "Which branch?"))
    }

    @Test func approvalQuestionsKeepTheirWordingAndLongCommandsOpenTheSession() throws {
        var request = permission()
        request.kind = .permission(command: "Run the checks?")
        #expect(plan(session(.working), session(.awaitingInput, pending: request)).deliver.first?.body == "Run the checks?")
        for prompt in ["Check changes\nthen run the tests?", String(repeating: "a", count: 65), "  "] {
            request.kind = .permission(command: prompt)
            let event = try #require(plan(session(.working), session(.awaitingInput, pending: request)).deliver.first)
            #expect(event.kind == .question(requestID: request.id, prompt: prompt))
        }
    }

    @Test func finishedAndFailedNotifyOnceOnTheWayIn() {
        #expect(plan(session(.working), session(.completed)).deliver.map(\.kind) == [.finished])
        #expect(plan(session(.working), session(.errored)).deliver.map(\.kind) == [.failed])
        // Staying there says nothing new.
        #expect(plan(session(.completed), session(.completed)).isEmpty)
        #expect(plan(session(.errored), session(.errored)).isEmpty)
        // Starting or going idle never notifies.
        #expect(plan(session(.idle), session(.working)).deliver.isEmpty)
        #expect(plan(session(.working), session(.idle)).deliver.isEmpty)
    }

    @Test func aNewRequestInTheSameWaitNotifiesAgain() {
        let first = session(.awaitingInput, pending: permission("req-1"))
        #expect(plan(first, first).isEmpty)
        #expect(plan(first, session(.awaitingInput, pending: permission("req-2"))).deliver.count == 1)
    }

    @Test func aWaitWithoutItsRequestYetSaysNeedsYouThenTheRequest() {
        let waiting = session(.awaitingInput)
        #expect(plan(session(.working), waiting).deliver.map(\.kind) == [.waiting])
        // The request arriving makes it answerable.
        #expect(plan(waiting, session(.awaitingInput, pending: permission())).deliver.map(\.category) == [.needsYou])
    }

    @Test func aSessionThatFirstAppearsNeverNotifies() {
        // A computer connecting, or the app starting: old news, not a change.
        let result = NotificationRules.plan(
            old: [], new: [session(.awaitingInput, pending: permission()), session(.completed, id: "chat-2")],
            context: .init(preferences: Self.all)
        )
        #expect(result.isEmpty)
    }

    // MARK: The open session

    @Test func theSessionOnScreenNeverNotifies() {
        let result = plan(session(.working), session(.completed), onScreen: "chat-1")
        #expect(result.deliver.isEmpty)
        #expect(result.withdraw == ["chat-1"])
        // Another session still does.
        #expect(plan(session(.working), session(.completed), onScreen: "chat-9").deliver.count == 1)
    }

    @Test func archivedAndSnoozedSessionsStayQuiet() {
        #expect(plan(session(.working), session(.completed, archived: true)).deliver.isEmpty)
        #expect(plan(session(.working), session(.errored), snoozed: ["chat-1"]).deliver.isEmpty)
    }

    // MARK: The switches

    @Test func eachCategoryHasItsSwitch() {
        let onlyNeedsYou = NotificationPreferences(categories: [.needsYou])
        #expect(plan(session(.working), session(.awaitingInput, pending: permission()), preferences: onlyNeedsYou).deliver.count == 1)
        #expect(plan(session(.working), session(.completed), preferences: onlyNeedsYou).deliver.isEmpty)
        #expect(plan(session(.working), session(.errored), preferences: onlyNeedsYou).deliver.isEmpty)
        // Nothing switched on (the start, or iOS said no): nothing.
        #expect(plan(session(.working), session(.awaitingInput, pending: permission()), preferences: .init()).deliver.isEmpty)
    }

    @Test func aComputerSwitchedOffNeverNotifies() {
        var preferences = Self.all
        preferences.mutedComputers = ["studio"]
        #expect(plan(session(.working), session(.errored), preferences: preferences).deliver.isEmpty)
        #expect(plan(session(.working, host: "air"), session(.errored, host: "air"), preferences: preferences).deliver.count == 1)
        #expect(preferences.allows(.failed, hostID: "air"))
        #expect(!preferences.allows(.failed, hostID: "studio"))
    }

    // MARK: Taking notifications back

    @Test func anAnsweredOrSeenSessionLosesItsNotification() {
        // Answered on the desktop.
        #expect(plan(session(.awaitingInput, pending: permission()), session(.working)).withdraw == ["chat-1"])
        // Seen on the desktop.
        #expect(plan(session(.completed), session(.idle)).withdraw == ["chat-1"])
        // Archived, or gone.
        #expect(plan(session(.errored), session(.errored, archived: true)).withdraw == ["chat-1"])
        let gone = NotificationRules.plan(old: [session(.completed)], new: [], context: .init(preferences: Self.all))
        #expect(gone.withdraw == ["chat-1"])
        // Nothing was up: nothing to take back.
        #expect(plan(session(.working), session(.idle)).withdraw.isEmpty)
    }

    // MARK: Links and the Live Activity

    @Test func threadLinksRoundTrip() throws {
        let url = NotificationRules.threadURL(hostID: "studio", threadID: "chat 1")
        let parsed = try #require(NotificationRules.parseThreadURL(url))
        #expect(parsed.hostID == "studio")
        #expect(parsed.threadID == "chat 1")
        #expect(NotificationRules.parseThreadURL(URL(string: "halterio://pair?x=1")!) == nil)
        #expect(NotificationRules.parseThreadURL(URL(string: "halterio://thread/only-one")!) == nil)
    }

    @Test @MainActor func theLiveActivityShowsTheTwoLatestRunning() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let names = Dictionary(workspace.hosts.map { ($0.id, $0.name) }, uniquingKeysWith: { $1 })
        let running = ActivitySummary.running(workspace.threads)
        let state = ActivitySummary.state(threads: workspace.threads, needsYou: workspace.needsYouCount, computerNames: names)
        #expect(state.running == running.count)
        #expect(state.needsYou == workspace.needsYouCount)
        #expect(state.sessions.map(\.id) == Array(running.prefix(2).map(\.id)))
        #expect(state.sessions.allSatisfy { !$0.place.isEmpty })
        // Up only in the background with something running, and switched on.
        #expect(ActivitySummary.wantsActivity(enabled: true, inBackground: true, running: 1))
        #expect(!ActivitySummary.wantsActivity(enabled: true, inBackground: false, running: 1))
        #expect(!ActivitySummary.wantsActivity(enabled: true, inBackground: true, running: 0))
        #expect(!ActivitySummary.wantsActivity(enabled: false, inBackground: true, running: 3))
    }

    @Test @MainActor func switchesStartOffAndAreKept() async {
        let suite = "notification-tests-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defer { defaults.removePersistentDomain(forName: suite) }
        let settings = NotificationSettings(defaults: defaults, permission: .notDetermined)
        #expect(settings.preferences.categories.isEmpty)
        #expect(settings.effective == NotificationPreferences())
        await settings.set(.finished, true)
        // Turning one on asked (the fixed answer here is yes).
        #expect(settings.permission == .allowed)
        await settings.set(computer: "build-box", false)
        let again = NotificationSettings(defaults: defaults, permission: .allowed)
        #expect(again.preferences.categories == [.finished])
        #expect(again.preferences.mutedComputers == ["build-box"])
        #expect(again.effective == again.preferences)
        // iOS saying no turns everything off, whatever the switches say.
        let denied = NotificationSettings(defaults: defaults, permission: .denied)
        #expect(!denied.isOn(.finished))
        #expect(denied.effective == NotificationPreferences())
    }
}
