import Foundation
import Observation

/// Phone voice mode (docs/design/mobile-app.md §4.11): one dictation at a
/// time, into whichever composer started it (`DictationController`), its
/// words made on this phone or on a chosen computer.
@MainActor
@Observable
final class VoiceModel {
    /// The demo's capture screens (`-screen dictating|dictated`).
    enum DemoScript: Sendable, Hashable {
        case recording
        /// This draft, then the demo's words added to it.
        case dictated(draft: String)
    }

    /// The line under each composer: why its dictation added nothing.
    private(set) var notices: [String: String] = [:]
    var settings: VoiceSettings {
        didSet { if settings != oldValue { settings.save(to: defaults) } }
    }
    /// Settings → Voice: each computer's last answer, and those being asked.
    private(set) var readiness: [String: VoiceReadiness] = [:]
    private(set) var checking: Set<String> = []
    @ObservationIgnored var demoScript: DemoScript?
    /// Changes the draft of a session that isn't on screen: where words land
    /// once it's left.
    @ObservationIgnored var editDraft: (_ key: String, _ edit: (String) -> String) -> Void = { _, _ in }

    @ObservationIgnored private let workspace: Workspace
    @ObservationIgnored private let engine: any VoiceEngine
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private lazy var onPhone = LiveDictation(engine: engine.phone())
    @ObservationIgnored private lazy var onComputer = LiveDictation(engine: engine.computer { [weak self] pcm in
        try await self?.transcribe(pcm) ?? ""
    })
    @ObservationIgnored private(set) lazy var dictation = DictationController(
        recorder: { [unowned self] in settings.mode == .thisPhone ? onPhone : onComputer },
        limit: { [unowned self] in settings.mode == .computer ? .seconds(Dictation.maxSeconds) : nil },
        problem: { [unowned self] in settings.mode == .computer ? computerProblem() : nil },
        notice: { [unowned self] key, text in notices[key] = text },
        editDraft: { [unowned self] key, edit in editDraft(key, edit) }
    )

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

    // MARK: Dictation

    /// A composer came on screen. A session's first one runs the demo's script.
    func attach(_ composer: DictationComposer) {
        dictation.attach(composer)
        guard let script = demoScript, composer.key != Dictation.newSession else { return }
        demoScript = nil
        switch script {
        case .recording:
            dictation.pressBegan(composer.key)
            dictation.pressLocked()
        case let .dictated(draft):
            composer.setDraft(Dictation.joined(draft, DemoVoiceEngine.transcript))
        }
    }

    func dismissNotice(_ key: String) { notices[key] = nil }

    /// A message went out, or the person left the session: another recording
    /// is less likely, so the audio session needn't wait for one.
    func releaseHold(_ reason: DictationHoldRelease) { engine.releaseHold(reason) }

    /// Why the chosen computer can't take a recording now.
    private func computerProblem() -> String? {
        guard let id = settings.computerID, let host = workspace.host(id) else { return Dictation.noComputer }
        return host.link.isOnline ? nil : Dictation.computerOffline(host.name)
    }

    private func transcribe(_ pcm: Data) async throws -> String {
        // Still there? It may have gone offline while recording.
        if let problem = computerProblem() { throw VoiceError(problem) }
        return try await engine.transcribe(pcm, hostID: settings.computerID ?? "")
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
}
