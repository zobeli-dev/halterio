import Darwin
import LocalAuthentication
import Observation
import OSLog
import Security
import SwiftUI
import UIKit

/// Settings → Security: the optional Face ID (Touch ID, Optic ID, or
/// passcode) lock (docs/design/mobile-app.md §4.4a). A UI gate: the links,
/// notifications and the Live Activity keep running behind it.
@MainActor
@Observable
final class AppLock {
    enum Biometry: Sendable, Equatable {
        case faceID, touchID, opticID, none

        init(_ type: LABiometryType) {
            switch type {
            case .faceID: self = .faceID
            case .touchID: self = .touchID
            case .opticID: self = .opticID
            default: self = .none
            }
        }

        /// "Face ID"; the passcode when the phone has no biometrics enrolled.
        var name: String {
            switch self {
            case .faceID: "Face ID"
            case .touchID: "Touch ID"
            case .opticID: "Optic ID"
            case .none: "passcode"
            }
        }

        var symbol: String {
            switch self {
            case .faceID: "faceid"
            case .touchID: "touchid"
            case .opticID: "opticid"
            case .none: "lock"
            }
        }
    }

    enum Availability: Equatable {
        case available(Biometry)
        /// The one-line reason the switch is off and can't be turned on.
        case unavailable(Biometry, reason: String)
    }

    private(set) var state: AppLockState
    private(set) var availability: Availability
    /// The last unlock failed for a reason worth saying (not a cancel).
    private(set) var error: String?
    /// The scene is active (not the app switcher, Control Center or the
    /// background).
    private(set) var active = true

    var isLocked: Bool { state.locked }
    var isEnabled: Bool { state.enabled }
    var showsCover: Bool { state.showsCover(active: active) }

    var grace: LockGrace {
        get { state.grace }
        set {
            state.grace = newValue
            defaults.set(newValue.rawValue, forKey: Key.grace)
        }
    }

    var biometry: Biometry {
        switch availability {
        case let .available(biometry), let .unavailable(biometry, _): biometry
        }
    }

    var canTurnOn: Bool {
        if case .available = availability { return true }
        return false
    }

    /// "Require Face ID", or the device's own biometry, or the passcode.
    var title: String {
        biometry == .none ? "Require passcode" : "Require \(biometry.name)"
    }

    /// Runs after each unlock: the links and taps held while locked.
    @ObservationIgnored var onUnlock: (() -> Void)?
    /// Draws the cover over every window.
    @ObservationIgnored private lazy var cover = LockCoverWindow(lock: self)
    @ObservationIgnored var wallpaper: WallpaperStore?

    @ObservationIgnored private let defaults: UserDefaults
    /// The demo: a fixed availability and no prompts.
    @ObservationIgnored private let demo: Bool
    @ObservationIgnored private var autoPromptPending: Bool

    private nonisolated static let log = Logger(subsystem: "com.halterio", category: "lock")

    private enum Key {
        static let enabled = "lock.enabled"
        static let grace = "lock.grace"
        /// The enrolled biometrics at the last check (`LADomainState`'s hash).
        static let biometryState = "lock.biometryState"
    }

    init(defaults: UserDefaults = .standard, demoAvailability: Availability? = nil) {
        self.defaults = defaults
        demo = demoAvailability != nil
        let grace = LockGrace(rawValue: defaults.object(forKey: Key.grace) as? Int ?? LockGrace.default.rawValue) ?? .default
        let state = AppLockState(enabled: defaults.bool(forKey: Key.enabled), grace: grace)
        self.state = state
        availability = demoAvailability ?? .unavailable(.none, reason: "")
        autoPromptPending = state.locked
        if !demo { refresh() }
    }

    /// The demo's lock lives apart from the real one and starts over at each
    /// launch: on and locked for `lock`, on for `lockSettings`.
    static func demo(screen: String?) -> AppLock {
        let suite = "com.halterio.demo-lock"
        UserDefaults().removePersistentDomain(forName: suite)
        let store = UserDefaults(suiteName: suite) ?? .standard
        store.set(screen == "lock" || screen == "lockSettings", forKey: Key.enabled)
        let availability: Availability = screen == "lockUnavailable"
            ? .unavailable(.faceID, reason: "Set a passcode on this iPhone to use this.")
            : .available(.faceID)
        let lock = AppLock(defaults: store, demoAvailability: availability)
        // Settings with the lock on, already unlocked.
        if screen == "lockSettings" {
            lock.state.turnOn()
            lock.autoPromptPending = false
        }
        return lock
    }

    // MARK: Device

