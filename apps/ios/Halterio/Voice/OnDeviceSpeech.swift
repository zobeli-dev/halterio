@preconcurrency import AVFoundation
import Foundation
import Speech

/// "This phone": speech recognized on the phone and nowhere else.
/// `SpeechAnalyzer` + `SpeechTranscriber` on iOS 26 where the locale has
/// them, else `SFSpeechRecognizer` held to on-device recognition. Never a
/// server recognizer.
enum OnDeviceSpeech {
    enum Engine: Sendable {
        /// `SpeechAnalyzer` (iOS 26 and later only).
        case analyzer(Locale)
        case recognizer(Locale)
    }

    /// Asks for speech recognition the first time.
    static func authorize() async -> Bool {
        switch SFSpeechRecognizer.authorizationStatus() {
        case .authorized: return true
        case .denied, .restricted: return false
        case .notDetermined:
            return await withCheckedContinuation { continuation in
                SFSpeechRecognizer.requestAuthorization { continuation.resume(returning: $0 == .authorized) }
            }
        @unknown default: return false
        }
    }

    /// Which on-device engine this phone has for its language, if any.
    static func engine(locale: Locale = .current) async -> Engine? {
        if #available(iOS 26.0, *), SpeechTranscriber.isAvailable,
           let supported = await SpeechTranscriber.supportedLocale(equivalentTo: locale) {
            return .analyzer(supported)
        }
        if let recognizer = SFSpeechRecognizer(locale: locale), recognizer.supportsOnDeviceRecognition {
            return .recognizer(locale)
        }
        return nil
    }

    /// The words in `pcm` (mono PCM16 at `Dictation.sampleRate`), trimmed.
    static func transcribe(_ pcm: Data, locale: Locale = .current) async throws -> String {
        guard let engine = await engine(locale: locale) else { throw VoiceError(Dictation.onDeviceUnavailable) }
        guard pcm.count >= 2 else { return "" }
        guard let buffer = PCM16.floatBuffer(pcm) else { throw VoiceError("Couldn’t read the recording.") }
        let text: String
        switch engine {
        case let .analyzer(locale):
            if #available(iOS 26.0, *) {
                text = try await analyze(buffer, locale: locale)
            } else {
                text = ""
            }
        case let .recognizer(locale):
            text = try await recognize(buffer, locale: locale)
        }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @available(iOS 26.0, *)
    private static func analyze(_ buffer: AVAudioPCMBuffer, locale: Locale) async throws -> String {
        let transcriber = SpeechTranscriber(locale: locale, preset: .transcription)
        // The language's model, once: an on-device asset.
        do {
            if let install = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
                try await install.downloadAndInstall()
            }
        } catch {
            throw VoiceError("Couldn’t download the speech model for this phone: \(error.localizedDescription)")
        }
        let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber], considering: buffer.format)
        guard let input = format.map({ PCM16.converted(buffer, to: $0) }) ?? buffer else {
            throw VoiceError("Couldn’t read the recording.")
        }
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        let words = Task {
            var text = ""
            for try await result in transcriber.results where result.isFinal {
                text += String(result.text.characters)
            }
            return text
        }
        let (stream, feed) = AsyncStream.makeStream(of: AnalyzerInput.self)
        feed.yield(AnalyzerInput(buffer: input))
        feed.finish()
        do {
            if let end = try await analyzer.analyzeSequence(stream) {
                try await analyzer.finalizeAndFinish(through: end)
            } else {
                await analyzer.cancelAndFinishNow()
            }
        } catch {
            words.cancel()
            throw VoiceError("Couldn’t recognize speech on this phone: \(error.localizedDescription)")
        }
        return try await words.value
    }

    private static func recognize(_ buffer: AVAudioPCMBuffer, locale: Locale) async throws -> String {
        guard let recognizer = SFSpeechRecognizer(locale: locale), recognizer.supportsOnDeviceRecognition else {
            throw VoiceError(Dictation.onDeviceUnavailable)
        }
        let request = SFSpeechAudioBufferRecognitionRequest()
        request.requiresOnDeviceRecognition = true
        request.shouldReportPartialResults = false
        request.append(buffer)
        request.endAudio()
        let once = ResumeOnce()
        let text: String = try await withCheckedThrowingContinuation { continuation in
            let task = recognizer.recognitionTask(with: request) { result, error in
                if let result, result.isFinal {
                    once.run { continuation.resume(returning: result.bestTranscription.formattedString) }
                } else if let error {
                    // "No speech detected" is an empty dictation, not a failure.
                    let nsError = error as NSError
                    if nsError.domain == "kAFAssistantErrorDomain", nsError.code == 1110 {
                        once.run { continuation.resume(returning: "") }
                    } else {
                        once.run {
                            continuation.resume(throwing: VoiceError("Couldn’t recognize speech on this phone: \(error.localizedDescription)"))
                        }
                    }
                }
            }
            // The task lives until it answers.
            once.keep(task)
        }
        withExtendedLifetime(recognizer) {}
        return text
    }
}

/// A continuation resumed once, whatever the callback does after.
private final class ResumeOnce: @unchecked Sendable {
    private let lock = NSLock()
    private var done = false
    private var kept: AnyObject?

    func run(_ body: () -> Void) {
        let first = lock.withLock { () -> Bool in
            defer { done = true }
            return !done
        }
        if first { body() }
    }

    func keep(_ object: AnyObject) { lock.withLock { kept = object } }
}
