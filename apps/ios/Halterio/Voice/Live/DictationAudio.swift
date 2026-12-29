// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
@preconcurrency import AVFoundation
import Foundation
import os
import Synchronization
import UIKit

/// How a recording ended, which decides how long its audio session stays
/// ready for the next press (`DictationHoldPolicy`).
enum DictationEnd: String, Equatable, Sendable {
    /// Cancelled or discarded: nothing was kept.
    case cancel
    /// Stopped into the draft, to edit or send later.
    case insert
    /// Sent as a message.
    case send
    /// Interrupted (a phone call, Siri, a route change) or the recognizer
    /// failed: never held.
    case failed
}

/// Why a held session ends before its time runs out.
enum DictationHoldRelease: String, Equatable, Sendable {
    /// The composer sent a message. Ends only a hold kept after an insert.
    case sent
    /// The person left the session. Ends only a hold kept after an insert.
    case left
    case expired
    case background
    /// Another app started playing (`silenceSecondaryAudioHintNotification`).
    case silenced
    /// Someone else claimed the shared session (`DictationAudioSession.owner`).
    case claimed
    case interrupted

    /// Whether it ends a hold kept after `end`.
    func ends(_ end: DictationEnd) -> Bool {
        switch self {
        case .sent, .left: end == .insert
        default: true
        }
    }
}

/// How long the audio session stays ready after a recording, in seconds.
enum DictationAudioTimes {
    static let cancelHold: TimeInterval = 10
    static let insertHold: TimeInterval = 15
    static let insertMediaHold: TimeInterval = 8
    static let sendHold: TimeInterval = 12
    static let sendMediaHold: TimeInterval = 0
    static let sendMediaRepeatHold: TimeInterval = 6
    /// A shorter press is treated like a cancel: another try usually follows.
    static let shortPress: TimeInterval = 1.5
    /// A second press this soon after the last is part of the same burst.
    static let repeatWindow: TimeInterval = 15
}

/// Activating or deactivating play-and-record makes iOS reconfigure the
/// route, and on AirPods that restarts the Bluetooth stream: whatever is
/// playing drops out for about half a second. Keeping the session active
/// (mic off, nothing recorded) for a while after a recording means the next
/// press reconfigures nothing, but a hold that outlives its use only moves
/// the blip later, onto the song. So the hold fits how the press ended.
enum DictationHoldPolicy {
    static func seconds(
        for end: DictationEnd,
        recorded: TimeInterval,
        otherAudio: Bool,
        backToBack: Bool
    ) -> TimeInterval {
        typealias T = DictationAudioTimes
        switch end {
        case .failed: return 0
        case .cancel: return T.cancelHold
        case .insert where recorded < T.shortPress,
                  .send where recorded < T.shortPress:
            // A cancel or a quick press is usually followed by another try.
            return T.cancelHold
        case .insert: return otherAudio ? T.insertMediaHold : T.insertHold
        case .send:
            guard otherAudio else { return T.sendHold }
            return backToBack ? T.sendMediaRepeatHold : T.sendMediaHold
        }
    }
}

protocol DictationAudioSessionControlling: Sendable {
    var category: AVAudioSession.Category { get }
    var mode: AVAudioSession.Mode { get }
    var categoryOptions: AVAudioSession.CategoryOptions { get }
    var isOtherAudioPlaying: Bool { get }
    var sampleRate: Double { get }
    var ioBufferDuration: TimeInterval { get }
    var preferredSampleRate: Double { get }
    var preferredIOBufferDuration: TimeInterval { get }
    var allowHapticsAndSystemSoundsDuringRecording: Bool { get }
    var prefersNoInterruptionsFromSystemAlerts: Bool { get }
    var preferredInputPortType: AVAudioSession.Port? { get }
    var availableInputPortTypes: [AVAudioSession.Port] { get }
    /// The current route, for content-free logging.
    var outputPortTypes: [AVAudioSession.Port] { get }
    var inputPortTypes: [AVAudioSession.Port] { get }

    func setCategory(
        _ category: AVAudioSession.Category,
        mode: AVAudioSession.Mode,
        options: AVAudioSession.CategoryOptions
    ) throws
    func setPreferredSampleRate(_ sampleRate: Double) throws
    func setPreferredIOBufferDuration(_ duration: TimeInterval) throws
    func setAllowHapticsAndSystemSoundsDuringRecording(_ value: Bool) throws
    func setPrefersNoInterruptionsFromSystemAlerts(_ value: Bool) throws
    func setPreferredInput(_ portType: AVAudioSession.Port) throws
    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws
}

