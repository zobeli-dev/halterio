// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
@preconcurrency import AVFoundation
import Foundation
import Speech

/// "This phone": speech recognized on the phone and nowhere else.
/// `SpeechAnalyzer` on iOS 26 where the language has a model, else
/// `SFSpeechRecognizer` held to on-device recognition. Never a server
/// recognizer.
enum OnDeviceSpeech {
    /// Loads the next recording's model. Never asks for anything: composers
    /// load one as they appear.
    static func loader() -> @Sendable () async throws -> DictationModel {
        if #available(iOS 26.0, *), SpeechTranscriber.isAvailable {
            let setup = SpeechSetup()
            return {
                do {
                    return try await setup.loadedModel().model()
                } catch DictationError.localeUnsupported {
                    return try RecognizerSpeech.make().model()
                }
            }
        }
        return { try RecognizerSpeech.make().model() }
    }
}

/// A transcriber and its analyzer with the model loaded, and the audio
/// format it takes. Used by one recording's closures.
@available(iOS 26.0, *)
private final class LoadedSpeech: @unchecked Sendable {
    let transcriber: SpeechTranscriber
    let analyzer: SpeechAnalyzer
    let format: AVAudioFormat

    init(transcriber: SpeechTranscriber, analyzer: SpeechAnalyzer, format: AVAudioFormat) {
        self.transcriber = transcriber
        self.analyzer = analyzer
        self.format = format
    }

    func model() -> DictationModel {
        DictationModel(
            start: { input, inputFormat in
                let (sequence, builder) = AsyncStream<AnalyzerInput>.makeStream()
                input.connect(
                    converter: BufferConverter(from: inputFormat, to: self.format),
                    deliver: { builder.yield(AnalyzerInput(buffer: $0)) },
                    finish: { builder.finish() }
                )
                try await self.analyzer.start(inputSequence: sequence)
                return AsyncThrowingStream { continuation in
                    let task = Task {
                        do {
                            for try await result in self.transcriber.results {
                                continuation.yield(DictationResult(text: String(result.text.characters), isFinal: result.isFinal))
                            }
                            continuation.finish()
                        } catch {
                            continuation.finish(throwing: error)
                        }
                    }
                    continuation.onTermination = { _ in task.cancel() }
                }
            },
            finish: { try? await self.analyzer.finalizeAndFinishThroughEndOfInput() },
            cancel: { await self.analyzer.cancelAndFinishNow() }
        )
    }
}

/// The speech model's locale, install and audio format, resolved once.
@available(iOS 26.0, *)
private actor SpeechSetup {
    /// The first supported-locales query alone takes about a third of a second.
    private var locale: Locale?
    private var format: AVAudioFormat?
    /// One shared install: every load joins it instead of racing duplicate
    /// requests and downloads. Reset on failure so a later attempt retries.
    private var installTask: Task<Void, Error>?

    /// A new analyzer with the model loaded, ready for audio.
    func loadedModel() async throws -> LoadedSpeech {
        let locale: Locale
        if let known = self.locale {
            locale = known
        } else {
            locale = try await Self.bestLocale()
            self.locale = locale
        }
        let transcriber = SpeechTranscriber(
            locale: locale,
            transcriptionOptions: [],
            // Fast results trade a little accuracy in the volatile tail for
            // much earlier words; the final ones correct it.
            reportingOptions: [.volatileResults, .fastResults],
            attributeOptions: []
        )
        try await installIfNeeded(for: transcriber)
        let format: AVAudioFormat
        if let known = self.format {
            format = known
        } else {
            guard let best = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [transcriber]) else {
                throw DictationError.audioFormatUnavailable
            }
            format = best
            self.format = best
        }
        let analyzer = SpeechAnalyzer(modules: [transcriber])
        // Loads the model now rather than when the audio arrives.
        try await analyzer.prepareToAnalyze(in: format)
        return LoadedSpeech(transcriber: transcriber, analyzer: analyzer, format: format)
    }

    private func installIfNeeded(for transcriber: SpeechTranscriber) async throws {
        let task = installTask ?? Task {
            try await Self.makeRoomForLocale(of: transcriber)
            if let installation = try await AssetInventory.assetInstallationRequest(supporting: [transcriber]) {
                try await installation.downloadAndInstall()
            }
        }
        installTask = task
        do {
            try await task.value
        } catch {
            if installTask == task { installTask = nil }
            throw error
        }
    }

    /// An app may reserve only `AssetInventory.maximumReservedLocales` speech
    /// locales, and installing one more fails. When the reservations are full,
    /// release the ones the transcriber doesn't need.
    private static func makeRoomForLocale(of transcriber: SpeechTranscriber) async throws {
        let needed = Set(transcriber.selectedLocales.map { $0.identifier(.bcp47) })
        let reserved = await AssetInventory.reservedLocales
        guard reserved.count >= AssetInventory.maximumReservedLocales else { return }
        for locale in reserved where !needed.contains(locale.identifier(.bcp47)) {
            _ = await AssetInventory.release(reservedLocale: locale)
        }
    }

    /// The phone's locale, else another of the same language. Never another
    /// language: its words would be nonsense.
    private static func bestLocale() async throws -> Locale {
        let current = Locale.current
        if let exact = await SpeechTranscriber.supportedLocale(equivalentTo: current) { return exact }
        let supported = await SpeechTranscriber.supportedLocales
        guard let sameLanguage = supported.first(where: { $0.language.languageCode == current.language.languageCode }) else {
            throw DictationError.localeUnsupported
        }
        return sameLanguage
    }
}

