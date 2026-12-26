import Foundation

/// What the Live Activity shows, from the session list (§4.9). Pure, so it is
/// tested without ActivityKit.
enum ActivitySummary {
    /// Sessions that count as running: listed and not archived.
    static func running(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        threads
            .filter { !$0.archived && $0.indicator == .working }
            .sorted { $0.updatedAt != $1.updatedAt ? $0.updatedAt > $1.updatedAt : $0.id < $1.id }
    }

    static func state(
        threads: [ThreadSummary], needsYou: Int, computerNames: [String: String], now: Date = .now
    ) -> SessionsActivityAttributes.ContentState {
        let running = running(threads)
        let sessions = running.prefix(2).map { thread in
            let computer = thread.computerName ?? computerNames[thread.hostID] ?? ""
            let place = [thread.project.isNone ? nil : thread.project.name, computer.isEmpty ? nil : computer]
                .compactMap { $0 }.joined(separator: " · ")
            return SessionsActivityAttributes.Session(
                id: thread.id, hostID: thread.hostID, title: thread.title, place: place, activity: thread.activity
            )
        }
        return .init(running: running.count, needsYou: needsYou, sessions: Array(sessions), updatedAt: now)
    }

    /// Whether the app should have a Live Activity up: it is in the
    /// background (or a demo asks for one) and something runs.
    static func wantsActivity(enabled: Bool, inBackground: Bool, running: Int) -> Bool {
        enabled && inBackground && running > 0
    }
}
