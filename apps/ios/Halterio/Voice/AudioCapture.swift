@preconcurrency import AVFoundation
import Foundation

/// Records a dictation into memory as mono 16-bit little-endian PCM at
/// `Dictation.sampleRate`. Nothing is written to disk.
protocol VoiceRecorder: AnyObject, Sendable {
    func start() throws
    /// The recording so far, at most `Dictation.maxSeconds` of it; recording ends.
    func stop() -> Data
}

struct VoiceError: LocalizedError, Sendable {
    var message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// Mono PCM16 conversions shared by the microphone, the WAV feed and the
/// on-device recognizers.
enum PCM16 {
    /// What a recording is: mono, 16-bit, interleaved, `Dictation.sampleRate`.
    static let format = AVAudioFormat(
        commonFormat: .pcmFormatInt16, sampleRate: Double(Dictation.sampleRate), channels: 1, interleaved: true
    )!

    static var maxBytes: Int { Dictation.pcmBytes(seconds: Double(Dictation.maxSeconds)) }

    /// Run `input` through `converter` into PCM16 bytes. `last` ends the stream.
    static func convert(_ input: AVAudioPCMBuffer, with converter: AVAudioConverter, last: Bool = false) -> Data {
        let ratio = converter.outputFormat.sampleRate / input.format.sampleRate
        let capacity = AVAudioFrameCount((Double(input.frameLength) * ratio).rounded(.up)) + 1024
        var data = Data()
        var supplied = false
        while true {
            guard let output = AVAudioPCMBuffer(pcmFormat: converter.outputFormat, frameCapacity: capacity) else { break }
            var error: NSError?
            let status = converter.convert(to: output, error: &error) { _, status in
                if supplied {
                    status.pointee = last ? .endOfStream : .noDataNow
                    return nil
                }
                supplied = true
                status.pointee = .haveData
                return input
            }
            if output.frameLength > 0, let samples = output.int16ChannelData {
                data.append(UnsafeBufferPointer(start: samples[0], count: Int(output.frameLength)))
            }
            // The converter may hold samples back; drain them at the end.
            if status == .error || status == .endOfStream || status == .inputRanDry { break }
            if !last, output.frameLength < output.frameCapacity { break }
        }
        return data
    }

    /// The recording as a Float32 buffer at its own rate, for recognizers.
    static func floatBuffer(_ pcm: Data) -> AVAudioPCMBuffer? {
        let frames = pcm.count / 2
        guard let format = AVAudioFormat(standardFormatWithSampleRate: Double(Dictation.sampleRate), channels: 1),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(max(frames, 1))),
              let channel = buffer.floatChannelData?[0] else { return nil }
        pcm.withUnsafeBytes { raw in
            let samples = raw.bindMemory(to: Int16.self)
            for index in 0 ..< frames { channel[index] = Float(Int16(littleEndian: samples[index])) / 32768 }
        }
        buffer.frameLength = AVAudioFrameCount(frames)
        return buffer
    }

    /// `buffer` in another format (a recognizer's), in one go.
    static func converted(_ buffer: AVAudioPCMBuffer, to format: AVAudioFormat) -> AVAudioPCMBuffer? {
        if buffer.format == format { return buffer }
        guard let converter = AVAudioConverter(from: buffer.format, to: format) else { return nil }
        let ratio = format.sampleRate / buffer.format.sampleRate
        let capacity = AVAudioFrameCount((Double(buffer.frameLength) * ratio).rounded(.up)) + 1024
        guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: capacity) else { return nil }
        var supplied = false
        var error: NSError?
        let status = converter.convert(to: output, error: &error) { _, status in
            if supplied {
                status.pointee = .endOfStream
                return nil
            }
            supplied = true
            status.pointee = .haveData
            return buffer
        }
        return status == .error ? nil : output
    }
}

/// The microphone, through AVAudioEngine. The audio session is set for
/// recording while it runs and put back after.
final class MicrophoneRecorder: VoiceRecorder, @unchecked Sendable {
    private let lock = NSLock()
    private var engine: AVAudioEngine?
    private var pcm = Data()
    private var previous: (category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions)?

    func start() throws {
        let session = AVAudioSession.sharedInstance()
        previous = (session.category, session.mode, session.categoryOptions)
        do {
            try session.setCategory(.record, mode: .measurement, options: [])
            try session.setActive(true)
        } catch {
            restoreSession()
            throw VoiceError("Couldn’t start recording: \(error.localizedDescription)")
        }
        let engine = AVAudioEngine()
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0,
              let converter = AVAudioConverter(from: format, to: PCM16.format) else {
            restoreSession()
            throw VoiceError("Couldn’t start recording: there’s no microphone input.")
        }
        // Installed here, off the main actor: the tap runs on an audio thread.
        input.installTap(onBus: 0, bufferSize: 4096, format: format) { [weak self] buffer, _ in
            self?.append(PCM16.convert(buffer, with: converter))
        }
        engine.prepare()
        do {
            try engine.start()
        } catch {
            input.removeTap(onBus: 0)
            restoreSession()
            throw VoiceError("Couldn’t start recording: \(error.localizedDescription)")
        }
        lock.withLock {
            pcm = Data()
            self.engine = engine
        }
    }

    func stop() -> Data {
        let engine = lock.withLock { () -> AVAudioEngine? in
            defer { self.engine = nil }
            return self.engine
        }
        engine?.inputNode.removeTap(onBus: 0)
        engine?.stop()
        restoreSession()
        return lock.withLock {
            defer { pcm = Data() }
            return pcm
        }
    }

    private func append(_ data: Data) {
        lock.withLock {
            let room = PCM16.maxBytes - pcm.count
            if room > 0 { pcm.append(data.prefix(room)) }
        }
    }

    private func restoreSession() {
        let session = AVAudioSession.sharedInstance()
        try? session.setActive(false, options: .notifyOthersOnDeactivation)
        if let previous {
            try? session.setCategory(previous.category, mode: previous.mode, options: previous.options)
        }
        previous = nil
    }
}

/// Debug builds' stand-in for the microphone (`-voiceInputFile <wav>`):
/// simulators have none that works. The file "plays" from Start; Stop
/// returns what was heard so far, converted like the microphone's.
final class FileFeedRecorder: VoiceRecorder, @unchecked Sendable {
    private let url: URL
    private let lock = NSLock()
    private var pcm = Data()
    private var started: Date?

    init(url: URL) { self.url = url }

    func start() throws {
        let data: Data
        do {
            let file = try AVAudioFile(forReading: url)
            guard let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length)),
                  let converter = AVAudioConverter(from: file.processingFormat, to: PCM16.format) else {
                throw VoiceError("Couldn’t read \(url.lastPathComponent).")
            }
            try file.read(into: buffer)
            data = PCM16.convert(buffer, with: converter, last: true)
        } catch let error as VoiceError {
            throw error
        } catch {
            throw VoiceError("Couldn’t read \(url.lastPathComponent): \(error.localizedDescription)")
        }
        lock.withLock {
            pcm = data.prefix(PCM16.maxBytes)
            started = .now
        }
    }

    func stop() -> Data {
        lock.withLock {
            defer {
                pcm = Data()
                started = nil
            }
            guard let started else { return Data() }
            return pcm.prefix(Dictation.pcmBytes(seconds: Date.now.timeIntervalSince(started)))
        }
    }
}

/// The demo's recording: a timer, no microphone.
final class SilentRecorder: VoiceRecorder, @unchecked Sendable {
    func start() throws {}
    func stop() -> Data { Data() }
}
