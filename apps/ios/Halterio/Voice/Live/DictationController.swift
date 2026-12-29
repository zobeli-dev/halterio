// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
import Foundation
import Observation

enum DictationHaptic: Sendable { case tap, threshold, selection, cancel, error }

/// How a dictated message goes out: as the composer's Send does, or steering
/// a running turn.
enum DictationDelivery: Sendable { case standard, steer }

/// A composer on screen: its key (a session's id, or `Dictation.newSession`),
/// its text, and what dictation does with it.
@MainActor
final class DictationComposer {
    let key: String
    let draft: () -> String
    let setDraft: (String) -> Void
    /// Sends `text` as a message, leaving the draft alone; false when it can't
    /// be sent now.
    let send: (_ text: String, _ delivery: DictationDelivery) -> Bool
    /// Another recording may start while the last one's words are still on
    /// their way out.
    let takesAnother: () -> Bool
    let haptic: (DictationHaptic) -> Void

    init(
        key: String,
        draft: @escaping () -> String,
        setDraft: @escaping (String) -> Void,
        send: @escaping (String, DictationDelivery) -> Bool,
        takesAnother: @escaping () -> Bool = { true },
        haptic: @escaping (DictationHaptic) -> Void = { _ in }
    ) {
        self.key = key
        self.draft = draft
        self.setDraft = setDraft
        self.send = send
        self.takesAnother = takesAnother
        self.haptic = haptic
    }
}

/// Recording a message by voice (docs/design/mobile-app.md §4.11). The mic
/// goes live as the finger lands. Let go and the words are sent; tap, or
/// slide up, and it records hands-free until Stop (the words go into the
/// draft) or Send; slide left and it's thrown away. The draft isn't touched
/// until the words land after it, so a cancel leaves it exactly as it was.
/// Android has the same.
@MainActor
@Observable
final class DictationController {
    enum Phase: Equatable, Sendable {
        /// The mic is on (or its permission is being asked for) but the press
        /// isn't adopted yet.
        case preparing
        case recording
        /// The mic is off and the last words are being recognized; with
        /// `send`, they go out once they land.
        case finishing(send: DictationDelivery?)
    }

    struct Hold: Equatable, Sendable {
        /// Slid up or tapped: recording continues hands-free until Stop, Send or ×.
        var isLocked = false
        /// What letting go will do instead of sending. A recording locked by
        /// sliding keeps `.lock`.
        var armed: DictationArm?
    }

    struct Live: Equatable, Sendable {
        var id: Int
        var key: String
        var phase = Phase.preparing
        var hold = Hold()

        var isRecording: Bool {
            if case .finishing = phase { false } else { true }
        }
    }

    /// A recording let go to send whose last words are still coming while a
    /// newer press records.
    private struct Sending {
        var id: Int
        var key: String
        var draft: String
        var delivery: DictationDelivery
        var keepsAsDraft = false
    }

    private final class Press {
        let recorder: LiveDictation
        let token: Int
        /// The words so far. Not observed: they change many times a second
        /// and nothing draws them.
        var words = ""
        var task: Task<Void, Never>?
        var limit: Task<Void, Never>?

        init(recorder: LiveDictation, token: Int) {
            self.recorder = recorder
            self.token = token
        }
    }

    private(set) var live: Live?
    /// The app is on screen and in front. Never sent while it isn't: the
    /// words wait in the draft.
    @ObservationIgnored var isActive = true

    @ObservationIgnored private var sending: Sending?
    @ObservationIgnored private var presses: [Int: Press] = [:]
    @ObservationIgnored private var composers: [DictationComposer] = []
    @ObservationIgnored private var lastID = 0

    /// What records the next press, by the settings as they are now.
    @ObservationIgnored private let recorder: () -> LiveDictation
    /// The longest recording it takes, if there is one.
    @ObservationIgnored private let limit: () -> Duration?
    /// Why nothing can be recorded now, before the mic starts.
    @ObservationIgnored private let problem: () -> String?
    /// A line under a composer; nil clears it.
    @ObservationIgnored private let notice: (_ key: String, _ text: String?) -> Void
    /// Changes the draft of a session that's no longer on screen.
    @ObservationIgnored private let editDraft: (_ key: String, _ edit: (String) -> String) -> Void

