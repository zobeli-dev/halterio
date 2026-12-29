@preconcurrency import AVFoundation
import Foundation

struct VoiceError: LocalizedError, Sendable {
    var message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// What a computer transcribes, and the WAV feed: mono 16-bit little-endian
/// PCM at `Dictation.sampleRate`, in memory only.
enum PCM16 {
    static let format = AVAudioFormat(
        commonFormat: .pcmFormatInt16, sampleRate: Double(Dictation.sampleRate), channels: 1, interleaved: true
    )!

    static var maxBytes: Int { Dictation.pcmBytes(seconds: Double(Dictation.maxSeconds)) }

    /// Run `input` through `converter` into PCM16 bytes. `last` ends the stream.
    static func convert(_ input: AVAudioPCMBuffer, with converter: AVAudioConverter, last: Bool = false) -> Data {
        let ratio = converter.outputFormat.sampleRate / input.format.sampleRate
        let capacity = AVAudioFrameCount((Double(input.frameLength) * ratio).rounded(.up)) + 1024
        var data = Data()
        nonisolated(unsafe) var supplied = false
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

    /// A sound file as a recording.
    static func read(_ url: URL) throws -> Data {
        do {
            let file = try AVAudioFile(forReading: url)
            guard let buffer = AVAudioPCMBuffer(pcmFormat: file.processingFormat, frameCapacity: AVAudioFrameCount(file.length)),
                  let converter = AVAudioConverter(from: file.processingFormat, to: format) else {
                throw VoiceError("Couldn’t read \(url.lastPathComponent).")
            }
            try file.read(into: buffer)
            return convert(buffer, with: converter, last: true)
        } catch let error as VoiceError {
            throw error
        } catch {
            throw VoiceError("Couldn’t read \(url.lastPathComponent): \(error.localizedDescription)")
        }
    }

    /// `pcm` as a buffer, as a microphone would deliver it.
    static func buffer(_ pcm: Data) -> AVAudioPCMBuffer? {
        let frames = pcm.count / 2
        guard frames > 0, let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)),
              let samples = buffer.int16ChannelData?[0] else { return nil }
        buffer.frameLength = AVAudioFrameCount(frames)
        _ = pcm.copyBytes(to: UnsafeMutableBufferPointer(start: samples, count: frames))
        return buffer
    }
}
