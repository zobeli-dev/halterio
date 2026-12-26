package dev.halterio.android.voice

import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.roundToInt

/** Mono 16-bit little-endian PCM at [Pcm.RATE]: what a computer transcribes. */
object Pcm {
    const val RATE = 16_000
    const val MAX_SECONDS = 60
    const val BYTES_PER_SECOND = RATE * 2
    const val MAX_BYTES = BYTES_PER_SECOND * MAX_SECONDS

    /** The first [millis] of [pcm], whole samples. */
    fun prefix(pcm: ByteArray, millis: Long): ByteArray {
        val bytes = (BYTES_PER_SECOND.toLong() * millis / 1000).coerceAtMost(pcm.size.toLong()).toInt() and 1.inv()
        return pcm.copyOf(bytes)
    }
}

/**
 * A WAV file as [Pcm]: the debug feed that stands in for the microphone on
 * emulators. PCM 8/16/24/32-bit or 32-bit float, any rate, any channels;
 * channels are averaged and the rate converted linearly. At most a minute.
 */
object Wav {
    class Invalid(message: String) : Exception(message)

    fun toPcm16Mono(bytes: ByteArray): ByteArray {
        val buffer = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN)
        if (bytes.size < 12 || String(bytes, 0, 4, Charsets.US_ASCII) != "RIFF" || String(bytes, 8, 4, Charsets.US_ASCII) != "WAVE") {
            throw Invalid("Not a WAV file.")
        }
        var format = -1
        var channels = 0
        var rate = 0
        var bits = 0
        var data: Pair<Int, Int>? = null
        var offset = 12
        while (offset + 8 <= bytes.size) {
            val id = String(bytes, offset, 4, Charsets.US_ASCII)
            val size = buffer.getInt(offset + 4)
            val body = offset + 8
            val length = size.toLong().coerceIn(0, (bytes.size - body).toLong()).toInt()
            when (id) {
                "fmt " -> {
                    format = buffer.getShort(body).toInt() and 0xFFFF
                    channels = buffer.getShort(body + 2).toInt()
                    rate = buffer.getInt(body + 4)
                    bits = buffer.getShort(body + 14).toInt()
                    // WAVE_FORMAT_EXTENSIBLE: the sub-format's first two bytes.
                    if (format == 0xFFFE && length >= 26) format = buffer.getShort(body + 24).toInt() and 0xFFFF
                }
                "data" -> data = body to length
            }
            offset = body + size + (size and 1)
        }
        val (start, length) = data ?: throw Invalid("The WAV file has no audio.")
        if (channels <= 0 || rate <= 0) throw Invalid("The WAV file has no format.")
        val float = format == 3 && bits == 32
        if (format != 1 && !float) throw Invalid("Only PCM or float WAV files.")
        if (bits !in setOf(8, 16, 24, 32)) throw Invalid("Unsupported sample size: $bits bits.")
        val frameBytes = bits / 8 * channels
        val frames = length / frameBytes

        fun sample(frame: Int, channel: Int): Float {
            val at = start + frame * frameBytes + channel * bits / 8
            return when {
                float -> buffer.getFloat(at)
                bits == 8 -> ((bytes[at].toInt() and 0xFF) - 128) / 128f
                bits == 16 -> buffer.getShort(at) / 32768f
                bits == 24 -> ((bytes[at].toInt() and 0xFF) or ((bytes[at + 1].toInt() and 0xFF) shl 8) or (bytes[at + 2].toInt() shl 16)) / 8388608f
                else -> buffer.getInt(at) / 2147483648f
            }
        }
        fun mono(frame: Int): Float {
            var sum = 0f
            for (channel in 0 until channels) sum += sample(frame, channel)
            return sum / channels
        }

        val outFrames = minOf((frames.toLong() * Pcm.RATE / rate).toInt(), Pcm.RATE * Pcm.MAX_SECONDS)
        val out = ByteBuffer.allocate(outFrames * 2).order(ByteOrder.LITTLE_ENDIAN)
        for (index in 0 until outFrames) {
            val position = index.toDouble() * rate / Pcm.RATE
            val left = position.toInt().coerceAtMost(frames - 1)
            val right = (left + 1).coerceAtMost(frames - 1)
            val t = (position - left).toFloat()
            val value = mono(left) * (1 - t) + mono(right) * t
            out.putShort((value * 32768f).roundToInt().coerceIn(-32768, 32767).toShort())
        }
        return out.array()
    }
}