struct LiveDictationAudioSession: DictationAudioSessionControlling {
    private var session: AVAudioSession { .sharedInstance() }

    var category: AVAudioSession.Category { session.category }
    var mode: AVAudioSession.Mode { session.mode }
    var categoryOptions: AVAudioSession.CategoryOptions { session.categoryOptions }
    var isOtherAudioPlaying: Bool { session.isOtherAudioPlaying }
    var sampleRate: Double { session.sampleRate }
    var ioBufferDuration: TimeInterval { session.ioBufferDuration }
    var preferredSampleRate: Double { session.preferredSampleRate }
    var preferredIOBufferDuration: TimeInterval { session.preferredIOBufferDuration }
    var allowHapticsAndSystemSoundsDuringRecording: Bool { session.allowHapticsAndSystemSoundsDuringRecording }
    var prefersNoInterruptionsFromSystemAlerts: Bool { session.prefersNoInterruptionsFromSystemAlerts }
    var preferredInputPortType: AVAudioSession.Port? { session.preferredInput?.portType }
    var availableInputPortTypes: [AVAudioSession.Port] { session.availableInputs?.map(\.portType) ?? [] }
    var outputPortTypes: [AVAudioSession.Port] { session.currentRoute.outputs.map(\.portType) }
    var inputPortTypes: [AVAudioSession.Port] { session.currentRoute.inputs.map(\.portType) }

    func setCategory(
        _ category: AVAudioSession.Category,
        mode: AVAudioSession.Mode,
        options: AVAudioSession.CategoryOptions
    ) throws {
        try session.setCategory(category, mode: mode, options: options)
    }

    func setPreferredSampleRate(_ sampleRate: Double) throws {
        try session.setPreferredSampleRate(sampleRate)
    }

    func setPreferredIOBufferDuration(_ duration: TimeInterval) throws {
        try session.setPreferredIOBufferDuration(duration)
    }

    func setAllowHapticsAndSystemSoundsDuringRecording(_ value: Bool) throws {
        try session.setAllowHapticsAndSystemSoundsDuringRecording(value)
    }

    func setPrefersNoInterruptionsFromSystemAlerts(_ value: Bool) throws {
        try session.setPrefersNoInterruptionsFromSystemAlerts(value)
    }

    func setPreferredInput(_ portType: AVAudioSession.Port) throws {
        guard let port = session.availableInputs?.first(where: { $0.portType == portType }) else { return }
        try session.setPreferredInput(port)
    }

    func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws {
        if active {
            try session.setActive(true)
        } else {
            try session.setActive(false, options: options)
        }
    }
}

/// Who owns the app's shared audio session: each press claims it, and one that
/// claimed it earlier leaves it alone from then on.
enum DictationAudioSession {
    private static let claims = Mutex(0)

    static var owner: Int { claims.withLock { $0 } }

    static func claim() -> Int {
        claims.withLock {
            $0 += 1
            return $0
        }
    }
}

/// Dictation's use of the shared audio session: set up for a recording, then
/// held ready for a while after it (`DictationHoldPolicy`) or deactivated.
///
/// Dictation listens alongside whatever is playing, and never as a call.
/// `.record` would silence other apps (music stops in the car). Bluetooth
/// HFP would switch a car or headset into hands-free
/// mode and take over its audio. So: play-and-record that mixes with others,
/// Bluetooth only as A2DP output, the speaker rather than the earpiece on a
/// bare iPhone, and a wired or USB mic if there is one, else the iPhone's own.
///
/// Every change to the session runs in order on one serial queue, never on
/// the main thread: deactivating can block for a while.
final class DictationAudio: @unchecked Sendable {
    struct Environment: @unchecked Sendable {
        var session: any DictationAudioSessionControlling
        /// Who owns the shared session (`DictationAudioSession.owner`): a press
        /// claiming it bumps it.
        var generation: @Sendable () -> Int
        /// Seconds on a monotonic clock.
        var uptime: @Sendable () -> TimeInterval
        var sleep: @Sendable (Duration) async throws -> Void
        var notifications: NotificationCenter
        /// Where the session is changed, in order. `nil` changes it on the
        /// calling thread.
        var queue: DispatchQueue?
        /// One content-free line: port types, counts, durations.
        var log: @Sendable (String) -> Void

