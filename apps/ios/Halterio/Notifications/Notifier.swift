import ActivityKit
import Foundation
import OSLog
import UIKit
import UserNotifications

/// Raises local notifications from the open link and keeps the Live Activity
/// (docs/design/mobile-app.md §4.9, §7 path 1). No server: it works while the
/// app runs, in front or just after it went to the background. Once iOS
/// suspends the app, nothing arrives and the activity stops updating until
/// the app runs again.
@MainActor
final class Notifier: NSObject {
    let settings: NotificationSettings
    private weak var app: AppModel?
    private var workspace: Workspace? { app?.workspace }
    private let center = UNUserNotificationCenter.current()

    /// The app is in front (scene active).
    private(set) var inForeground = true
    /// Notifications that said "Needs you" before their request arrived,
    /// held a moment so the request can make them answerable.
    private var waiting: [String: Task<Void, Never>] = [:]
    /// Sessions whose plain "Needs you" was shown: their request replaces it
    /// without a second sound.
    private var shownWaiting: Set<String> = []
    private var lastOnScreen: String?
    private var activity: Activity<SessionsActivityAttributes>?
    private var activityState: SessionsActivityAttributes.ContentState?
    private var activityUpdate: Task<Void, Never>?
    /// A demo screen keeps a sample activity up in front.
    private var demoActivity = false
    private var backgroundTask: UIBackgroundTaskIdentifier = .invalid

    private static let log = Logger(subsystem: "com.halterio", category: "notifications")
    static let identifierPrefix = "session."

    enum Action {
        static let allow = "allow"
        static let deny = "deny"
        static let open = "open"
    }

    enum CategoryID {
        static let permission = "needs-you.permission"
        static let question = "needs-you.question"
        static let waiting = "needs-you"
        static let finished = "finished"
        static let failed = "failed"
    }

    init(settings: NotificationSettings) {
        self.settings = settings
        super.init()
    }

    /// Before the app finishes launching: iOS hands a lock-screen answer to
    /// the delegate set by then.
    func attach(to app: AppModel) {
        self.app = app
        center.delegate = self
        center.setNotificationCategories(Self.categories)
        app.workspace.onThreadsChange = { [weak self] old in self?.threadsChanged(old: old) }
        adoptActivities()
        Task { await settings.refresh() }
    }

    static var categories: Set<UNNotificationCategory> {
        // Answering from the lock screen asks for Face ID or the passcode.
        let allow = UNNotificationAction(identifier: Action.allow, title: "Allow", options: [.authenticationRequired])
        let deny = UNNotificationAction(identifier: Action.deny, title: "Deny", options: [.authenticationRequired, .destructive])
        let open = UNNotificationAction(identifier: Action.open, title: "Open", options: [.foreground])
        return [
            UNNotificationCategory(identifier: CategoryID.permission, actions: [allow, deny], intentIdentifiers: []),
            UNNotificationCategory(identifier: CategoryID.question, actions: [open], intentIdentifiers: []),
            UNNotificationCategory(identifier: CategoryID.waiting, actions: [open], intentIdentifiers: []),
            UNNotificationCategory(identifier: CategoryID.finished, actions: [], intentIdentifiers: []),
            UNNotificationCategory(identifier: CategoryID.failed, actions: [], intentIdentifiers: []),
        ]
    }

    // MARK: App state

    func scenePhaseChanged(active: Bool, background: Bool) {
        let wasForeground = inForeground
        inForeground = active
        if active {
            endBackgroundTask()
            Task { await settings.refresh() }
            withdrawOnScreen()
        } else if background, wasForeground || backgroundTask == .invalid {
            // A little longer on the link after leaving: notifications for
            // what happens in the next half minute or so (§7 path 1).
            beginBackgroundTask()
        }
        updateActivity()
    }

    private func beginBackgroundTask() {
        guard backgroundTask == .invalid else { return }
        backgroundTask = UIApplication.shared.beginBackgroundTask(withName: "Halterio link") { [weak self] in
            MainActor.assumeIsolated { self?.endBackgroundTask() }
        }
    }

