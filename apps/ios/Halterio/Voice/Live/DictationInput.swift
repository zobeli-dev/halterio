// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
@preconcurrency import AVFoundation
import Foundation
import Synchronization

/// Microphone audio on its way to what makes the words. The mic starts before
/// the model is ready, so buffers wait here (copied, bounded) until
/// `connect`; from then on each is converted and handed straight on. Used
/// from the audio render thread and the dictation actor.
final class DictationInput: Sendable {
    /// About two minutes of 48 kHz mono Float32 bounds what waits for a model that never loads.
    static let maxPendingBytes = 48000 * 120 * MemoryLayout<Float>.size

    private struct State: @unchecked Sendable {
        var pending: [AVAudioPCMBuffer] = []
        var pendingBytes = 0
        var converter: BufferConverter?
        var deliver: (@Sendable (AVAudioPCMBuffer) -> Void)?
        var finish: (@Sendable () -> Void)?
        var ended = false
        var discarded = false
    }

    private let state = Mutex(State())
    private let capacity: Int

    init(capacity: Int = DictationInput.maxPendingBytes) { self.capacity = capacity }

    /// A render tap's buffer: its memory is reused, so whatever is kept is copied.
    func append(_ buffer: AVAudioPCMBuffer) {
        state.withLock { state in
            guard !state.ended, !state.discarded else { return }
            if let converter = state.converter, let deliver = state.deliver {
                if let converted = converter.convert(buffer) { deliver(converted) }
                return
            }
            // Full: the newest goes, keeping the start of what was said.
            let size = buffer.byteCount
            guard buffer.frameLength > 0, state.pendingBytes + size <= capacity, let kept = buffer.copied() else { return }
            state.pending.append(kept)
            state.pendingBytes += size
        }
    }

    /// Hands over the audio heard so far, then everything that follows, in
    /// `converter`'s format. `finish` runs once no more is coming.
    func connect(
        converter: BufferConverter?,
        deliver: @escaping @Sendable (AVAudioPCMBuffer) -> Void,
        finish: @escaping @Sendable () -> Void
    ) {
        state.withLock { state in
            let heard = state.pending
            state.pending = []
            state.pendingBytes = 0
            guard !state.discarded, let converter else { return finish() }
            for buffer in heard {
                if let converted = converter.convert(buffer) { deliver(converted) }
            }
            state.converter = converter
            state.deliver = deliver
            state.finish = finish
            if state.ended { finish() }
        }
    }

    /// The mic stopped: once connected, what makes the words hears the end.
    func end() {
        state.withLock { state in
            guard !state.ended else { return }
            state.ended = true
            state.finish?()
        }
    }

    /// Cancelled: nothing heard so far, or from now on, goes any further.
    func discard() {
        state.withLock { state in
            state.pending = []
            state.pendingBytes = 0
            state.discarded = true
            state.ended = true
            state.finish?()
        }
    }

    var isDiscarded: Bool { state.withLock { $0.discarded } }
}

/// Converts microphone buffers to mono 16-bit at `target`'s rate on the audio
/// render thread. `@unchecked Sendable`: only its input, under a lock, uses it.
final class BufferConverter: @unchecked Sendable {
    let target: AVAudioFormat
    private let source: AVAudioFormat
    /// Nil when the microphone already delivers `target`.
    private let converter: AVAudioConverter?