/// `SFSpeechRecognizer` for one recording: iOS 18 to 25, and languages
/// `SpeechAnalyzer` doesn't have.
private final class RecognizerSpeech: @unchecked Sendable {
    /// How long the last words may take once the mic is off.
    private static let finishTimeout = Duration.seconds(15)

    private let recognizer: SFSpeechRecognizer
    private let request = SFSpeechAudioBufferRecognitionRequest()
    private let results = AsyncThrowingStream<DictationResult, Error>.makeStream()
    private let ended = AsyncStream<Void>.makeStream()
    private let lock = NSLock()
    private var task: SFSpeechRecognitionTask?

    private init(_ recognizer: SFSpeechRecognizer) {
        self.recognizer = recognizer
        request.requiresOnDeviceRecognition = true
        // Nothing shows them while it records.
        request.shouldReportPartialResults = false
    }

    static func make() throws -> RecognizerSpeech {
        guard let recognizer = SFSpeechRecognizer(locale: .current), recognizer.supportsOnDeviceRecognition else {
            throw DictationError.onDeviceUnavailable
        }
        return RecognizerSpeech(recognizer)
    }

    func model() -> DictationModel {
        DictationModel(
            start: { input, format in
                // Asked here, by a press, never while a composer warms one up.
                guard await Self.authorize() else { throw DictationError.speechDenied }
                input.connect(
                    converter: BufferConverter(from: format, to: self.request.nativeAudioFormat),
                    deliver: { self.request.append($0) },
                    finish: { self.request.endAudio() }
                )
                let task = self.recognizer.recognitionTask(with: self.request) { result, error in
                    if let result, result.isFinal {
                        self.results.continuation.yield(DictationResult(text: result.bestTranscription.formattedString, isFinal: true))
                        self.end(nil)
                    } else if let error {
                        // "No speech detected" is an empty dictation, not a failure.
                        let nsError = error as NSError
                        let isSilence = nsError.domain == "kAFAssistantErrorDomain" && nsError.code == 1110
                        self.end(isSilence ? nil : DictationError.recognizer)
                    }
                }
                self.lock.withLock { self.task = task }
                return self.results.stream
            },
            finish: {
                let timeout = Task {
                    try await Task.sleep(for: Self.finishTimeout)
                    self.end(DictationError.recognizer)
                }
                for await _ in self.ended.stream {}
                timeout.cancel()
            },
            cancel: {
                self.lock.withLock { self.task }?.cancel()
                self.end(nil)
            }
        )
    }

    /// The first call counts.
    private func end(_ failure: (any Error)?) {
        results.continuation.finish(throwing: failure)
        ended.continuation.finish()
    }

    /// Asks for speech recognition the first time.
    private static func authorize() async -> Bool {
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
}