        static var live: Self {
            Self(
                session: LiveDictationAudioSession(),
                generation: { DictationAudioSession.owner },
                uptime: { ProcessInfo.processInfo.systemUptime },
                sleep: { try await Task.sleep(for: $0) },
                notifications: .default,
                queue: DispatchQueue(label: "com.halterio.dictation-audio", qos: .userInitiated),
                log: { dictationLog.info("\($0, privacy: .public)") }
            )
        }
    }

    /// One per process, like the session it changes.
    static let shared = DictationAudio(.live)

    static let categoryOptions: AVAudioSession.CategoryOptions = [.mixWithOthers, .allowBluetoothA2DP, .defaultToSpeaker]

    /// The sample rate and I/O buffer dictation asked for; `0` asks for none.
    struct Preferred: Equatable, Sendable {
        var rate: Double
        var buffer: TimeInterval
    }

    /// A session kept active after a recording.
    struct Hold: Equatable, Sendable {
        var id: Int
        var end: DictationEnd
        var seconds: TimeInterval
        var otherAudio: Bool
        var generation: Int
        var startedAt: TimeInterval
        var preferred: Preferred
    }

    private struct Recording {
        var id: Int
        var generation: Int
        var startedAt: TimeInterval
        var stoppedAt: TimeInterval?
        var backToBack: Bool
        var preferred: Preferred
        /// What happened while it ran or finalized that rules out a hold after
        /// it (`DictationHoldRelease.ends`).
        var pending: [DictationHoldRelease] = []
    }

    private let environment: Environment
    /// Recursive: AVAudioSession may post a notification on the calling thread.
    private let lock = NSRecursiveLock()
    private var recording: Recording?
    private var held: Hold?
    private var timer: Task<Void, Never>?
    private var lastEnded: TimeInterval?
    private var nextID = 0
    private var isBackground = false
    private var observers: [any NSObjectProtocol] = []

    init(_ environment: Environment) {
        self.environment = environment
        // Up front: a recording interrupted, or the app leaving, before any
        // hold must rule one out.
        observe()
    }

    deinit {
        timer?.cancel()
        observers.forEach(environment.notifications.removeObserver)
    }

    /// The session held now, if any.
    var hold: Hold? { lock.withLock { held } }

    /// Runs `work` in order with every other change to the session.
    private func perform(_ work: @escaping @Sendable () -> Void) {
        guard let queue = environment.queue else { return lock.withLock(work) }
        queue.async { self.lock.withLock(work) }
    }

    // MARK: Recording

    /// Sets the session up for a recording and activates it, then picks the
    /// mic. A held session is taken as it is: each step is skipped when it's
    /// already in place, so nothing is reconfigured. Passing
    /// `reconfiguring: true` (on retry after a transient failure) reapplies the
    /// category unconditionally and clears any pinned sample rate or I/O buffer.
    /// Returns the recording's token for `recordingStopped`. Never call it on
    /// the main thread.
    func activate(reconfiguring: Bool = false) throws -> Int {
        guard let queue = environment.queue else {
            return try lock.withLock { try activateNow(reconfiguring: reconfiguring) }
        }
        return try queue.sync { try lock.withLock { try activateNow(reconfiguring: reconfiguring) } }
    }

