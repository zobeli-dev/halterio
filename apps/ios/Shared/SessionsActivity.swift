import ActivityKit
import Foundation

/// The Live Activity (docs/design/mobile-app.md §4.9): how many sessions run,
/// how many need you, and the two that ran most recently. Compiled into the
/// app, which starts and updates it, and into HalterioWidgets, which draws it.
struct SessionsActivityAttributes: ActivityAttributes {
    struct Session: Codable, Hashable, Sendable, Identifiable {
        var id: String
        var hostID: String
        var title: String
        /// "web-app · Studio".
        var place: String
        /// The latest tool step ("Editing src/…"), when the computer said.
        var activity: String?

        /// `halterio://thread/<hostId>/<chatId>`.
        var url: URL? {
            var components = URLComponents()
            components.scheme = "halterio"
            components.host = "thread"
            components.path = "/\(hostID)/\(id)"
            return components.url
        }
    }

    struct ContentState: Codable, Hashable, Sendable {
        var running: Int
        var needsYou: Int
        /// At most two, most recent first.
        var sessions: [Session]
        /// When the app last wrote it. Once iOS suspends the app nothing
        /// updates it, so the activity says how old it is.
        var updatedAt: Date
    }
}
