import Foundation

/// What a notification is about (docs/design/mobile-app.md §4.9). Each one
/// has its own switch in Settings → Notifications.
enum NotificationCategory: String, Sendable, Hashable, CaseIterable, Identifiable {
    /// A permission request or a question.
    case needsYou
    /// A turn ended and nobody has seen it.
    case finished
    /// The session stopped with an error.
    case failed

    var id: String { rawValue }

    var title: String {
        switch self {
        case .needsYou: "Needs you"
        case .finished: "Finished"
        case .failed: "Failed"
        }
    }

    var detail: String {
        switch self {
        case .needsYou: "An agent asks for permission or has a question."
        case .finished: "A session’s turn ended and you haven’t seen it."
        case .failed: "A session stopped with an error."
        }
    }
}

/// One notification to raise for a session.
struct NotificationEvent: Sendable, Hashable {
    enum Kind: Sendable, Hashable {
        /// Answerable from the notification: Allow / Deny.
        case permission(requestID: String, command: String)
        /// A question: the notification opens the session.
        case question(requestID: String, prompt: String)
        /// Needs you, but the request itself hasn't arrived yet (the
        /// transcript that carries it is still on its way).
        case waiting
        case finished
        case failed
    }

    var kind: Kind
    var threadID: String
    var hostID: String
    var title: String
    /// The computer it runs on, for the subtitle.
    var computer: String

    var category: NotificationCategory {
        switch kind {
        case .permission, .question, .waiting: .needsYou
        case .finished: .finished
        case .failed: .failed
        }
    }

    /// The notification's text under the session title.
    var body: String {
        switch kind {
        case let .permission(_, command):
            if command.isEmpty { "Asks for permission." }
            else if command.hasSuffix("?") { command }
            else { "Wants to run \(command)" }
        case let .question(_, prompt): prompt.isEmpty ? "Has a question for you." : prompt
        case .waiting: "Waiting on you."
        case .finished: "The turn ended."
        case .failed: "Stopped with an error."
        }
    }

    /// `halterio://thread/<hostId>/<chatId>`, what tapping it opens.
    var url: URL { NotificationRules.threadURL(hostID: hostID, threadID: threadID) }
}

/// What the person allowed: the switches in Settings → Notifications.
struct NotificationPreferences: Sendable, Hashable {
    var categories: Set<NotificationCategory> = []
    /// Computers (host ids) whose sessions never notify.
    var mutedComputers: Set<String> = []

    func allows(_ category: NotificationCategory, hostID: String) -> Bool {
        categories.contains(category) && !mutedComputers.contains(hostID)
    }
}

/// What a change of the session list raises and takes back.
struct NotificationPlan: Sendable, Hashable {
    var deliver: [NotificationEvent] = []
    /// Sessions whose notification no longer says anything true (answered
    /// or seen elsewhere, archived), to be removed from the list.
    var withdraw: [String] = []

    var isEmpty: Bool { deliver.isEmpty && withdraw.isEmpty }
}

/// Which session changes notify (§4.9). Pure, so the decisions are tested
/// without a notification center; the same rules as the Android app's
/// `NotificationRules`.
enum NotificationRules {
    /// The facts about one session the rules look at.
    struct Snapshot: Sendable, Hashable {
        var id: String
        var hostID: String
        var title: String
        var indicator: ChatIndicator
        var pending: PendingRequest?
        var archived: Bool
        /// The last launch's row, not the computer's word.
        var saved = false

        init(_ thread: ThreadSummary) {
            id = thread.id
            hostID = thread.hostID
            title = thread.title
            indicator = thread.indicator
            pending = thread.pending
            archived = thread.archived
            saved = thread.saved
        }

        init(id: String, hostID: String, title: String, indicator: ChatIndicator, pending: PendingRequest? = nil, archived: Bool = false) {
            self.id = id
            self.hostID = hostID
            self.title = title
            self.indicator = indicator
            self.pending = pending
            self.archived = archived
        }

        /// While it waits on the person: its request's id, or `*` until the
        /// request arrives. A new key is a new thing to answer.
        var needsYouKey: String? {
            guard indicator == .awaitingInput else { return nil }
            return pending?.id ?? "*"
        }
    }

    /// Everything around the change the rules need besides the sessions.
    struct Context: Sendable {
        var preferences: NotificationPreferences
        /// The session open on screen while the app is in front: it never
        /// notifies, the person is looking at it.
        var onScreen: String?
        /// Sessions a snooze hides now.
        var snoozed: Set<String> = []
        /// Host id → computer name.
        var computerNames: [String: String] = [:]
    }