    private func activateNow(reconfiguring: Bool) throws -> Int {
        let session = environment.session
        let claimed = environment.generation()
        if let hold = takeHold() {
            environment.log("dictation_session_reused end=\(hold.end.rawValue) held=\(seconds(since: hold.startedAt))")
        }
        // Asks for the sample rate and I/O buffer the hardware is already
        // running for what's playing, so activating changes neither (on AirPods
        // a change restarts the Bluetooth stream). With nothing playing — or on a
        // retry after a rejected hardware start — `0`, so a stale rate is never
        // pinned.
        let otherAudio = session.isOtherAudioPlaying
        let preferred = !reconfiguring && otherAudio
            ? Preferred(rate: session.sampleRate, buffer: session.ioBufferDuration)
            : Preferred(rate: 0, buffer: 0)
        do {
            if reconfiguring || session.category != .playAndRecord || session.mode != .default || session.categoryOptions != Self.categoryOptions {
                try session.setCategory(.playAndRecord, mode: .default, options: Self.categoryOptions)
            }
            if session.preferredSampleRate != preferred.rate { try? session.setPreferredSampleRate(preferred.rate) }
            if session.preferredIOBufferDuration != preferred.buffer { try? session.setPreferredIOBufferDuration(preferred.buffer) }
            // The bar's own controls (lock, cancel, send) tick while it records,
            // and a system alert doesn't cut into it.
            if !session.allowHapticsAndSystemSoundsDuringRecording { try? session.setAllowHapticsAndSystemSoundsDuringRecording(true) }
            if !session.prefersNoInterruptionsFromSystemAlerts { try? session.setPrefersNoInterruptionsFromSystemAlerts(true) }
            try session.setActive(true, options: [])
        } catch {
            deactivateSession(lease: claimed)
            throw error
        }
        // The input is chosen once active (QA1799): what's available depends
        // on the active route.
        selectInput(session)
        let now = environment.uptime()
        nextID += 1
        recording = Recording(
            id: nextID,
            generation: environment.generation(),
            startedAt: now,
            backToBack: lastEnded.map { now - $0 < DictationAudioTimes.repeatWindow } ?? false,
            preferred: preferred
        )
        environment.log("dictation_route out=\(Self.describe(session.outputPortTypes)) in=\(Self.describe(session.inputPortTypes))"
            + " other=\(otherAudio ? 1 : 0) preferred=\(Self.format(rate: preferred.rate, buffer: preferred.buffer))"
            + " format=\(Self.format(rate: session.sampleRate, buffer: session.ioBufferDuration))")
        return nextID
    }

    /// A wired or USB mic when one is plugged in, otherwise the iPhone's own.
    /// Bluetooth mics never appear: they'd need HFP.
    private func selectInput(_ session: any DictationAudioSessionControlling) {
        let available = session.availableInputPortTypes
        let port = [AVAudioSession.Port.headsetMic, .usbAudio].first(where: available.contains) ?? .builtInMic
        guard available.contains(port), session.preferredInputPortType != port else { return }
        try? session.setPreferredInput(port)
    }

    /// Recording `id`'s mic stopped. Alerts may interrupt again; the session
    /// itself stays as it is until `release`.
    func recordingStopped(_ id: Int) {
        let now = environment.uptime()
        perform { [self] in
            guard var current = recording, current.id == id, current.stoppedAt == nil else { return }
            current.stoppedAt = now
            recording = current
            // Only while this press still owns the session.
            guard environment.generation() == current.generation else { return }
            if environment.session.prefersNoInterruptionsFromSystemAlerts {
                try? environment.session.setPrefersNoInterruptionsFromSystemAlerts(false)
            }
        }
    }

    /// A recording is over. `owner` is the session token its press claimed
    /// (`DictationAudioSession.claim`). While that's still current, dictation owns
    /// the session: it holds it for as long as `DictationHoldPolicy` says, or
    /// deactivates it now. Once a newer press has claimed it, only
    /// what dictation asked for (sample rate, buffer) is cleared.
    func release(_ end: DictationEnd, owner: Int) {
        let now = environment.uptime()
        perform { [self] in releaseNow(end, owner: owner, at: now) }
    }

    private func releaseNow(_ end: DictationEnd, owner: Int, at now: TimeInterval) {
        let ended = recording.flatMap { $0.generation == owner ? $0 : nil }
        let otherAudio = environment.session.isOtherAudioPlaying
        guard environment.generation() == owner else {
            guard let ended else { return }
            recording = nil
            lastEnded = now
            resetPreferences(ended.preferred)
            environment.log("dictation_session_released reason=claimed end=\(end.rawValue) held=0s other=\(otherAudio ? 1 : 0)")
            return
        }
        recording = nil
        lastEnded = now
        guard let ended else {
            // It never got to the mic.
            _ = takeHold()
            deactivateSession(lease: owner)
            return
        }
        // Interrupted, left in the background, or the composer moved on
        // meanwhile: nothing to stay ready for.
        let stopper: DictationHoldRelease? = isBackground ? .background : ended.pending.first { $0.ends(end) }
        let recorded = (ended.stoppedAt ?? now) - ended.startedAt
        let seconds = stopper == nil
            ? DictationHoldPolicy.seconds(for: end, recorded: recorded, otherAudio: otherAudio, backToBack: ended.backToBack)
            : 0
        guard seconds > 0 else {
            deactivateSession(lease: owner)
            environment.log("dictation_session_released reason=\(stopper?.rawValue ?? "immediate") end=\(end.rawValue) held=0s other=\(otherAudio ? 1 : 0)")
            return
        }
        _ = takeHold()
        nextID += 1
        let hold = Hold(
            id: nextID, end: end, seconds: seconds, otherAudio: otherAudio,
            generation: environment.generation(), startedAt: now, preferred: ended.preferred
        )
        held = hold
        let sleep = environment.sleep
        timer = Task { [weak self] in
            try? await sleep(.milliseconds(Int64((seconds * 1000).rounded())))
            guard !Task.isCancelled else { return }
            self?.expire(hold.id)
        }
        environment.log("dictation_session_held end=\(end.rawValue) hold=\(Self.format(seconds)) other=\(otherAudio ? 1 : 0)"
            + " recorded=\(Self.format(recorded))\(ended.backToBack ? " repeat=1" : "")")
    }

