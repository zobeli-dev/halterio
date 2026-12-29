// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import kotlin.math.log10
import kotlin.math.sqrt

/**
 * The microphone's live level while dictating, for the bar's scope and the held circle's swell.
 * Read once per frame, so a buffer never recomposes anything. A plain meter.
 */
object DictationLevels {
    @Volatile
    private var value = 0f

    /** The demo's voice, by the clock in seconds: it has no microphone. */
    @Volatile
    var pretend: ((Double) -> Float)? = null

    /** 0 (silence) to 1 (loud speech). */
    val level: Float get() = pretend?.invoke(System.nanoTime() / 1e9) ?: value

    fun update(samples: ShortArray) {
        if (samples.isEmpty()) return
        var sumSquares = 0.0
        for (sample in samples) {
            val normalized = sample / 32768.0
            sumSquares += normalized * normalized
        }
        // The −48…−12 dB speech window.
        val db = 20 * log10(sqrt(sumSquares / samples.size) + 1e-6)
        set(((db + 48) / 36).toFloat())
    }

    fun set(level: Float) {
        value = level.coerceIn(0f, 1f)
    }
}

/** 16-bit signed integer PCM, interleaved. */
data class DictationAudioFormat(val sampleRate: Int, val channelCount: Int)

/** One read of microphone audio. */
class DictationBuffer(val samples: ShortArray, val format: DictationAudioFormat) {
    val frameLength: Int get() = if (format.channelCount > 0) samples.size / format.channelCount else 0
}

/** What a computer and Android's recognizer both take: 16 kHz mono. */
val SPEECH_FORMAT = DictationAudioFormat(sampleRate = 16_000, channelCount = 1)

/** Where [DictationInput] hands converted audio. */
interface DictationInputSink {
    fun yield(samples: ShortArray)
    fun finish()
}

/**
 * Microphone audio on its way to the recognizer. The mic starts before the
 * model is ready, so buffers wait here (bounded) until [connect]; from then on
 * each is converted and handed straight on. Used from the capture thread and
 * the dictation dispatcher.
 */
class DictationInput {
    private val lock = Any()
    private val pending = ArrayList<DictationBuffer>()
    private var pendingFrames = 0L
    private var converter: BufferConverter? = null
    private var sink: DictationInputSink? = null
    private var ended = false
    private var discarded = false

    fun append(buffer: DictationBuffer) = synchronized(lock) {
        if (ended) return@synchronized
        val converter = converter
        val sink = sink
        if (converter != null && sink != null) {
            feed(buffer, converter, sink)
        } else if (pendingFrames < MAX_PENDING_FRAMES) {
            pending += buffer
            pendingFrames += buffer.frameLength
        }
    }

    private fun feed(buffer: DictationBuffer, converter: BufferConverter, sink: DictationInputSink) {
        converter.convert(buffer)?.let(sink::yield)
    }

    /** Hands over the audio heard so far, then everything that follows. */
    fun connect(converter: BufferConverter, sink: DictationInputSink) = synchronized(lock) {
        if (discarded) return@synchronized sink.finish()
        for (buffer in pending) feed(buffer, converter, sink)
        pending.clear()
        pendingFrames = 0
        this.converter = converter
        this.sink = sink
        if (ended) sink.finish()
    }

    /** The mic stopped: once connected, the recognizer's input ends. */
    fun end() = synchronized(lock) {
        ended = true
        sink?.finish()
    }

    /** Cancelled: nothing heard so far, or from now on, reaches the recognizer. */
    fun discard() = synchronized(lock) {
        pending.clear()
        pendingFrames = 0
        discarded = true
        ended = true
        sink?.finish()
    }

    val isDiscarded: Boolean get() = synchronized(lock) { discarded }

    private companion object {
        /** About two minutes at 48 kHz bounds what waits for a model that never loads. */
        const val MAX_PENDING_FRAMES = 48_000L * 120
    }
}

/**
 * Converts microphone buffers to the recognizer's format (16 kHz mono 16-bit
 * PCM): downmixes channels and resamples linearly, keeping its phase across
 * buffers. Only the capture thread (and [DictationInput.connect]) touch it.
 */
class BufferConverter(private val source: DictationAudioFormat, target: DictationAudioFormat) {
    private val target: DictationAudioFormat =
        if (target.channelCount == 1 && target.sampleRate > 0) target else DictationAudioFormat(if (target.sampleRate > 0) target.sampleRate else 16_000, 1)
    private val hasValidFormats = source.channelCount > 0 && source.sampleRate > 0 && this.target.sampleRate > 0
    private val step = if (hasValidFormats) source.sampleRate.toDouble() / this.target.sampleRate else 1.0

    /** Position in the extended signal (index 0 is the previous buffer's last sample). */
    private var position = 1.0
    private var previous = 0.0

    fun convert(buffer: DictationBuffer): ShortArray? {
        // A route change can swap the recorder's format: never pass a mismatched buffer on unconverted.
        if (!hasValidFormats || buffer.format != source || buffer.frameLength <= 0) return null
        if (source == target) return buffer.samples
        val channels = source.channelCount
        val frames = buffer.frameLength
        val mono = DoubleArray(frames) { frame ->
            var sum = 0.0
            for (channel in 0 until channels) sum += buffer.samples[frame * channels + channel]
            sum / channels
        }
        if (source.sampleRate == target.sampleRate) return ShortArray(frames) { mono[it].toInt().toShort() }
        val out = ShortArray((frames / step).toInt() + 2)
        var count = 0
        var pos = position
        while (pos < frames && count < out.size) {
            val index = pos.toInt()
            val fraction = pos - index
            val before = if (index == 0) previous else mono[index - 1]
            val after = mono[index]
            out[count++] = (before + (after - before) * fraction).toInt().coerceIn(-32768, 32767).toShort()
            pos += step
        }
        position = pos - frames
        previous = mono[frames - 1]
        return if (count > 0) out.copyOf(count) else null
    }
}
