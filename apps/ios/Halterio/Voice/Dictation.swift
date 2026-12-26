import Foundation

// Phone voice mode (docs/design/mobile-app.md §4.11): the pure rules, kept
// out of the views so tests can run them anywhere. Android has the same.

/// What a dictation captured when it started: which composer, and the draft
/// in it then. The words only go in if both are still the same.
struct DictationToken: Sendable, Hashable {
    /// A session's id, or `Dictation.newSession` for New session.
    var composer: String
    var draft: String
}

/// What a finished dictation does to the draft.
enum DictationOutcome: Sendable, Hashable {
    /// The new draft, with the words added.
    case inserted(String)
    /// The draft or the composer changed while it recorded: nothing added.
    case stale
    /// Nothing was heard: nothing added.
    case empty

    /// The line shown by the composer, when there is one.
    var notice: String? {
        switch self {
        case .inserted: nil
        case .stale: Dictation.staleMessage
        case .empty: Dictation.emptyMessage
        }
    }
}

enum Dictation {
    /// New session's composer key.
    static let newSession = "new"
    /// The longest recording, in seconds (`transcribeMaxSeconds()`).
    static let maxSeconds = 60
    /// What a computer transcribes: mono 16-bit at this rate (`transcribeSampleRate()`).
    static let sampleRate = 16_000

    static let staleMessage = "Your draft changed, so the dictation wasn’t added."
    static let emptyMessage = "No speech heard. Your draft is unchanged."
    static let microphoneDenied = "Halterio can’t use the microphone. Allow it in Settings."
    static let speechDenied = "Halterio can’t use speech recognition. Allow it in Settings."
    static let onDeviceUnavailable = "On-device speech recognition isn’t available on this phone. Choose a computer in Settings → Voice."
    static let noComputer = "Choose a computer in Settings → Voice."

    static func computerOffline(_ name: String) -> String {
        "\(name) is offline. Choose another computer in Settings → Voice."
    }

    /// The rules: a changed composer or draft wins over everything, then an
    /// empty transcript; otherwise the words join the draft.
    static func outcome(transcript: String, token: DictationToken, composer: String?, draft: String) -> DictationOutcome {
        guard composer == token.composer, draft == token.draft else { return .stale }
        let words = transcript.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { return .empty }
        return .inserted(joined(draft, words))
    }

    /// The draft with `words` after it: a space between them unless the
    /// draft is empty or already ends in whitespace.
    static func joined(_ draft: String, _ words: String) -> String {
        if draft.isEmpty { return words }
        if let last = draft.last, last.isWhitespace { return draft + words }
        return draft + " " + words
    }

    /// "0:07", "1:00".
    static func elapsed(_ seconds: TimeInterval) -> String {
        let whole = max(0, Int(seconds.rounded(.down)))
        return "\(whole / 60):" + String(format: "%02d", whole % 60)
    }

    /// Bytes of mono PCM16 at `sampleRate` for `seconds`.
    static func pcmBytes(seconds: Double, sampleRate: Int = sampleRate) -> Int {
        Int((seconds * Double(sampleRate)).rounded(.down)) * 2
    }
}

/// Where the phone's dictation is turned into words (Settings → Voice).
enum VoiceMode: String, Sendable, Hashable, CaseIterable {
    case thisPhone
    case computer
}

/// The phone's voice settings, kept in its UserDefaults.
struct VoiceSettings: Sendable, Hashable {
    var mode = VoiceMode.thisPhone
    /// The computer that transcribes in `.computer` mode (its device id).
    var computerID: String?

    static let modeKey = "voice.mode"
    static let computerKey = "voice.computer"

    static func load(from defaults: UserDefaults) -> VoiceSettings {
        VoiceSettings(
            mode: defaults.string(forKey: modeKey).flatMap(VoiceMode.init(rawValue:)) ?? .thisPhone,
            computerID: defaults.string(forKey: computerKey)
        )
    }

    func save(to defaults: UserDefaults) {
        defaults.set(mode.rawValue, forKey: Self.modeKey)
        if let computerID {
            defaults.set(computerID, forKey: Self.computerKey)
        } else {
            defaults.removeObject(forKey: Self.computerKey)
        }
    }
}

/// Whether a computer can transcribe for the phone: mobile-link's
/// `TranscribeReadiness`, kept apart from the binding so the demo and tests
/// don't need a link.
struct VoiceReadiness: Sendable, Hashable {
    var ready: Bool
    var needsUpdate = false
    /// Why not, in words for a person.
    var message: String?

    static let isReady = VoiceReadiness(ready: true)
}

/// A computer's row in Settings → Voice.
enum ComputerVoiceStatus: Sendable, Hashable {
    case ready
    case offline
    case checking
    case needsUpdate
    /// The computer's own sentence (the speech model isn't downloaded, …).
    case unavailable(String)

    static func of(online: Bool, checking: Bool, readiness: VoiceReadiness?) -> ComputerVoiceStatus {
        guard online else { return .offline }
        guard !checking, let readiness else { return .checking }
        if readiness.ready { return .ready }
        if readiness.needsUpdate { return .needsUpdate }
        return .unavailable(readiness.message ?? "That computer can’t transcribe right now.")
    }

    var label: String {
        switch self {
        case .ready: "Ready"
        case .offline: "Offline"
        case .checking: "Checking…"
        case .needsUpdate: "Needs an update"
        case let .unavailable(message): message
        }
    }
}