    private func endBackgroundTask() {
        guard backgroundTask != .invalid else { return }
        // A last write, so the activity says when it was right.
        pushActivity(force: true)
        UIApplication.shared.endBackgroundTask(backgroundTask)
        backgroundTask = .invalid
    }

    // MARK: Sessions → notifications

    private func threadsChanged(old: [ThreadSummary]) {
        guard let workspace else { return }
        // The last launch's list says nothing about what runs or waits: a
        // Live Activity from before stays until a computer does.
        if !workspace.threads.isEmpty, workspace.threads.allSatisfy(\.saved) { return }
        let context = NotificationRules.Context(
            preferences: settings.effective,
            onScreen: inForeground ? workspace.openThreadID : nil,
            snoozed: Set(workspace.threads.filter { workspace.isSnoozed($0) }.map(\.id)),
            computerNames: Dictionary(workspace.hosts.map { ($0.id, $0.name) }, uniquingKeysWith: { $1 })
        )
        let plan = NotificationRules.plan(
            old: old.map(NotificationRules.Snapshot.init), new: workspace.threads.map(NotificationRules.Snapshot.init), context: context
        )
        withdraw(plan.withdraw)
        for event in plan.deliver { deliver(event) }
        withdrawOnScreen()
        updateActivity()
    }

    /// Opening a session takes its notification off the list.
    private func withdrawOnScreen() {
        let onScreen = inForeground ? workspace?.openThreadID : nil
        defer { lastOnScreen = onScreen }
        if let onScreen, onScreen != lastOnScreen { withdraw([onScreen]) }
    }

    private func deliver(_ event: NotificationEvent) {
        waiting.removeValue(forKey: event.threadID)?.cancel()
        if case .waiting = event.kind {
            // Give the request a moment to arrive, then say what is known.
            waiting[event.threadID] = Task { [weak self] in
                try? await Task.sleep(for: .seconds(2))
                guard !Task.isCancelled, let self else { return }
                self.waiting[event.threadID] = nil
                self.shownWaiting.insert(event.threadID)
                await self.post(event)
            }
            return
        }
        let quiet = shownWaiting.remove(event.threadID) != nil && event.category == .needsYou
        Task { await post(event, quiet: quiet) }
    }

    private func withdraw(_ threadIDs: [String]) {
        guard !threadIDs.isEmpty else { return }
        for id in threadIDs {
            waiting.removeValue(forKey: id)?.cancel()
            shownWaiting.remove(id)
        }
        center.removeDeliveredNotifications(withIdentifiers: threadIDs.map { Self.identifierPrefix + $0 })
    }

