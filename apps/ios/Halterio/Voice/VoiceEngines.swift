import Foundation

/// What a dictation runs on: the phone's microphone and recognizer and the
/// computers (live), or a script (the demo).
@MainActor
protocol VoiceEngine: AnyObject {
    /// Recorded and recognized on this phone.
    func phone() -> DictationEngine
    /// Recorded here, its words made by `transcribe` once it stops.
    func computer(_ transcribe: @escaping @Sendable (Data) async throws -> String) -> DictationEngine
    /// The words in a recording (mono 16-bit at `Dictation.sampleRate`), made on that computer.
    func transcribe(_ pcm: Data, hostID: String) async throws -> String
    /// Whether an online computer can transcribe now. Never throws.
    func readiness(hostID: String) async -> VoiceReadiness
    /// The audio session kept ready for another press isn't needed any more.
    func releaseHold(_ reason: DictationHoldRelease)
}

/// The real thing. "This phone" is `OnDeviceSpeech`; a computer gets the
/// recording through its connection (`Link.transcribeAudio`).
@MainActor
final class LiveVoiceEngine: VoiceEngine {
    private weak var backend: LiveBackend?
    /// Debug builds: `-voiceInputFile <wav>` stands in for the microphone.
    private let feed: URL?

    /// `backend` nil: the demo with `-voiceInputFile`, this phone only.
    init(backend: LiveBackend?, defaults: UserDefaults = .standard) {
        self.backend = backend
        #if DEBUG
        feed = defaults.string(forKey: "voiceInputFile").map { URL(fileURLWithPath: $0) }
        #else
        feed = nil
        #endif
    }

    func phone() -> DictationEngine { .phone(feed: feed) }

    func computer(_ transcribe: @escaping @Sendable (Data) async throws -> String) -> DictationEngine {
        .computer(feed: feed, transcribe: transcribe)
    }

    func transcribe(_ pcm: Data, hostID: String) async throws -> String {
        // Nothing recorded: a press let go at once.
        guard !pcm.isEmpty else { return "" }
        guard let link = backend?.connection(hostID)?.link else {
            let name = backend?.workspace?.host(hostID)?.name
            throw VoiceError(name.map(Dictation.computerOffline) ?? Dictation.noComputer)
        }
        do {
            return try await link.transcribeAudio(pcm16: pcm, sampleRate: UInt32(Dictation.sampleRate))
        } catch let error as LinkError {
            throw VoiceError(HostConnection.describe(error))
        }
    }

    func readiness(hostID: String) async -> VoiceReadiness {
        guard let link = backend?.connection(hostID)?.link else {
            return VoiceReadiness(ready: false, message: "Not connected.")
        }
        let reply = await link.transcribeReadiness()
        return VoiceReadiness(ready: reply.ready, needsUpdate: reply.needsUpdate, message: reply.message)
    }

    func releaseHold(_ reason: DictationHoldRelease) { DictationAudio.shared.endHold(reason) }
}

/// The demo: a recording with a pretend voice and no microphone, then ~1 s of
/// finishing and the same words every time.
@MainActor
final class DemoVoiceEngine: VoiceEngine {
    nonisolated static let transcript = "Also check that the token refresh still works after sign-out."
    /// Each demo computer's answer (Settings → Voice captures).
    static let readiness: [String: VoiceReadiness] = [
        "studio": .isReady,
        "air": VoiceReadiness(
            ready: false,
            message: "The speech model isn’t downloaded on that computer. Download it there in Settings → Voice."
        ),
        "mini": VoiceReadiness(ready: false, needsUpdate: true, message: "Update Halterio on that computer to transcribe there."),
        // A Cloud computer runs the engine without the desktop app.
        "cloud-1": VoiceReadiness(ready: false, message: "That computer can’t transcribe: it needs the Halterio desktop app, with the speech model downloaded in Settings → Voice."),
    ]

    private let speed: Double

    init(speed: Double = 1) { self.speed = speed }

    func phone() -> DictationEngine {
        .demo { [speed] _ in
            if speed > 0 { try await Task.sleep(for: .seconds(speed)) }
            return Self.transcript
        }
    }

    func computer(_ transcribe: @escaping @Sendable (Data) async throws -> String) -> DictationEngine { .demo(transcribe: transcribe) }

    func transcribe(_: Data, hostID _: String) async throws -> String {
        if speed > 0 { try await Task.sleep(for: .seconds(speed)) }
        return Self.transcript
    }

    func readiness(hostID: String) async -> VoiceReadiness {
        if speed > 0 { try? await Task.sleep(for: .seconds(0.6 * speed)) }
        return Self.readiness[hostID] ?? .isReady
    }

    func releaseHold(_: DictationHoldRelease) {}
}
