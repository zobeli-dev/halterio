@preconcurrency import AVFoundation
import Foundation
import Synchronization

/// Halterio's `DictationEngine`s: this phone, one of the person's computers,
/// and the demo.
extension DictationEngine {
    /// On this phone, nothing leaving it. `feed`: a WAV for the microphone
    /// (debug builds).
    static func phone(feed: URL?) -> DictationEngine {
        recording(feed: feed, loadModel: OnDeviceSpeech.loader())
    }

    /// Recorded here, transcribed there once it stops.
    static func computer(feed: URL?, transcribe: @escaping @Sendable (Data) async throws -> String) -> DictationEngine {
        recording(feed: feed) { transcribedAtTheEnd(transcribe) }
    }

    /// The demo pretends: no microphone, a voice for the scope, and the words
    /// when it stops.
    static func demo(transcribe: @escaping @Sendable (Data) async throws -> String) -> DictationEngine {
        silent(startCapture: { _ in
            DictationLevels.shared.pretend(pretendLevel)
            return DictationCapture(format: PCM16.format) { DictationLevels.shared.pretend(nil) }
        }, loadModel: { transcribedAtTheEnd(transcribe) })
    }

    private static func recording(feed: URL?, loadModel: @escaping @Sendable () async throws -> DictationModel) -> DictationEngine {
        if let feed {
            return silent(startCapture: { try feedFile(feed, into: $0) }, loadModel: loadModel)
        }
        let audio = DictationAudio.shared
        return DictationEngine(
            isPermissionGranted: { AVAudioApplication.shared.recordPermission == .granted },
            requestPermission: { await AVAudioApplication.requestRecordPermission() },
            claimSession: {
                let owner = DictationAudioSession.claim()
                // A held session is taken as it is.
                audio.cancelHold()
                return owner
            },
            sessionOwner: { DictationAudioSession.owner },
            startCapture: { input, reconfiguring, onEvent in
                try LiveCapture.start(audio: audio, input: input, reconfiguring: reconfiguring, onEvent: onEvent)
            },
            releaseSession: { audio.release($0, owner: $1) },
            loadModel: loadModel
        )
    }

    /// No microphone, so no permission and no audio session.
    private static func silent(
        startCapture: @escaping @Sendable (DictationInput) throws -> DictationCapture,
        loadModel: @escaping @Sendable () async throws -> DictationModel
    ) -> DictationEngine {
        DictationEngine(
            isPermissionGranted: { true },
            requestPermission: { true },
            claimSession: { DictationAudioSession.claim() },
            sessionOwner: { DictationAudioSession.owner },
            startCapture: { input, _, _ in try startCapture(input) },
            releaseSession: { _, _ in },
            loadModel: loadModel
        )
    }

    /// Collects at most a minute of audio, then hands it over whole. In
    /// memory only, and gone with the press.
    static func transcribedAtTheEnd(_ transcribe: @escaping @Sendable (Data) async throws -> String) -> DictationModel {
        let recording = RecordedAudio()
        return DictationModel(
            start: { input, format in
                input.connect(
                    converter: BufferConverter(from: format, to: PCM16.format),
                    deliver: { recording.append($0) },
                    finish: {}
                )
                return recording.results.stream
            },
            finish: { await recording.finish(transcribe) },
            cancel: { recording.cancel() }
        )
    }

    /// Debug builds' stand-in for the microphone (`-voiceInputFile <wav>`):
    /// the file in real time, then silence.
    private static func feedFile(_ url: URL, into input: DictationInput) throws -> DictationCapture {
        // Never the microphone in its place: a feed that can't be read says so.
        let pcm = try PCM16.read(url)
        let step = Dictation.pcmBytes(seconds: 0.05)
        let task = Task.detached {
            var at = 0
            while !Task.isCancelled {
                var chunk = Data(pcm.dropFirst(at).prefix(step))
                chunk.append(Data(count: step - chunk.count))
                at += step
                if let buffer = PCM16.buffer(chunk) {
                    DictationLevels.shared.update(buffer)
                    input.append(buffer)
                }
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
        return DictationCapture(format: PCM16.format) {
            task.cancel()
            DictationLevels.shared.set(0)
        }
    }

    /// Speech-paced, for captures and the demo.
    @Sendable private static func pretendLevel(_ seconds: TimeInterval) -> Float {
        let syllables = abs(sin(seconds * 8.3)) * (0.55 + 0.45 * abs(sin(seconds * 3.1 + 1.4)))
        return Float(0.18 + 0.62 * syllables)
    }
}

/// One recording kept whole for a computer.
private final class RecordedAudio: Sendable {
    let results = AsyncThrowingStream<DictationResult, Error>.makeStream()

    private struct State {
        var pcm = Data()
        var transcribing: Task<String, Error>?
        var cancelled = false
    }

    private let state = Mutex(State())

    func append(_ buffer: AVAudioPCMBuffer) {
        guard let samples = buffer.int16ChannelData?[0] else { return }
        let data = Data(buffer: UnsafeBufferPointer(start: samples, count: Int(buffer.frameLength)))
        state.withLock { $0.pcm.append(data.prefix(max(0, PCM16.maxBytes - $0.pcm.count))) }
    }

    func finish(_ transcribe: @escaping @Sendable (Data) async throws -> String) async {
        let task: Task<String, Error>? = state.withLock { state in
            guard !state.cancelled else { return nil }
            let pcm = state.pcm
            state.pcm = Data()
            let task = Task { try await transcribe(pcm) }
            state.transcribing = task
            return task
        }
        guard let task else { return }
        do {
            results.continuation.yield(DictationResult(text: try await task.value, isFinal: true))
            results.continuation.finish()
        } catch is CancellationError {
            results.continuation.finish()
        } catch {
            results.continuation.finish(throwing: error)
        }
    }

    func cancel() {
        let task = state.withLock { state in
            state.cancelled = true
            state.pcm = Data()
            return state.transcribing
        }
        task?.cancel()
        results.continuation.finish()
    }
}
