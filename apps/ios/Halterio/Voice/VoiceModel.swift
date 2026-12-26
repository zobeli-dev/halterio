import Foundation
import Observation

/// Phone voice mode: one dictation at a time, for whichever composer is on
/// screen, and the Settings → Voice choice. Tap to record, tap to stop; the
/// words land in the draft as text and are never sent by themselves.
@MainActor
@Observable
final class VoiceModel {
    enum Phase: Sendable, Hashable {
        case idle
        /// Asking for permissions, checking the computer.
        case preparing(composer: String)
        case recording(composer: String, since: Date)
        case transcribing(composer: String)

        var composer: String? {
            switch self {
            case .idle: nil
            case let .preparing(composer), let .recording(composer, _), let .transcribing(composer): composer
            }
        }
    }

    /// The line under a composer: an error, or why nothing was added.
    struct Notice: Sendable, Hashable {
        var composer: String
        var text: String
    }

    /// Finished words on their way to the composer on screen, which applies
    /// `Dictation.outcome` to its draft.
    struct Delivery: Sendable, Hashable {
        var id = UUID()
        var token: DictationToken
        var transcript: String
    }

    /// The demo's capture screens (`-screen dictating|dictated`).
    enum DemoScript: Sendable, Hashable {
        case recording
        /// This draft, then the demo's words added to it.
        case dictated(draft: String)
    }

    private(set) var phase = Phase.idle
    private(set) var notice: Notice?
    private(set) var delivery: Delivery?
    var settings: VoiceSettings {
        didSet { if settings != oldValue { settings.save(to: defaults) } }
    }
    /// Settings → Voice: each computer's last answer, and those being asked.
    private(set) var readiness: [String: VoiceReadiness] = [:]
    private(set) var checking: Set<String> = []
    @ObservationIgnored var demoScript: DemoScript?

    @ObservationIgnored private let workspace: Workspace
    @ObservationIgnored private let engine: any VoiceEngine
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private var recorder: (any VoiceRecorder)?
    @ObservationIgnored private var token: DictationToken?
    /// The computer the recording goes to, chosen when it started; nil: this phone.
    @ObservationIgnored private var target: String?
    @ObservationIgnored private var autoStop: Task<Void, Never>?
    /// Composers on screen, newest last; the last is the current one.
    @ObservationIgnored private var composers: [String] = []

    init(workspace: Workspace, engine: any VoiceEngine, defaults: UserDefaults) {
        self.workspace = workspace
        self.engine = engine
        self.defaults = defaults
        settings = VoiceSettings.load(from: defaults)
    }

    /// The live app's, or the demo's (whose settings live only while it runs).
    static func make(workspace: Workspace, live: LiveBackend?) -> VoiceModel {
        if let live {
            return VoiceModel(workspace: workspace, engine: LiveVoiceEngine(backend: live), defaults: .standard)
        }
        let suite = "dev.halterio.demo-voice"
        let defaults = UserDefaults(suiteName: suite) ?? .standard
        defaults.removePersistentDomain(forName: suite)
        #if DEBUG
        // The demo with a WAV for the microphone: this phone's real
        // recognizer, for trying it in a simulator with no computer.
        if UserDefaults.standard.string(forKey: "voiceInputFile") != nil {
            return VoiceModel(workspace: workspace, engine: LiveVoiceEngine(backend: nil), defaults: defaults)
        }
        #endif
        return VoiceModel(workspace: workspace, engine: DemoVoiceEngine(), defaults: defaults)
    }

    // MARK: Composers

    var currentComposer: String? { composers.last }

    func composerAppeared(_ key: String) {
        composers.removeAll { $0 == key }
        composers.append(key)
    }

    func composerDisappeared(_ key: String) {
        composers.removeAll { $0 == key }
        // Leaving mid-recording drops the recording.
        if case let .recording(composer, _) = phase, composer == key { cancel() }
    }

    // MARK: Dictation

    /// The mic button: start, or stop the recording this composer started.
    func tap(composer: String, draft: String) {
        switch phase {
        case .idle: Task { await start(composer: composer, draft: draft) }
        case let .recording(recording, _) where recording == composer: stop()
        default: break
        }
    }

