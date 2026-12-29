package dev.halterio.android.voice

import android.content.Context
import android.os.Build
import android.speech.SpeechRecognizer
import dev.halterio.android.voice.live.DictationEngine
import dev.halterio.android.voice.live.DictationEngines
import java.io.File

/** What voice mode needs from the phone itself. */
interface VoicePlatform {
    /** Whether "This phone" can work: on-device recognition, Android 12 and later. */
    val onDeviceAvailable: Boolean

    /** Recorded and recognized on this phone. */
    fun phone(requestPermission: suspend () -> Boolean): DictationEngine

    /** Recorded here (mono 16-bit at [Pcm.RATE], in memory only), its words made by [transcribe]. */
    fun computer(requestPermission: suspend () -> Boolean, transcribe: suspend (pcm16: ByteArray) -> String): DictationEngine
}

class AndroidVoicePlatform(
    context: Context,
    /** Debug builds: a WAV file to "record" instead of the microphone. */
    feed: String? = null,
) : VoicePlatform {
    /** A bare name is in the app's own files (`adb shell run-as … cp`), where the app can read it. */
    private val feed: File? = feed?.let { if (it.startsWith("/")) File(it) else File(context.filesDir, it) }

    private val context = context.applicationContext

    override val onDeviceAvailable: Boolean
        get() = Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(context)

    override fun phone(requestPermission: suspend () -> Boolean) = DictationEngines.phone(context, feed, requestPermission)

    override fun computer(requestPermission: suspend () -> Boolean, transcribe: suspend (pcm16: ByteArray) -> String) =
        DictationEngines.computer(context, feed, requestPermission, transcribe)
}

class VoiceFailure(message: String) : Exception(message)
