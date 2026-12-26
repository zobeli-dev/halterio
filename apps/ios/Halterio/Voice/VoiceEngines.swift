@preconcurrency import AVFoundation
import Foundation

/// What a dictation runs on: the phone's microphone and recognizer and the
/// computers (live), or a script (the demo).
@MainActor
protocol VoiceEngine: AnyObject {
    /// Ready to record in `settings`' mode: asks for the microphone (and,
    /// for this phone, speech recognition) the first time. Throws the
    /// sentence to show.
    func prepare(_ settings: VoiceSettings) async throws
    func makeRecorder() -> any VoiceRecorder
    /// The words in a recording, trimmed; `hostID` set: on that computer.
    func transcribe(_ pcm: Data, hostID: String?) async throws -> String
    /// Whether an online computer can transcribe now. Never throws.
    func readiness(hostID: String) async -> VoiceReadiness
}

/// The real thing. "This phone" is `OnDeviceSpeech`; a computer gets the
/// recording through its connection (`Link.transcribeAudio`).
@MainActor
final class LiveVoiceEngine: VoiceEngine {
    private weak var backend: LiveBackend?
    /// Debug builds: `-voiceInputFile <wav>` stands in for the microphone.
    private let inputFile: URL?

    /// `backend` nil: the demo with `-voiceInputFile`, this phone only.
    init(backend: LiveBackend?, defaults: UserDefaults = .standard) {
        self.backend = backend
        #if DEBUG
        inputFile = defaults.string(forKey: "voiceInputFile").map { URL(fileURLWithPath: $0) }
        #else
        inputFile = nil
        #endif
    }

    func prepare(_ settings: VoiceSettings) async throws {
        if inputFile == nil, !(await Self.microphoneAllowed()) {
            throw VoiceError(Dictation.microphoneDenied)
        }
        if settings.mode == .thisPhone {
            guard await OnDeviceSpeech.authorize() else { throw VoiceError(Dictation.speechDenied) }
            guard await OnDeviceSpeech.engine() != nil else { throw VoiceError(Dictation.onDeviceUnavailable) }
        }
    }

    func makeRecorder() -> any VoiceRecorder {
        if let inputFile { return FileFeedRecorder(url: inputFile) }
        return MicrophoneRecorder()
    }

    func transcribe(_ pcm: Data, hostID: String?) async throws -> String {
        guard let hostID else { return try await OnDeviceSpeech.transcribe(pcm) }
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

    private static func microphoneAllowed() async -> Bool {
        switch AVAudioApplication.shared.recordPermission {
        case .granted: true
        case .denied: false
        default: await AVAudioApplication.requestRecordPermission()
        }
    }
}

/// The demo: a recording with a timer and no microphone, then ~1 s of
/// "Transcribing" and the same words every time.
@MainActor
final class DemoVoiceEngine: VoiceEngine {
    static let transcript = "Also check that the token refresh still works after sign-out."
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

    func prepare(_: VoiceSettings) async throws {}

    func makeRecorder() -> any VoiceRecorder { SilentRecorder() }

    func transcribe(_: Data, hostID _: String?) async throws -> String {
        try await Task.sleep(for: .seconds(1))
        return Self.transcript
    }

    func readiness(hostID: String) async -> VoiceReadiness {
        if speed > 0 { try? await Task.sleep(for: .seconds(0.6 * speed)) }
        return Self.readiness[hostID] ?? .isReady
    }
}
