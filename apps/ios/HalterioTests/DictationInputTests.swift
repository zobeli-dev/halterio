// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
@preconcurrency import AVFoundation
import Testing
@testable import Halterio

/// The microphone starts before the speech model is ready; `DictationInput`
/// holds what it hears until something connects.
struct DictationInputTests {
    private let micFormat = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1)!
    private let analyzerFormat = AVAudioFormat(
        commonFormat: .pcmFormatInt16,
        sampleRate: 16_000,
        channels: 1,
        interleaved: true
    )!

    /// A microphone buffer whose samples all convert to `value`, to tell buffers apart.
    private func buffer(_ value: Int16) -> AVAudioPCMBuffer {
        let buffer = AVAudioPCMBuffer(pcmFormat: micFormat, frameCapacity: 480)!
        buffer.frameLength = 480
        let sample = Float(value) / Float(Int16.max)
        for index in 0..<480 { buffer.floatChannelData![0][index] = sample }
        return buffer
    }

    private func feed(_ input: DictationInput, _ converter: BufferConverter?, into builder: AsyncStream<AVAudioPCMBuffer>.Continuation) {
        input.connect(converter: converter, deliver: { builder.yield($0) }, finish: { builder.finish() })
    }

    private func connect(_ input: DictationInput) -> AsyncStream<AVAudioPCMBuffer> {
        let (stream, builder) = AsyncStream<AVAudioPCMBuffer>.makeStream()
        feed(input, BufferConverter(from: micFormat, to: analyzerFormat), into: builder)
        return stream
    }

    private func values(_ stream: AsyncStream<AVAudioPCMBuffer>) async -> [Int16] {
        var values: [Int16] = []
        for await item in stream {
            let buffer = item
            guard buffer.frameLength > 0 else { continue }
            let sample = withExtendedLifetime(buffer) {
                buffer.int16ChannelData?[0][Int(buffer.frameLength) - 1]
            }
            if let sample { values.append(sample) }
        }
        return values
    }

    /// The first words, spoken while the model loaded, reach it first and in order.
    @Test func audioHeardWhileTheModelPreparesReachesItFirst() async {
        let input = DictationInput()
        input.append(buffer(1))
        input.append(buffer(2))
        input.append(buffer(3))
        let stream = connect(input)
        input.append(buffer(4))
        input.end()
        #expect(await values(stream) == [1, 2, 3, 4])
    }

    /// Letting go before the model is ready: it still gets everything heard.
    @Test func stoppingBeforeTheModelIsReadyKeepsTheAudio() async {
        let input = DictationInput()
        input.append(buffer(1))
        input.end()
        input.append(buffer(2))
        #expect(await values(connect(input)) == [1])
    }

    /// A cancel throws away what was heard and anything after.
    @Test func cancellingDiscardsTheAudio() async {
        let input = DictationInput()
        input.append(buffer(1))
        input.discard()
        input.append(buffer(2))
        #expect(input.isDiscarded)
        #expect(await values(connect(input)).isEmpty)
    }

    /// Always mono 16-bit, even for a Float32 target or a stereo microphone;
    /// mono 16-bit passes through, and a buffer from another route is dropped.
    @Test func everythingArrivesAsMono16Bit() async {
        let stereoMic = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2)!
        let stereoBuffer = AVAudioPCMBuffer(pcmFormat: stereoMic, frameCapacity: 480)!
        stereoBuffer.frameLength = 480
        let sample = Float(7) / Float(Int16.max)
        for channel in 0..<2 {
            for index in 0..<480 { stereoBuffer.floatChannelData![channel][index] = sample }
        }
        let input = DictationInput()
        input.append(stereoBuffer)
        let (stream, builder) = AsyncStream<AVAudioPCMBuffer>.makeStream()
        feed(input, BufferConverter(from: stereoMic, to: stereoMic), into: builder)
        // A route-changed buffer with a mismatched format is dropped rather than fed through.
        input.append(buffer(9))
        input.end()
        var outputs: [(commonFormat: AVAudioCommonFormat, channels: AVAudioChannelCount, sampleRate: Double, sample: Int16)] = []
        for await item in stream {
            let pcm = item
            let last = withExtendedLifetime(pcm) {
                pcm.int16ChannelData?[0][Int(pcm.frameLength) - 1]
            }
            if let last {
                outputs.append((pcm.format.commonFormat, pcm.format.channelCount, pcm.format.sampleRate, last))
            }
        }
        #expect(outputs.count == 1)
        #expect(outputs.first?.commonFormat == .pcmFormatInt16)
        #expect(outputs.first?.channels == 1)
        #expect(outputs.first?.sampleRate == 48_000)
        #expect(outputs.first?.sample == 7)

        // Matching mono Int16 passes straight through without conversion.
        let int16Buffer = AVAudioPCMBuffer(pcmFormat: analyzerFormat, frameCapacity: 160)!
        int16Buffer.frameLength = 160
        for index in 0..<160 { int16Buffer.int16ChannelData![0][index] = 11 }
        let passthrough = DictationInput()
        passthrough.append(int16Buffer)
        let (passthroughStream, passthroughBuilder) = AsyncStream<AVAudioPCMBuffer>.makeStream()
        feed(passthrough, BufferConverter(from: analyzerFormat, to: analyzerFormat), into: passthroughBuilder)
        passthrough.end()
        #expect(await values(passthroughStream) == [11])
    }
}