    init(
        recorder: @escaping () -> LiveDictation,
        limit: @escaping () -> Duration? = { nil },
        problem: @escaping () -> String? = { nil },
        notice: @escaping (String, String?) -> Void,
        editDraft: @escaping (String, (String) -> String) -> Void
    ) {
        self.recorder = recorder
        self.limit = limit
        self.problem = problem
        self.notice = notice
        self.editDraft = editDraft
    }

    func live(_ key: String) -> Live? { live?.key == key ? live : nil }

    private func composer(_ key: String) -> DictationComposer? { composers.last { $0.key == key } }
    private func haptic(_ key: String, _ haptic: DictationHaptic) { composer(key)?.haptic(haptic) }

    // MARK: Composers

    func attach(_ composer: DictationComposer) {
        composers.append(composer)
        // The first press shouldn't stall behind the model.
        guard problem() == nil else { return }
        let recorder = recorder()
        Task { await recorder.prepare() }
    }

    /// A composer leaving the screen ends its recording: the words go into
    /// its session's draft, unsent.
    func detach(_ composer: DictationComposer) {
        composers.removeAll { $0 === composer }
        guard self.composer(composer.key) == nil else { return }
        if sending?.key == composer.key { sending?.keepsAsDraft = true }
        guard let live = live(composer.key) else { return }
        if live.key == Dictation.newSession {
            discard()
        } else if live.isRecording {
            finish(send: nil)
        } else {
            dontSend()
        }
    }

    /// The app left the screen: recording goes on, but nothing is sent from there.
    func enteredBackground() {
        isActive = false
        dontSend()
        sending?.keepsAsDraft = true
    }

    private func dontSend() {
        if case .finishing = live?.phase { live?.phase = .finishing(send: nil) }
    }

    // MARK: The mic

    /// Touch down on the mic: recording starts now.
    func pressBegan(_ key: String) {
        guard let composer = composer(key) else { return }
        if let last = live {
            // Let go to send and pressed again before its last words landed:
            // that message goes out on its own, with its draft, and this press
            // records the next one into an empty composer.
            guard last.key == key, case let .finishing(send?) = last.phase, sending == nil, composer.takesAnother() else { return }
            sending = Sending(id: last.id, key: key, draft: composer.draft(), delivery: send)
            live = nil
            composer.setDraft("")
        }
        notice(key, nil)
        if let problem = problem() {
            composer.haptic(.error)
            return notice(key, problem)
        }
        composer.haptic(.tap)
        start(key)
    }

    private func start(_ key: String) {
        lastID += 1
        let id = lastID
        let recorder = recorder()
        // From the touch itself; the task below only adopts the recording.
        let press = Press(recorder: recorder, token: recorder.begin())
        presses[id] = press
        live = Live(id: id, key: key)
        press.task = Task { [weak self] in
            var failure: String?
            var didStart = false
            do {
                let transcripts = try await recorder.start(press.token)
                didStart = true
                self?.ready(id)
                for try await words in transcripts { press.words = words }
            } catch is CancellationError {
                // Stopped before it reached the mic: over, with no words.
            } catch {
                let summary = DictationError.diagnosticSummary(for: error)
                dictationLog.error("Dictation failed: \(summary, privacy: .public)")
                failure = DictationError.userMessage(for: error, didStart: didStart)
            }
            // Dropped: nobody is waiting for it.
            guard !Task.isCancelled else { return }
            self?.stopped(id, failure: failure)
        }
    }

    private func ready(_ id: Int) {
        guard live?.id == id, let press = presses[id] else { return }
        if live?.phase == .preparing { live?.phase = .recording }
        guard let limit = limit() else { return }
        press.limit = Task { [weak self] in
            try? await Task.sleep(for: limit)
            guard !Task.isCancelled, let self, let live = self.live, live.id == id, live.isRecording else { return }
            self.notice(live.key, Dictation.minuteLimit)
            self.finish(send: nil)
        }
    }

    /// The finger slid onto or off the lock or cancel target.
    func pressArmed(_ arm: DictationArm?) {
        guard let live, !live.hold.isLocked, live.hold.armed != arm, live.isRecording else { return }
        haptic(live.key, arm == nil ? .selection : .threshold)
        self.live?.hold.armed = arm
    }

    /// Tapped the mic (didn't hold): hands-free.
    func pressLocked() { lock(.selection) }