    /// A device asks to join the account (account lock, one-connection-model.md
    /// §6): opening it shows Settings, where Approve and Deny are.
    func postJoinRequest(_ request: JoinRequest) async {
        let content = UNMutableNotificationContent()
        content.title = request.title
        content.body = "\(request.kindLabel) · Code \(request.code). Approve or deny it in Settings."
        content.sound = .default
        content.userInfo = ["joinRequest": request.id]
        let id = "join.\(request.id)"
        try? await center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil))
    }

    private func openSettings() {
        app?.tab = .settings
    }

    /// One notification per session: a newer one replaces the older.
    func post(_ event: NotificationEvent, quiet: Bool = false) async {
        let content = UNMutableNotificationContent()
        content.title = event.title
        content.subtitle = [event.computer, event.category.title].filter { !$0.isEmpty }.joined(separator: " · ")
        content.body = event.body
        content.threadIdentifier = event.hostID
        content.sound = quiet ? nil : .default
        content.userInfo = ["threadID": event.threadID, "hostID": event.hostID, "requestID": event.requestID ?? ""]
        content.categoryIdentifier = switch event.kind {
        case .permission: CategoryID.permission
        case .question: CategoryID.question
        case .waiting: CategoryID.waiting
        case .finished: CategoryID.finished
        case .failed: CategoryID.failed
        }
        let request = UNNotificationRequest(identifier: Self.identifierPrefix + event.threadID, content: content, trigger: nil)
        try? await center.add(request)
    }

    // MARK: Answers

    private func handle(action: String, threadID: String, hostID: String, requestID: String) async {
        switch action {
        case Action.allow, Action.deny:
            await answer(threadID: threadID, hostID: hostID, requestID: requestID, decision: action == Action.allow ? .allow : .deny)
        default:
            app?.openFromNotification(hostID: hostID, threadID: threadID)
        }
    }

    /// Allow or Deny from the notification: the app may have just been
    /// woken for it, so wait for the link and the request, answer, and wait
    /// for the computer to take it.
    private func answer(threadID: String, hostID: String, requestID: String, decision: Workspace.Decision) async {
        guard let app, let workspace else { return }
        let task = UIApplication.shared.beginBackgroundTask(withName: "Halterio answer")
        defer { UIApplication.shared.endBackgroundTask(task) }
        app.live?.reconnectNow()
        let deadline = Date.now.addingTimeInterval(12)
        var step = NotificationRules.Answer.wait
        while Date.now < deadline {
            let online = workspace.hosts.first(where: { $0.id == hostID })?.link.isOnline == true
            step = NotificationRules.answer(requestID: requestID, thread: workspace.thread(threadID), online: online)
            if step != .wait { break }
            try? await Task.sleep(for: .milliseconds(200))
        }
        switch step {
        // Answered somewhere else already: nothing to do.
        case .answered:
            return
        // MB-2: another request waits now. It gets its own notification; this one never answers it.
        case .replaced:
            await tell(
                threadID: threadID, hostID: hostID, requestID: requestID,
                title: workspace.thread(threadID)?.title ?? "A session needs you",
                body: "That request was answered. A new one is waiting: open the session to see it."
            )
            return
        // Only the request this notification showed, by its id.
        case .answer:
            if await workspace.respondNow(to: threadID, decision, requestID: requestID) { return }
        case .wait:
            break
        }
        let computer = workspace.host(hostID)?.name ?? "the computer"
        await tell(
            threadID: threadID, hostID: hostID, requestID: requestID,
            title: workspace.thread(threadID)?.title ?? "Couldn’t answer",
            body: "Couldn’t reach \(computer). Open the session to answer."
        )
    }

    /// Replace the session's notification with `body`, opening the session.
    private func tell(threadID: String, hostID: String, requestID: String, title: String, body: String) async {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.threadIdentifier = hostID
        content.userInfo = ["threadID": threadID, "hostID": hostID, "requestID": requestID]
        content.categoryIdentifier = CategoryID.waiting
        try? await center.add(UNNotificationRequest(identifier: Self.identifierPrefix + threadID, content: content, trigger: nil))
    }

    // MARK: Live Activity

    /// Activities left from an earlier run of the app: keep one, end the rest.
    private func adoptActivities() {
        let existing = Activity<SessionsActivityAttributes>.activities
        activity = existing.first
        for extra in existing.dropFirst() {
            let box = ActivityBox(extra)
            Task { await Self.end(box, nil) }
        }
    }

    private func updateActivity() {
        guard let workspace else { return }
        let names = Dictionary(workspace.hosts.map { ($0.id, $0.name) }, uniquingKeysWith: { $1 })
        let state = ActivitySummary.state(threads: workspace.threads, needsYou: workspace.needsYouCount, computerNames: names)
        let allowed = settings.liveActivity && ActivityAuthorizationInfo().areActivitiesEnabled
        // It starts when the app leaves the front; once up, it stays while
        // something runs, in front or not, and ends when nothing does.
        let wanted = ActivitySummary.wantsActivity(
            enabled: allowed, inBackground: !inForeground || activity != nil || demoActivity, running: state.running
        )
        if !wanted {
            endActivity()
            return
        }
        activityState = state
        if activity == nil {
            startActivity(state)
        } else {
            pushActivity(force: false)
        }
    }

    private func startActivity(_ state: SessionsActivityAttributes.ContentState) {
        do {
            activity = try Activity.request(
                attributes: SessionsActivityAttributes(),
                content: ActivityContent(state: state, staleDate: Self.staleDate(state.updatedAt))
            )
            Self.log.info("Live Activity started: \(state.running) running, \(state.needsYou) need you")
        } catch {
            Self.log.error("Live Activity not started: \(error.localizedDescription, privacy: .public)")
            // In the background iOS refuses a new one; the next change in
            // front, or the next time the app leaves it, tries again.
            activity = nil
        }
    }

    /// Coalesce bursts: at most one write a second, and none that changes
    /// nothing but the time.
    private func pushActivity(force: Bool) {
        guard let activity, let state = activityState else { return }
        if !force {
            var shown = activity.content.state
            shown.updatedAt = state.updatedAt
            if shown == state { return }
        }
        activityUpdate?.cancel()
        let box = ActivityBox(activity)
        activityUpdate = Task { [weak self] in
            if !force { try? await Task.sleep(for: .seconds(1)) }
            guard !Task.isCancelled, let self, let state = self.activityState else { return }
            await Self.update(box, ActivityContent(state: state, staleDate: Self.staleDate(state.updatedAt)))
        }
    }

    private func endActivity() {
        activityUpdate?.cancel()
        guard let activity else { return }
        Self.log.info("Live Activity ended")
        self.activity = nil
        activityState = nil
        let final = activity.content
        let box = ActivityBox(activity)
        Task { await Self.end(box, final) }
    }

    /// ActivityKit's `Activity` isn't Sendable; its calls are made off the
    /// main actor through this box, one at a time from here.
    private struct ActivityBox: @unchecked Sendable {
        let activity: Activity<SessionsActivityAttributes>
        init(_ activity: Activity<SessionsActivityAttributes>) { self.activity = activity }
    }

    private nonisolated static func update(_ box: ActivityBox, _ content: ActivityContent<SessionsActivityAttributes.ContentState>) async {
        await box.activity.update(content)
    }

    private nonisolated static func end(_ box: ActivityBox, _ content: ActivityContent<SessionsActivityAttributes.ContentState>?) async {
        await box.activity.end(content, dismissalPolicy: .immediate)
    }

    /// After this the activity says when it was last right, not "now".
    static func staleDate(_ updated: Date) -> Date { updated.addingTimeInterval(10 * 60) }

    // MARK: Demo

    /// Demo screens: a sample Live Activity, and sample notifications a few
    /// seconds after launch (time to go to the Home Screen or lock).
    func applyDemo(screen: String?) {
        guard let workspace else { return }
        switch screen {
        case "liveActivity":
            demoActivity = true
            updateActivity()
        case "notificationSample":
            Task {
                try? await Task.sleep(for: .seconds(4))
                let names = Dictionary(workspace.hosts.map { ($0.id, $0.name) }, uniquingKeysWith: { $1 })
                for thread in workspace.threads where thread.pending != nil || thread.indicator == .completed {
                    let next = NotificationRules.Snapshot(thread)
                    var previous = next
                    previous.indicator = .working
                    previous.pending = nil
                    guard var event = NotificationRules.event(from: previous, to: next) else { continue }
                    event.computer = names[thread.hostID] ?? ""
                    await post(event)
                }
            }
        default: break
        }
    }
}

extension NotificationEvent {
    var requestID: String? {
        switch kind {
        case let .permission(id, _), let .question(id, _): id
        default: nil
        }
    }
}

extension Notifier: UNUserNotificationCenterDelegate {
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions {
        let threadID = notification.request.content.userInfo["threadID"] as? String
        return await MainActor.run {
            // The session on screen says it itself.
            if let threadID, inForeground, workspace?.openThreadID == threadID { return [] }
            return [.banner, .list, .sound]
        }
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let info = response.notification.request.content.userInfo
        let threadID = info["threadID"] as? String ?? ""
        let hostID = info["hostID"] as? String ?? ""
        let requestID = info["requestID"] as? String ?? ""
        let action = response.actionIdentifier
        if info["joinRequest"] is String {
            await openSettings()
            return
        }
        guard !threadID.isEmpty else { return }
        await handle(action: action, threadID: threadID, hostID: hostID, requestID: requestID)
    }
}
