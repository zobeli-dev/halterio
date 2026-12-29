// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
import AudioToolbox
@preconcurrency import AVFoundation
import Foundation
import os

let dictationLog = Logger(subsystem: "com.halterio", category: "dictation")

enum DictationError: Error, LocalizedError, Equatable {
    case microphoneDenied
    case speechDenied
    case onDeviceUnavailable
    case localeUnsupported
    case audioFormatUnavailable
    case recognizer

    static let avfAudioErrorDomain = "com.apple.coreaudio.avfaudio"
    private static let audioErrorDomains: Set<String> = [
        avfAudioErrorDomain,
        NSOSStatusErrorDomain,
        AVFoundationErrorDomain,
    ]
    /// CoreAudio hardware FourCCs (`CoreAudio/AudioHardwareBase.h`) that
    /// `AVAudioEngine.start()` wraps under `com.apple.coreaudio.avfaudio`.
    private static let hardwareIllegalOperation = 1_852_797_029 // 'nope'
    private static let hardwareNotRunning = 1_937_010_544 // 'stop'
    private static let hardwareBadDevice = 560_227_702 // '!dev'

    var errorDescription: String? {
        switch self {
        case .microphoneDenied: Dictation.microphoneDenied
        case .speechDenied: Dictation.speechDenied
        case .onDeviceUnavailable: Dictation.onDeviceUnavailable
        case .localeUnsupported: Dictation.languageUnavailable
        case .audioFormatUnavailable: Dictation.microphoneFailed
        case .recognizer: Dictation.recognizerFailed
        }
    }

    /// Transient audio-session or CoreAudio startup failures worth one clean
    /// reconfigure-and-retry after a short settle (for example `'nope'`
    /// `1852797029` mid-route change or after a stale held session).
    static func isRetryableCaptureError(_ error: any Error) -> Bool {
        if error is CancellationError { return false }
        if let known = error as? DictationError { return known == .audioFormatUnavailable }
        let nsError = error as NSError
        guard audioErrorDomains.contains(nsError.domain) else { return false }
        switch nsError.code {
        case hardwareIllegalOperation,
             hardwareNotRunning,
             hardwareBadDevice,
             Int(kAudioUnitErr_MultipleVoiceProcessors),
             AVAudioSession.ErrorCode.isBusy.rawValue,
             AVAudioSession.ErrorCode.cannotStartRecording.rawValue,
             AVAudioSession.ErrorCode.incompatibleCategory.rawValue,
             AVAudioSession.ErrorCode.mediaServicesFailed.rawValue,
             AVAudioSession.ErrorCode.expiredSession.rawValue,
             AVAudioSession.ErrorCode.unspecified.rawValue,
             AVAudioSession.ErrorCode.badParam.rawValue,
             Int(kAudioUnitErr_InvalidPropertyValue),
             Int(kAudioUnitErr_CannotDoInCurrentContext),
             Int(kAudioUnitErr_Uninitialized),
             Int(kAudioUnitErr_FormatNotSupported),
             Int(kAudioUnitErr_FailedInitialization):
            return true
        default:
            return false
        }
    }

    /// Plain-English copy for the composer: never leaks raw `NSError` / OSStatus strings.
    static func userMessage(for error: any Error, didStart: Bool = false) -> String {
        if let known = error as? DictationError, let description = known.errorDescription { return description }
        // A computer's own sentence.
        if let known = error as? VoiceError { return known.message }
        if error is URLError { return "Couldn’t download the speech model for this phone." }
        let nsError = error as NSError
        if audioErrorDomains.contains(nsError.domain) {
            switch nsError.code {
            case AVAudioSession.ErrorCode.siriIsRecording.rawValue:
                return "Couldn’t start dictation while Siri is listening."
            case AVAudioSession.ErrorCode.cannotInterruptOthers.rawValue,
                 AVAudioSession.ErrorCode.insufficientPriority.rawValue,
                 AVAudioSession.ErrorCode.isBusy.rawValue:
                return "Couldn’t start dictation while another app is using the microphone."
            default:
                break
            }
        }
        return didStart ? Dictation.recognizerFailed : Dictation.microphoneFailed
    }

    /// Content-free identifier for logs (`domain/code`, plus printable FourCC when present).
    static func diagnosticSummary(for error: any Error) -> String {
        let nsError = error as NSError
        if let code = fourCC(for: nsError.code) {
            return "\(nsError.domain)/\(nsError.code) (\(code))"
        }
        return "\(nsError.domain)/\(nsError.code)"
    }

    private static func fourCC(for code: Int) -> String? {
        guard let value = Int32(exactly: code), value > 0 else { return nil }
        let bytes = [24, 16, 8, 0].map { UInt8((value >> Int32($0)) & 0xFF) }
        guard bytes.allSatisfy({ (0x20 ... 0x7E).contains($0) }) else { return nil }
        return String(bytes: bytes, encoding: .ascii)
    }
}

/// What `LiveDictation` drives: the shared audio session, the microphone and
/// what makes the words. Behind a seam so the ordering of presses, stops and
/// cancels is testable without either.
struct DictationEngine: Sendable {
    /// Already granted: the press starts without the async permission hop.
    var isPermissionGranted: @Sendable () -> Bool = { false }
    var requestPermission: @Sendable () async -> Bool
    /// Takes the shared audio session for a recording; returns the owner token
    /// it holds until another press claims the session.
    var claimSession: @Sendable () -> Int
    /// Who owns the session now.
    var sessionOwner: @Sendable () -> Int
    /// Activates the session and starts the mic, feeding `input`. When
    /// `reconfiguring` is true (a retry after a transient failure), forces a
    /// fresh category configuration and clears any pinned media sample rate.
    /// `onEvent` hears what ends a recording from outside.
    var startCapture: @Sendable (_ input: DictationInput, _ reconfiguring: Bool, _ onEvent: @escaping @Sendable (DictationCaptureEvent) -> Void) throws -> DictationCapture
    /// Lets go of the session after a recording that ended as `end`, given
    /// the owner token its press claimed: once a newer press has claimed the
    /// session since, only dictation's own preferences go.
    var releaseSession: @Sendable (_ end: DictationEnd, _ owner: Int) -> Void
    /// What makes the words, installed and loaded.
    var loadModel: @Sendable () async throws -> DictationModel
}

enum DictationCaptureEvent: Sendable {
    /// A phone call, Siri or a route change stalled or changed the mic.
    case interrupted
}

struct DictationCapture: @unchecked Sendable {
    /// The microphone's format.
    var format: AVAudioFormat
    /// Stops the mic. Safe to call more than once.
    var stop: @Sendable () -> Void
}

struct DictationResult: Equatable, Sendable {
    var text: String
    var isFinal: Bool
}

/// One loaded speech model, used for one recording.
struct DictationModel: Sendable {
    /// Starts transcribing `input`, heard in `format`.
    var start: @Sendable (_ input: DictationInput, _ format: AVAudioFormat) async throws -> AsyncThrowingStream<DictationResult, Error>
    /// Transcribes to the end of the input, then ends the results.
    var finish: @Sendable () async -> Void
    /// Ends at once, transcribing nothing more.
    var cancel: @Sendable () async -> Void
}