    /// The plan for the session list going from `old` to `new`. A session
    /// notifies when it *moves into* Needs you (or to a new request), Finished
    /// or Failed. One that first appears (a computer connecting, the app
    /// starting) never does: that is old news, not a change.
    static func plan(old: [Snapshot], new: [Snapshot], context: Context) -> NotificationPlan {
        var plan = NotificationPlan()
        let before = Dictionary(old.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        let after = Set(new.map(\.id))
        for session in new {
            // What the last launch's list turns into isn't news.
            guard let previous = before[session.id], !previous.saved else { continue }
            if let event = event(from: previous, to: session) {
                if session.archived || context.snoozed.contains(session.id) || session.id == context.onScreen {
                    // Nothing to say: but don't leave an older one standing.
                    plan.withdraw.append(session.id)
                    continue
                }
                guard context.preferences.allows(event.category, hostID: session.hostID) else { continue }
                var event = event
                event.computer = context.computerNames[session.hostID] ?? ""
                plan.deliver.append(event)
            } else if isWithdrawn(from: previous, to: session) {
                plan.withdraw.append(session.id)
            }
        }
        // A session that went away (archived elsewhere, deleted).
        for session in old where !after.contains(session.id) && isNotable(session) {
            plan.withdraw.append(session.id)
        }
        return plan
    }

    /// The notification a session's change raises, before the switches.
    static func event(from old: Snapshot, to new: Snapshot) -> NotificationEvent? {
        func make(_ kind: NotificationEvent.Kind) -> NotificationEvent {
            NotificationEvent(kind: kind, threadID: new.id, hostID: new.hostID, title: new.title, computer: "")
        }
        if let key = new.needsYouKey, key != old.needsYouKey {
            switch new.pending?.kind {
            case let .permission(command)?:
                // The system can truncate a notification. Keep quick actions
                // for short single-line prompts only, as on Android.
                if command.utf16.count > 64 || command.contains(where: \.isNewline)
                    || command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    return make(.question(requestID: key, prompt: command))
                }
                return make(.permission(requestID: key, command: command))
            case let .question(prompt, _)?: return make(.question(requestID: key, prompt: prompt))
            case nil: return make(.waiting)
            }
        }
        if new.indicator == .completed, old.indicator != .completed { return make(.finished) }
        if new.indicator == .errored, old.indicator != .errored { return make(.failed) }
        return nil
    }

    /// Whether `old`'s notification stopped being true: its request was
    /// answered, its finished turn or error was seen, or it was archived.
    /// What an Allow or Deny tapped on a notification does with the session as it stands now (MB-2).
    enum Answer: Equatable {
        /// Its request is the one pending: answer it, by its id.
        case answer
        /// Not known yet (the link or the transcript is on its way): look again.
        case wait
        /// Answered somewhere else, and nothing waits.
        case answered
        /// A different request waits now: never answer it from this notification.
        case replaced
    }

    /// MB-2: a notification answers only the request it showed. A phone that
    /// slept through the change may still show "Wants to run `ls`" while the
    /// agent now asks for `git push --force`: Allow must not approve that.
    static func answer(requestID: String, thread: ThreadSummary?, online: Bool) -> Answer {
        let pending = thread?.pending
        if !requestID.isEmpty, pending?.id == requestID { return .answer }
        guard let thread, !thread.saved, online else { return .wait }
        if pending != nil { return .replaced }
        if thread.indicator != .awaitingInput { return .answered }
        return .wait
    }

    static func isWithdrawn(from old: Snapshot, to new: Snapshot) -> Bool {
        guard isNotable(old) else { return false }
        if new.archived { return true }
        if old.needsYouKey != nil { return new.needsYouKey == nil }
        return new.indicator != old.indicator
    }

    private static func isNotable(_ session: Snapshot) -> Bool {
        session.needsYouKey != nil || session.indicator == .completed || session.indicator == .errored
    }

    /// The deep link a notification and the Live Activity open.
    static func threadURL(hostID: String, threadID: String) -> URL {
        var components = URLComponents()
        components.scheme = "halterio"
        components.host = "thread"
        components.percentEncodedPath = "/" + [hostID, threadID].map { $0.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed.subtracting(["/"])) ?? $0 }.joined(separator: "/")
        return components.url ?? URL(string: "halterio://thread")!
    }

    /// `halterio://thread/<hostId>/<chatId>` → (host, chat).
    static func parseThreadURL(_ url: URL) -> (hostID: String, threadID: String)? {
        guard url.scheme == "halterio", url.host() == "thread" else { return nil }
        let parts = url.path(percentEncoded: false).split(separator: "/").map(String.init)
        guard parts.count == 2, !parts[0].isEmpty, !parts[1].isEmpty else { return nil }
        return (parts[0], parts[1])
    }
}