    /// A new press takes a held session as it is.
    func cancelHold() {
        perform { [self] in _ = takeHold() }
    }

    /// Ends a held session early, if `reason` applies to it. A recording still
    /// running or finalizing remembers it, and its release honours it.
    func endHold(_ reason: DictationHoldRelease) {
        perform { [self] in endHoldNow(reason) }
    }

    private func endHoldNow(_ reason: DictationHoldRelease) {
        // The app leaving counts only if it's still away at the release.
        if var current = recording, reason != .background, reason != .expired {
            current.pending.append(reason)
            recording = current
        }
        guard let hold = held, reason.ends(hold.end) else { return }
        _ = takeHold()
        // Deactivated only while still dictation's: not under a newer press
        // (which bumped the generation), a recording, or a player that changed
        // the category. Otherwise only what dictation asked for is cleared.
        let owned = reason != .claimed
            && environment.generation() == hold.generation
            && recording == nil
            && environment.session.category == .playAndRecord
        if owned {
            deactivateSession(lease: hold.generation)
        } else {
            resetPreferences(hold.preferred)
        }
        environment.log("dictation_session_released reason=\(reason.rawValue) end=\(hold.end.rawValue)"
            + " held=\(seconds(since: hold.startedAt)) other=\(environment.session.isOtherAudioPlaying ? 1 : 0)")
    }

    /// Runs `body` while recording `id` still owns the session. Throws
    /// `DictationError.audioFormatUnavailable` (retryable) if media services
    /// reset between `activate` and engine start, or `CancellationError` if a
    /// newer recording or release already took over.
    func withActive(recording id: Int, _ body: () throws -> Void) throws {
        let reset: Bool = try lock.withLock {
            guard let current = recording, current.id == id else { throw CancellationError() }
            return current.pending.contains(.interrupted)
        }
        if reset { throw DictationError.audioFormatUnavailable }
        try body()
    }

    /// Capture couldn't start: lets the session go at once. When `recording` is
    /// supplied, leaves a newer recording's session alone.
    func deactivate(recording id: Int? = nil) {
        perform { [self] in deactivateNow(recording: id) }
    }

    /// Synchronous variant of `deactivate(recording:)` so a retry only
    /// reactivates after the failed attempt has released the session.
    func deactivateSync(recording id: Int) {
        guard let queue = environment.queue else {
            return lock.withLock { deactivateNow(recording: id) }
        }
        queue.sync { self.lock.withLock { self.deactivateNow(recording: id) } }
    }

    private func deactivateNow(recording id: Int?) {
        if let id, recording?.id != id { return }
        let lease = recording?.generation ?? environment.generation()
        recording = nil
        _ = takeHold()
        deactivateSession(lease: lease)
    }

    private func expire(_ id: Int) {
        perform { [self] in
            guard held?.id == id else { return }
            endHoldNow(.expired)
        }
    }

    private func takeHold() -> Hold? {
        defer {
            held = nil
            timer?.cancel()
            timer = nil
        }
        return held
    }

    /// Deactivates first, then clears what dictation preferred: preferences
    /// changed on an inactive session move no hardware, so nothing blips.
    /// A refused deactivation leaves the session active, so nothing is
    /// cleared then: turning haptics off on an active recording session mutes
    /// the app's haptics.
    private func deactivateSession(lease: Int) {
        let session = environment.session
        do { try Self.deactivate(session) } catch { return }
        // A newer press owns the preferences by now.
        guard environment.generation() == lease else { return }
        if session.preferredSampleRate != 0 { try? session.setPreferredSampleRate(0) }
        if session.preferredIOBufferDuration != 0 { try? session.setPreferredIOBufferDuration(0) }
        if session.prefersNoInterruptionsFromSystemAlerts { try? session.setPrefersNoInterruptionsFromSystemAlerts(false) }
        if session.allowHapticsAndSystemSoundsDuringRecording { try? session.setAllowHapticsAndSystemSoundsDuringRecording(false) }
    }