    func start(composer: String, draft: String) async {
        guard phase == .idle else { return }
        notice = nil
        phase = .preparing(composer: composer)
        do {
            let settings = settings
            let target = settings.mode == .computer ? try computer() : nil
            try await engine.prepare(settings)
            let recorder = engine.makeRecorder()
            try recorder.start()
            self.recorder = recorder
            self.target = target
            token = DictationToken(composer: composer, draft: draft)
            let since = Date.now
            phase = .recording(composer: composer, since: since)
            autoStop = Task { [weak self] in
                try? await Task.sleep(for: .seconds(Dictation.maxSeconds))
                guard !Task.isCancelled, let self, case let .recording(_, started) = self.phase, started == since else { return }
                self.stop()
            }
        } catch {
            phase = .idle
            show(error, composer: composer)
        }
    }

    func stop() {
        guard case let .recording(composer, _) = phase, let recorder, let token else { return }
        autoStop?.cancel()
        self.recorder = nil
        self.token = nil
        let target = target
        let audio = recorder.stop()
        phase = .transcribing(composer: composer)
        Task {
            do {
                // Still there? It may have gone offline while recording.
                let hostID = try target.map { try computer($0) }
                let words = try await engine.transcribe(audio, hostID: hostID)
                deliver(Delivery(token: token, transcript: words))
            } catch {
                show(error, composer: currentComposer ?? composer)
            }
            phase = .idle
        }
    }

    /// The composer on screen takes the words: the new draft when they go
    /// in, nil when they don't (its notice says why). Other composers get nil.
    func accept(_ delivery: Delivery, composer: String, draft: String) -> String? {
        guard self.delivery?.id == delivery.id, currentComposer == composer else { return nil }
        self.delivery = nil
        let outcome = Dictation.outcome(transcript: delivery.transcript, token: delivery.token, composer: composer, draft: draft)
        if let text = outcome.notice { notice = Notice(composer: composer, text: text) }
        if case let .inserted(text) = outcome { return text }
        return nil
    }

    func dismissNotice() { notice = nil }

    private func deliver(_ delivery: Delivery) {
        // No composer on screen: the words have nowhere to go.
        guard currentComposer != nil else { return }
        self.delivery = delivery
    }

    private func cancel() {
        autoStop?.cancel()
        _ = recorder?.stop()
        recorder = nil
        token = nil
        phase = .idle
    }

    private func show(_ error: Error, composer: String) {
        notice = Notice(composer: composer, text: (error as? LocalizedError)?.errorDescription ?? error.localizedDescription)
    }

    /// The chosen computer's id, when it is there and online.
    private func computer(_ chosen: String? = nil) throws -> String {
        guard let id = chosen ?? settings.computerID, let host = workspace.host(id) else { throw VoiceError(Dictation.noComputer) }
        guard host.link.isOnline else { throw VoiceError(Dictation.computerOffline(host.name)) }
        return id
    }

    // MARK: Settings → Voice

    /// The computers that can be chosen: the workspace's own (paired and the
    /// account's). WSL distros are relayed rows inside them, not hosts.
    var computers: [Host] { workspace.hosts }

    func status(_ host: Host) -> ComputerVoiceStatus {
        ComputerVoiceStatus.of(online: host.link.isOnline, checking: checking.contains(host.id), readiness: readiness[host.id])
    }

    /// Ask every online computer whether it can transcribe now.
    func checkReadiness() async {
        let ids = computers.filter { $0.link.isOnline && !checking.contains($0.id) }.map(\.id)
        checking.formUnion(ids)
        let asks = ids.map { id in
            Task { @MainActor in
                let answer = await engine.readiness(hostID: id)
                readiness[id] = answer
                checking.remove(id)
            }
        }
        for ask in asks { await ask.value }
    }

    // MARK: Demo

    /// A composer's first appearance runs the demo script meant for it.
    func runDemoScript(composer: String, draft: inout String) {
        guard let script = demoScript, composer != Dictation.newSession else { return }
        demoScript = nil
        switch script {
        case .recording:
            let before = draft
            Task { await start(composer: composer, draft: before) }
        case let .dictated(before):
            let token = DictationToken(composer: composer, draft: before)
            if case let .inserted(text) = Dictation.outcome(
                transcript: DemoVoiceEngine.transcript, token: token, composer: composer, draft: before
            ) {
                draft = text
            }
        }
    }
}