    /// What this phone can do now (launch, and back in front: the person may
    /// have changed Face ID or the passcode meanwhile).
    func refresh() {
        guard !demo else { return }
        let context = LAContext()
        let biometric = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
        let type = Biometry(context.biometryType)
        if context.canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) {
            availability = .available(biometric ? type : .none)
        } else {
            availability = .unavailable(type, reason: "Set a passcode on this iPhone to use this.")
        }
    }

    /// Seconds on a clock that counts through sleep and can't be set back.
    nonisolated static func now() -> TimeInterval {
        TimeInterval(clock_gettime_nsec_np(CLOCK_MONOTONIC)) / 1_000_000_000
    }

    // MARK: App state

    /// The app's window is up: cover it now if the app starts locked.
    func start() {
        changed()
    }

    func scenePhaseChanged(_ phase: ScenePhase) {
        let wasBackground = state.inBackground
        active = phase == .active
        switch phase {
        case .background:
            state.didEnterBackground(at: Self.now())
        case .active:
            refresh()
            state.willEnterForeground(at: Self.now())
            if state.locked, wasBackground { autoPromptPending = true }
            changed()
            if autoPromptPending { Task { await autoUnlock() } }
            return
        default:
            break
        }
        changed()
    }

    /// The lock screen asks once by itself when it comes up in front; after
    /// a cancel it waits for Unlock.
    func autoUnlock() async {
        guard autoPromptPending, state.locked, active, !demo else { return }
        autoPromptPending = false
        await unlock()
    }

    func unlock() async {
        guard state.locked else { return }
        if await authenticate(reason: "Unlock Halterio") { unlocked() }
    }

    /// The switch: on or off, each after a check, so nobody turns it on
    /// with someone else's face or off without the owner.
    func setEnabled(_ on: Bool) async {
        guard on != state.enabled else { return }
        if on, !canTurnOn { return }
        guard await authenticate(reason: on ? "Turn on the lock for Halterio" : "Turn off the lock for Halterio") else { return }
        if on { state.turnOn() } else { state.turnOff() }
        defaults.set(on, forKey: Key.enabled)
        if !on { defaults.removeObject(forKey: Key.biometryState) }
        changed()
    }

    private func unlocked() {
        error = nil
        changed()
        onUnlock?()
    }

    /// Face ID, Touch ID or Optic ID with the passcode as the fallback; the
    /// passcode alone when the enrolled biometrics changed since the last
    /// check (or were removed). Never unlocks without one of them.
    private func authenticate(reason: String) async -> Bool {
        if demo {
            state.beginAuthentication()
            state.endAuthentication(success: true, at: Self.now())
            return true
        }
        let context = LAContext()
        var policyError: NSError?
        guard context.canEvaluatePolicy(.deviceOwnerAuthentication, error: &policyError) else {
            refresh()
            error = "Set a passcode in iOS Settings to unlock Halterio."
            Self.log.error("Can't authenticate: \(policyError?.localizedDescription ?? "", privacy: .public)")
            return false
        }
        _ = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
        let current = context.domainState.biometry.stateHash?.base64EncodedString()
        let passcodeOnly = AppLockState.needsPasscodeOnly(known: defaults.string(forKey: Key.biometryState), current: current)
        if passcodeOnly { Self.log.info("Enrolled biometrics changed: asking for the passcode") }
        state.beginAuthentication()
        changed()
        let result = await Self.evaluate(Box(context), reason: reason, passcodeOnly: passcodeOnly)
        state.endAuthentication(success: result == nil, at: Self.now())
        if result == nil {
            defaults.set(current ?? "", forKey: Key.biometryState)
            error = nil
        } else if let message = result, !message.isEmpty {
            error = message
        }
        changed()
        return result == nil
    }

    /// `LAContext` isn't Sendable; it is used here only, one call at a time.
    private struct Box: @unchecked Sendable {
        let context: LAContext
        init(_ context: LAContext) { self.context = context }
    }

    /// nil on success; "" for a cancel; otherwise what to say.
    private nonisolated static func evaluate(_ box: Box, reason: String, passcodeOnly: Bool) async -> String? {
        do {
            let ok: Bool
            if passcodeOnly,
               let access = SecAccessControlCreateWithFlags(nil, kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly, .devicePasscode, nil) {
                ok = try await box.context.evaluateAccessControl(access, operation: .useItem, localizedReason: reason)
            } else {
                ok = try await box.context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
            }
            return ok ? nil : "Couldn’t unlock. Try again."
        } catch let error as LAError {
            switch error.code {
            case .userCancel, .systemCancel, .appCancel: return ""
            case .passcodeNotSet: return "Set a passcode in iOS Settings to unlock Halterio."
            default:
                log.error("Unlock failed: \(error.localizedDescription, privacy: .public)")
                return "Couldn’t unlock. Try again."
            }
        } catch {
            log.error("Unlock failed: \(error.localizedDescription, privacy: .public)")
            return "Couldn’t unlock. Try again."
        }
    }

    private func changed() {
        cover.update()
    }
}