    private static func deactivate(_ session: any DictationAudioSessionControlling) throws {
        do {
            try session.setActive(false, options: .notifyOthersOnDeactivation)
        } catch {
            let code = (error as NSError).code
            dictationLog.error("Couldn’t release dictation audio (\(code, privacy: .public))")
            throw error
        }
    }

    /// Clears the sample rate and buffer dictation asked for while they're
    /// still what it asked: never another owner's.
    private func resetPreferences(_ preferred: Preferred) {
        let session = environment.session
        if preferred.rate != 0, session.preferredSampleRate == preferred.rate { try? session.setPreferredSampleRate(0) }
        if preferred.buffer != 0, session.preferredIOBufferDuration == preferred.buffer { try? session.setPreferredIOBufferDuration(0) }
    }

    // MARK: What ends a hold from outside

    private func observe() {
        let center = environment.notifications
        let names: [Notification.Name] = [
            UIApplication.didEnterBackgroundNotification,
            UIApplication.willEnterForegroundNotification,
            AVAudioSession.silenceSecondaryAudioHintNotification,
            AVAudioSession.routeChangeNotification,
            AVAudioSession.interruptionNotification,
            AVAudioSession.mediaServicesWereResetNotification,
        ]
        observers = names.map { name in
            center.addObserver(forName: name, object: nil, queue: nil) { [weak self] notification in
                self?.handle(notification)
            }
        }
    }

    /// Leaving the app, another app starting to play, an interruption, and
    /// anyone else claiming the session each end a hold at once, and rule one
    /// out after a recording still under way.
    func handle(_ notification: Notification) {
        switch notification.name {
        case UIApplication.didEnterBackgroundNotification:
            perform { [self] in
                isBackground = true
                endHoldNow(.background)
            }
        case UIApplication.willEnterForegroundNotification:
            perform { [self] in isBackground = false }
        case AVAudioSession.silenceSecondaryAudioHintNotification:
            let type = (notification.userInfo?[AVAudioSessionSilenceSecondaryAudioHintTypeKey] as? UInt)
                .flatMap(AVAudioSession.SilenceSecondaryAudioHintType.init(rawValue:))
            if type == .begin { endHold(.silenced) }
        case AVAudioSession.interruptionNotification:
            let type = (notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt)
                .flatMap(AVAudioSession.InterruptionType.init(rawValue:))
            if type == .began { endHold(.interrupted) }
        case AVAudioSession.mediaServicesWereResetNotification:
            perform { [self] in resetNow() }
        default:
            // A route or category change: whoever claimed the session has bumped
            // the generation by then.
            checkOwner()
        }
    }

    /// The media server restarted: the session's setup and activation are
    /// gone. Forgets the hold, and rules out a hold after a
    /// recording under way, so the next press sets everything up again.
    private func resetNow() {
        if var current = recording {
            current.pending.append(.interrupted)
            recording = current
        }
        let hold = takeHold()
        environment.log("dictation_session_reset held=\(hold == nil ? 0 : 1) recording=\(recording == nil ? 0 : 1)")
    }

    /// Forgets a hold whose session someone else has claimed, clearing only
    /// what dictation asked for.
    func checkOwner() {
        perform { [self] in
            guard let hold = held, environment.generation() != hold.generation else { return }
            endHoldNow(.claimed)
        }
    }

    // MARK: Log formatting

    private func seconds(since start: TimeInterval) -> String {
        Self.format(environment.uptime() - start)
    }

    private static func format(_ seconds: TimeInterval) -> String {
        "\(seconds.formatted(.number.precision(.fractionLength(0...1)).grouping(.never).locale(Locale(identifier: "en_US_POSIX"))))s"
    }

    /// `48000Hz/23ms`.
    private static func format(rate: Double, buffer: TimeInterval) -> String {
        "\(Int(rate))Hz/\(Int((buffer * 1000).rounded()))ms"
    }

    private static func describe(_ ports: [AVAudioSession.Port]) -> String {
        ports.isEmpty ? "none" : ports.map(\.rawValue).joined(separator: "+")
    }
}
