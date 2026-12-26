package dev.halterio.android.voice

import dev.halterio.android.link.LiveBackend
import dev.halterio.android.link.LiveException
import dev.halterio.android.link.ffi.LinkException
import dev.halterio.android.link.ffi.transcribeSampleRate
import dev.halterio.android.link.text
import dev.halterio.android.model.WorkspaceException
import kotlinx.coroutines.delay

/** Whether a computer can transcribe for the phone (mobile-link's `TranscribeReadiness`). */
data class VoiceReadiness(
    val ready: Boolean,
    /** Its Halterio predates phone voice mode. */
    val needsUpdate: Boolean = false,
    /** Why not, in words for a person; null when ready. */
    val message: String? = null,
)

/** A computer of the person's that transcribes recordings: "Another computer" in Settings → Voice. */
interface ComputerTranscriber {
    /** Never throws: a failure is a reason not to use it. */
    suspend fun readiness(hostId: String): VoiceReadiness

    /** The words in [pcm16] (mono 16-bit at [Pcm.RATE]), trimmed; empty when no speech. Throws with the computer's own sentence. */
    suspend fun transcribe(hostId: String, pcm16: ByteArray): String
}

/** Over the computer's connection in the live backend: the same `Link` its sessions use. */
class LiveTranscriber(private val live: LiveBackend) : ComputerTranscriber {
    private fun link(hostId: String) = live.connections[hostId]?.link

    override suspend fun readiness(hostId: String): VoiceReadiness {
        val link = link(hostId) ?: return VoiceReadiness(false, message = "Offline")
        val readiness = link.transcribeReadiness()
        return VoiceReadiness(readiness.ready, readiness.needsUpdate, readiness.message)
    }

    override suspend fun transcribe(hostId: String, pcm16: ByteArray): String {
        val connection = live.connections[hostId]
        val link = connection?.link ?: throw WorkspaceException(
            VoiceText.offline(live.workspace?.host(hostId)?.name ?: "That computer"),
        )
        try {
            return link.transcribeAudio(pcm16, transcribeSampleRate())
        } catch (error: LinkException) {
            // The computer's own sentence (busy, no model, too long…), as is.
            throw LiveException(error.text)
        }
    }
}

/**
 * The demo's computers: the first is ready, Air lacks the speech model, the
 * Mac mini needs an update, the Cloud computer has no desktop app, and offline ones aren't asked. Every recording
 * becomes [VoiceText.DEMO_WORDS].
 */
class DemoTranscriber : ComputerTranscriber {
    override suspend fun readiness(hostId: String): VoiceReadiness {
        delay(400)
        return when (hostId) {
            "air" -> VoiceReadiness(false, message = VoiceText.DEMO_MODEL_MISSING)
            "mini" -> VoiceReadiness(false, needsUpdate = true, message = VoiceText.NEEDS_UPDATE)
            // A Cloud computer runs the engine without the desktop app.
            "cloud-1" -> VoiceReadiness(false, message = VoiceText.DEMO_NO_APP)
            else -> VoiceReadiness(true)
        }
    }

    override suspend fun transcribe(hostId: String, pcm16: ByteArray): String {
        delay(1000)
        return VoiceText.DEMO_WORDS
    }
}
