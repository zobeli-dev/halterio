// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
@preconcurrency import AVFoundation
import Foundation
import os

/// The microphone: the shared session set up for dictation, an engine with a
/// tap feeding `DictationInput`, and the observers that end it from outside.
enum LiveCapture {
    /// `AVFAudio` reports some invalid hardware states (e.g. sample-rate drift
    /// between reading `outputFormat` and `installTap`) as Objective-C
    /// exceptions that Swift can't catch. Convert them to a retryable error.
    private static func guardEngine<T>(_ operation: String, _ body: () throws -> T) throws -> T {
        var result: Result<T, any Error>?
        if let exception = HalterioCatchException({ result = Result { try body() } }) {
            let name = exception.name.rawValue
            let reason = exception.reason ?? "unknown"
            dictationLog.error("Dictation \(operation, privacy: .public) raised \(name, privacy: .public): \(reason, privacy: .public)")
            throw DictationError.audioFormatUnavailable
        }
        guard let result else { throw DictationError.audioFormatUnavailable }
        return try result.get()
    }

    static func start(
        audio: DictationAudio,
        input: DictationInput,
        reconfiguring: Bool = false,
        onEvent: @escaping @Sendable (DictationCaptureEvent) -> Void
    ) throws -> DictationCapture {
        let session = AVAudioSession.sharedInstance()
        let recording = try audio.activate(reconfiguring: reconfiguring)

        let engine = AVAudioEngine()
        var tapInstalled = false
        let format: AVAudioFormat
        do {
            format = try guardEngine("read_input_format") {
                engine.inputNode.outputFormat(forBus: 0)
            }
            // No input at all (a simulator without a microphone, a route with
            // none): installing a tap would raise.
            guard format.sampleRate > 0, format.sampleRate.isFinite, format.channelCount > 0 else {
                throw DictationError.audioFormatUnavailable
            }
            // Small buffers: the scope moves (and the first words are captured)
            // as soon as the mic delivers, not after a 4096-frame (~85 ms) wait.
            try guardEngine("install_tap") {
                engine.inputNode.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
                    DictationLevels.shared.update(buffer)
                    input.append(buffer)
                }
            }
            tapInstalled = true
            try audio.withActive(recording: recording) {
                try guardEngine("start_engine") {
                    engine.prepare()
                    try engine.start()
                }
            }
        } catch {
            _ = HalterioCatchException {
                if tapInstalled { engine.inputNode.removeTap(onBus: 0) }
                engine.stop()
            }
            audio.deactivateSync(recording: recording)
            throw error
        }
        // Phone calls and Siri stall the engine, and route changes (AirPods)
        // change the input format mid-tap. Background audio (UIBackgroundModes)
        // keeps the tap, and so the recording, alive when the app leaves.
        let observers = [
            NotificationCenter.default.addObserver(
                forName: AVAudioSession.interruptionNotification, object: session, queue: nil
            ) { notification in
                // Only a beginning: an end (with no recording left) changes nothing.
                let type = (notification.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt)
                    .flatMap(AVAudioSession.InterruptionType.init(rawValue:))
                if type != .ended { onEvent(.interrupted) }
            },
            NotificationCenter.default.addObserver(
                forName: .AVAudioEngineConfigurationChange, object: engine, queue: nil
            ) { _ in onEvent(.interrupted) },
            // The media server restarted: this engine will never deliver again.
            NotificationCenter.default.addObserver(
                forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: nil
            ) { _ in onEvent(.interrupted) },
        ]
        let running = Running(engine: engine, observers: observers) { audio.recordingStopped(recording) }
        return DictationCapture(format: format) { running.stop() }
    }

    /// The engine and its observers, stopped once. The session stays as it
    /// is, sample rate and buffer included, until dictation releases it.
    final class Running: @unchecked Sendable {
        private let lock = NSLock()
        private var tearDown: (() -> Void)?
        private let observers: [any NSObjectProtocol]
        private let onStop: @Sendable () -> Void

        convenience init(
            engine: AVAudioEngine,
            observers: [any NSObjectProtocol],
            onStop: @escaping @Sendable () -> Void
        ) {
            self.init(
                observers: observers,
                onStop: onStop,
                tearDown: {
                    _ = HalterioCatchException {
                        engine.inputNode.removeTap(onBus: 0)
                        engine.stop()
                    }
                }
            )
        }

        init(
            observers: [any NSObjectProtocol] = [],
            onStop: @escaping @Sendable () -> Void = {},
            tearDown: @escaping () -> Void = {}
        ) {
            self.tearDown = tearDown
            self.observers = observers
            self.onStop = onStop
        }

        func stop() {
            guard let tearDown = lock.withLock({ defer { self.tearDown = nil }; return self.tearDown }) else { return }
            observers.forEach(NotificationCenter.default.removeObserver)
            tearDown()
            onStop()
            DictationLevels.shared.set(0)
        }
    }
}
