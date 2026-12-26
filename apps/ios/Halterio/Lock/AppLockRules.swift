import Foundation

/// How long the app may stay in the background before it locks again
/// (Settings → Security → Lock). The same three as Android's `LockGrace`.
enum LockGrace: Int, CaseIterable, Identifiable, Sendable {
    case immediately = 0
    case oneMinute = 60
    case fifteenMinutes = 900

    static let `default` = LockGrace.oneMinute

    var id: Int { rawValue }
    var seconds: TimeInterval { TimeInterval(rawValue) }

    var title: String {
        switch self {
        case .immediately: "Immediately"
        case .oneMinute: "After 1 minute"
        case .fifteenMinutes: "After 15 minutes"
        }
    }
}

/// The app lock's state (docs/design/mobile-app.md §4.4a): pure, so the
/// grace period and the lock's moments are unit-tested without Face ID.
/// Times are seconds on a clock that keeps counting while the phone sleeps
/// and can't be set back (`CLOCK_MONOTONIC`); the lock is a UI gate, the
/// links keep running behind it.
struct AppLockState: Equatable, Sendable {
    private(set) var enabled: Bool
    var grace: LockGrace
    /// The lock screen is up.
    private(set) var locked: Bool
    /// When the app last left the foreground, while the lock was on.
    private(set) var backgroundedAt: TimeInterval?
    private(set) var inBackground = false
    /// Face ID (or the passcode) is on screen: leaving for it isn't leaving
    /// the app, and the privacy cover stays down.
    private(set) var authenticating = false

    /// At launch the app starts locked when the lock is on.
    init(enabled: Bool, grace: LockGrace = .default) {
        self.enabled = enabled
        self.grace = grace
        locked = enabled
    }

    mutating func didEnterBackground(at now: TimeInterval) {
        inBackground = true
        guard enabled, backgroundedAt == nil else { return }
        backgroundedAt = now
    }

    /// Back in front: locks when the app was away for the grace period or
    /// longer. A clock that went backwards locks too.
    mutating func willEnterForeground(at now: TimeInterval) {
        inBackground = false
        // The prompt's own trip out (Android's credential screen) is decided
        // when it answers.
        if authenticating { return }
        settle(at: now)
    }

    mutating func beginAuthentication() {
        authenticating = true
    }

    /// The prompt answered. A success unlocks; a cancel or failure leaves
    /// things as they were, and if the app was away meanwhile, the grace
    /// period counts that time.
    mutating func endAuthentication(success: Bool, at now: TimeInterval) {
        authenticating = false
        if success {
            locked = false
            backgroundedAt = nil
        } else if !inBackground {
            settle(at: now)
        }
    }

    /// Turned on in Settings, after a check: unlocked, from now.
    mutating func turnOn() {
        enabled = true
        locked = false
        backgroundedAt = nil
    }

    /// Turned off in Settings, after a check.
    mutating func turnOff() {
        enabled = false
        locked = false
        backgroundedAt = nil
    }

    /// Whether the cover hides the app: while locked, and, with the lock
    /// on, whenever the app isn't active (the app switcher's snapshot is
    /// taken then), unless the cause is our own prompt.
    func showsCover(active: Bool) -> Bool {
        locked || (enabled && !active && !authenticating)
    }

    private mutating func settle(at now: TimeInterval) {
        guard enabled, let since = backgroundedAt else {
            backgroundedAt = nil
            return
        }
        let away = now - since
        if away < 0 || away >= grace.seconds { locked = true }
        backgroundedAt = nil
    }

    /// The enrolled faces or fingers changed since the last unlock: the next
    /// unlock takes the passcode, not biometrics. `known` is what was stored
    /// at the last unlock ("" for no biometrics, nil for never recorded).
    static func needsPasscodeOnly(known: String?, current: String?) -> Bool {
        guard let known else { return false }
        return known != (current ?? "")
    }
}