    init?(from source: AVAudioFormat, to wanted: AVAudioFormat) {
        guard source.channelCount > 0, source.sampleRate > 0, source.sampleRate.isFinite else { return nil }
        let rate = wanted.sampleRate > 0 && wanted.sampleRate.isFinite ? wanted.sampleRate : Double(Dictation.sampleRate)
        let isPCM16 = wanted.commonFormat == .pcmFormatInt16 && wanted.channelCount == 1 && wanted.sampleRate == rate
        guard let target = isPCM16
            ? wanted
            : AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: rate, channels: 1, interleaved: true) else { return nil }
        self.target = target
        self.source = source
        if source == target {
            converter = nil
        } else {
            guard let converter = AVAudioConverter(from: source, to: target) else { return nil }
            converter.primeMethod = .none
            self.converter = converter
        }
    }

    func convert(_ buffer: AVAudioPCMBuffer) -> AVAudioPCMBuffer? {
        guard buffer.frameLength > 0, buffer.format == source else { return nil }
        guard let converter else { return buffer.copied() }
        let ratio = target.sampleRate / source.sampleRate
        let capacity = AVAudioFrameCount((Double(buffer.frameLength) * ratio).rounded(.up)) + 16
        guard let converted = AVAudioPCMBuffer(pcmFormat: target, frameCapacity: capacity) else { return nil }
        nonisolated(unsafe) var supplied = false
        var error: NSError?
        converter.convert(to: converted, error: &error) { _, status in
            if supplied {
                status.pointee = .noDataNow
                return nil
            }
            supplied = true
            status.pointee = .haveData
            return buffer
        }
        guard error == nil, converted.frameLength > 0 else { return nil }
        return converted
    }
}

extension AVAudioPCMBuffer {
    var byteCount: Int {
        Int(frameLength) * Int(format.streamDescription.pointee.mBytesPerFrame)
            * (format.isInterleaved ? 1 : Int(format.channelCount))
    }

    /// Its samples in memory of its own.
    func copied() -> AVAudioPCMBuffer? {
        guard frameLength > 0, let copy = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frameLength) else { return nil }
        copy.frameLength = frameLength
        let source = UnsafeMutableAudioBufferListPointer(UnsafeMutablePointer(mutating: audioBufferList))
        let destination = UnsafeMutableAudioBufferListPointer(copy.mutableAudioBufferList)
        for (from, to) in zip(source, destination) {
            guard let from = from.mData, let into = to.mData else { continue }
            memcpy(into, from, byteCount / source.count)
        }
        return copy
    }
}

/// The microphone's live level while dictating, for the scope and the hold
/// circle. Read every frame and never observed, so audio redraws no views.
final class DictationLevels: Sendable {
    static let shared = DictationLevels()

    private struct State {
        var level: Float = 0
        var pretend: (@Sendable (TimeInterval) -> Float)?
    }

    private let state = Mutex(State())

    /// 0 (silence) to 1 (loud speech).
    var level: Float {
        state.withLock { $0.pretend?(ProcessInfo.processInfo.systemUptime) ?? $0.level }
    }

    /// The demo's voice, by the clock, in place of a microphone.
    func pretend(_ voice: (@Sendable (TimeInterval) -> Float)?) {
        state.withLock { $0.pretend = voice }
    }

    func set(_ level: Float) {
        state.withLock { $0.level = max(0, min(1, level)) }
    }

    func update(_ buffer: AVAudioPCMBuffer) {
        guard buffer.frameLength > 0 else { return }
        set(Self.level(of: buffer))
    }

    /// A buffer's RMS speech energy (Float32 or Int16) across a −48…−12 dB
    /// window, in `0...1`.
    static func level(of buffer: AVAudioPCMBuffer) -> Float {
        let frames = Int(buffer.frameLength)
        guard frames > 0 else { return 0 }
        var sumSquares: Float = 0
        if let floats = buffer.floatChannelData?[0] {
            for index in 0 ..< frames { sumSquares += floats[index] * floats[index] }
        } else if let ints = buffer.int16ChannelData?[0] {
            for index in 0 ..< frames {
                let sample = Float(ints[index]) / 32768
                sumSquares += sample * sample
            }
        } else {
            return 0
        }
        return normalizedDecibels(rms: (sumSquares / Float(frames)).squareRoot())
    }

    /// Maps linear RMS energy across the −48…−12 dB speech window into `0...1`.
    static func normalizedDecibels(rms: Float) -> Float {
        let db = 20 * log10(rms + 1e-6)
        return max(0, min(1, (db + 48) / 36))
    }
}