    /// The system took the touch. That's no choice to stop or send, so
    /// recording goes on hands-free.
    func pressInterrupted() { lock(nil) }

    private func lock(_ feedback: DictationHaptic?) {
        guard let live, !live.hold.isLocked, live.isRecording else { return }
        if let feedback { haptic(live.key, feedback) }
        self.live?.hold = Hold(isLocked: true)
    }

    /// Let go of a held mic: lock or cancel if armed, otherwise finish and send.
    func pressReleased() {
        guard let live, !live.hold.isLocked, live.isRecording else { return }
        if !isActive {
            // The app is leaving, and that ended the touch: not letting go to send.
            pressInterrupted()
        } else if live.hold.armed == .lock {
            haptic(live.key, .selection)
            // Stays armed: the bar knows it was slid open, not tapped.
            self.live?.hold.isLocked = true
        } else if live.hold.armed == .cancel {
            cancel()
        } else if live.phase == .preparing {
            // Let go before the mic was ready: the permission prompt took the
            // touch, or setup was slow. Stopping now would lose it, so
            // recording goes on hands-free, as after a tap.
            pressInterrupted()
        } else {
            haptic(live.key, .tap)
            finish(send: .standard)
        }
    }

    // MARK: The bar

    /// ×, or let go on the cancel target: nothing is kept and the draft was
    /// never touched.
    func cancel() {
        guard let live else { return }
        haptic(live.key, .cancel)
        discard()
    }

    /// ■: the words go into the draft.
    func stop() {
        guard let live, live.isRecording else { return }
        haptic(live.key, .tap)
        finish(send: nil)
    }

    /// ↑: the words go out with the draft. After ■, while the last ones are
    /// still landing, too.
    func send(_ delivery: DictationDelivery) {
        guard let live else { return }
        if live.phase == .finishing(send: nil) {
            haptic(live.key, .tap)
            self.live?.phase = .finishing(send: delivery)
            if let press = presses[live.id] { press.recorder.ends(press.token, .send) }
        } else if live.isRecording {
            haptic(live.key, .tap)
            finish(send: delivery)
        }
    }

    private func finish(send: DictationDelivery?) {
        guard let live, let press = presses[live.id] else { return }
        self.live?.phase = .finishing(send: send)
        press.limit?.cancel()
        press.recorder.ends(press.token, send == nil ? .insert : .send)
        Task { await press.recorder.stop(press.token) }
    }

    /// Drop the recording: nothing is added and nothing is said.
    func discard() {
        guard let live else { return }
        self.live = nil
        guard let press = presses.removeValue(forKey: live.id) else { return }
        press.task?.cancel()
        press.limit?.cancel()
        Task { await press.recorder.cancel(press.token) }
    }

    // MARK: Where the words land

    private func stopped(_ id: Int, failure: String?) {
        guard let press = presses.removeValue(forKey: id) else { return }
        press.limit?.cancel()
        if let sending, sending.id == id {
            self.sending = nil
            if let failure { failed(sending.key, failure) }
            let text = Dictation.joined(sending.draft, press.words)
            let sent = failure == nil && !sending.keepsAsDraft && deliver(sending.key, text, sending.delivery)
            // Ahead of anything typed since.
            if !sent { edit(sending.key) { Dictation.joined(text, $0) } }
            return
        }
        guard let live, live.id == id else { return }
        self.live = nil
        if let failure { failed(live.key, failure) }
        if case let .finishing(delivery?) = live.phase, failure == nil, let composer = composer(live.key) {
            // The typed text as it is now: words follow it even if it changed
            // under the recording.
            let text = Dictation.joined(composer.draft(), press.words)
            composer.setDraft("")
            if !deliver(live.key, text, delivery) { composer.setDraft(text) }
        } else if !Dictation.isBlank(press.words) {
            edit(live.key) { Dictation.joined($0, press.words) }
        }
    }

    private func failed(_ key: String, _ message: String) {
        haptic(key, .error)
        notice(key, message)
    }

    private func deliver(_ key: String, _ text: String, _ delivery: DictationDelivery) -> Bool {
        isActive && composer(key)?.send(text, delivery) == true
    }

    private func edit(_ key: String, _ change: (String) -> String) {
        if let composer = composer(key) {
            composer.setDraft(change(composer.draft()))
        } else {
            editDraft(key, change)
        }
    }
}
