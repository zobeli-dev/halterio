package dev.halterio.android.voice

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import androidx.annotation.RequiresApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.IOException
import java.util.Locale
import kotlin.concurrent.thread

/** One dictation under way. It ends once, with the words or an error, unless cancelled. */
interface Dictation {
    /** Stop listening; the words follow. */
    fun stop()

    /** Drop it: no words, no error. */
    fun cancel()
}

/** Audio for a computer to transcribe: [Pcm], held in memory only. */
interface PcmCapture {
    /** Throws when it can't record. */
    fun start()

    /** What was recorded (at most a minute). */
    suspend fun stop(): ByteArray
    fun cancel()
}

/** What voice mode needs from the phone itself. */
interface VoicePlatform {
    /** Whether "This phone" can work: on-device recognition, Android 12 and later. */
    val onDeviceAvailable: Boolean

    /** The debug WAV feed stands in for the microphone: no microphone permission needed for a computer. */
    val feedsFile: Boolean

    fun capture(): PcmCapture

    /** Main thread. [onDone] gets the words or a failure whose message is for a person. */
    fun recognize(onDone: (Result<String>) -> Unit): Dictation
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

    override val feedsFile: Boolean get() = feed != null

    override fun capture(): PcmCapture = feed?.let(::WavCapture) ?: MicCapture()

    override fun recognize(onDone: (Result<String>) -> Unit): Dictation {
        if (Build.VERSION.SDK_INT < 31 || !SpeechRecognizer.isOnDeviceRecognitionAvailable(context)) {
            onDone(Result.failure(VoiceFailure(VoiceText.ON_DEVICE_UNAVAILABLE)))
            return NoDictation
        }
        return OnDeviceDictation(context, feed, onDone)
    }
}

class VoiceFailure(message: String) : Exception(message)

private object NoDictation : Dictation {
    override fun stop() {}
    override fun cancel() {}
}

/** The microphone at 16 kHz mono PCM16, into memory, for at most a minute. */
private class MicCapture : PcmCapture {
    private var record: AudioRecord? = null
    private var reader: Thread? = null
    private val audio = ByteArrayOutputStream()

    @Volatile private var running = false

    @SuppressLint("MissingPermission") // Asked for before any recording starts.
    override fun start() {
        val minimum = AudioRecord.getMinBufferSize(Pcm.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        if (minimum <= 0) throw VoiceFailure("This phone can’t record at 16 kHz.")
        val record = try {
            AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, Pcm.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, minimum * 4)
        } catch (denied: SecurityException) {
            throw VoiceFailure(VoiceText.MICROPHONE_DENIED)
        }
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            throw VoiceFailure("Couldn’t start the microphone.")
        }
        this.record = record
        running = true
        record.startRecording()
        reader = thread(name = "voice-mic") {
            val chunk = ByteArray(minimum)
            while (running && audio.size() < Pcm.MAX_BYTES) {
                val read = record.read(chunk, 0, minOf(chunk.size, Pcm.MAX_BYTES - audio.size()))
                if (read < 0) break
                synchronized(audio) { audio.write(chunk, 0, read) }
            }
        }
    }

    override suspend fun stop(): ByteArray = withContext(Dispatchers.IO) {
        finish()
        synchronized(audio) { audio.toByteArray().also { audio.reset() } }
    }

    override fun cancel() {
        finish()
        synchronized(audio) { audio.reset() }
    }

    private fun finish() {
        running = false
        reader?.join(1000)
        reader = null
        record?.let {
            runCatching { it.stop() }
            it.release()
        }
        record = null
    }
}

/** The debug feed: "records" the WAV file in real time; stopping keeps what was "heard" so far. */
private class WavCapture(private val file: File) : PcmCapture {
    private var startedAt = 0L

    override fun start() {
        if (!file.canRead()) throw VoiceFailure("Can’t read the voice input file ${file.path}.")
        startedAt = SystemClock.elapsedRealtime()
    }

    override suspend fun stop(): ByteArray = withContext(Dispatchers.IO) {
        val elapsed = SystemClock.elapsedRealtime() - startedAt
        Pcm.prefix(Wav.toPcm16Mono(file.readBytes()), elapsed)
    }

    override fun cancel() {}
}

/**
 * `SpeechRecognizer.createOnDeviceSpeechRecognizer`: on-device only, never
 * a cloud service. It listens to the microphone itself, or, with the debug
 * feed on Android 13 and later, to the WAV file through a pipe in real time
 * (`EXTRA_AUDIO_SOURCE`).
 */
@RequiresApi(31)
private class OnDeviceDictation(
    context: Context,
    feed: File?,
    private val onDone: (Result<String>) -> Unit,
) : Dictation, RecognitionListener {
    private val recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(context)
    private var finished = false

    /** The words so far, from partial results. */
    private var heard = ""
    private var pipe: Array<ParcelFileDescriptor>? = null

    @Volatile private var feeding = false

    init {
        recognizer.setRecognitionListener(this)
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
            .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
            .putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
            // Partial results too: some recognizers put the words only there.
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            // Pauses in dictation are long; ask it not to end on the first one.
            .putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 10_000L)
            .putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 10_000L)
        if (feed != null && Build.VERSION.SDK_INT >= 33) feedFile(feed, intent)
        recognizer.startListening(intent)
    }

    private fun feedFile(file: File, intent: Intent) {
        // Never the microphone in its place: a feed that can't be read says so.
        val pcm = try {
            // A second of silence after it, so the recognizer hears the speech end.
            Wav.toPcm16Mono(file.readBytes()) + ByteArray(Pcm.BYTES_PER_SECOND)
        } catch (failure: Exception) {
            recognizer.destroy()
            throw VoiceFailure("Can’t use the voice input file ${file.path}: ${failure.message}")
        }
        val pipe = ParcelFileDescriptor.createPipe().also { this.pipe = it }
        intent.putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE, pipe[0])
            .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_CHANNEL_COUNT, 1)
            .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_ENCODING, AudioFormat.ENCODING_PCM_16BIT)
            .putExtra(RecognizerIntent.EXTRA_AUDIO_SOURCE_SAMPLING_RATE, Pcm.RATE)
        feeding = true
        thread(name = "voice-feed") {
            ParcelFileDescriptor.AutoCloseOutputStream(pipe[1]).use { out ->
                val step = Pcm.BYTES_PER_SECOND / 10
                var at = 0
                try {
                    while (feeding && at < pcm.size) {
                        val end = minOf(at + step, pcm.size)
                        out.write(pcm, at, end - at)
                        at = end
                        Thread.sleep(100)
                    }
                } catch (closed: IOException) {
                    // The recognizer stopped reading.
                } catch (interrupted: InterruptedException) {
                    // Stopped.
                }
            }
        }
    }

    override fun stop() {
        feeding = false
        recognizer.stopListening()
    }

    override fun cancel() {
        finished = true
        feeding = false
        recognizer.cancel()
        recognizer.destroy()
        closePipe()
    }

    private fun closePipe() {
        pipe?.let { runCatching { it[0].close() } }
        pipe = null
    }

    private fun finish(result: Result<String>) {
        if (finished) return
        finished = true
        feeding = false
        recognizer.destroy()
        closePipe()
        onDone(result)
    }

    override fun onResults(results: Bundle?) {
        val words = results?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()
        // Some on-device recognizers (the emulator's) end with an empty bundle after giving the words as partial results.
        finish(Result.success(words?.takeIf { it.isNotBlank() } ?: heard))
    }

    override fun onError(error: Int) {
        finish(
            when (error) {
                // Nothing said: the "no speech" outcome, not an error.
                SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT -> Result.success(heard)
                SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> Result.failure(VoiceFailure(VoiceText.MICROPHONE_DENIED))
                SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED, SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE ->
                    Result.failure(VoiceFailure(VoiceText.ON_DEVICE_UNAVAILABLE))
                SpeechRecognizer.ERROR_RECOGNIZER_BUSY -> Result.failure(VoiceFailure("Speech recognition is busy. Try again in a moment."))
                SpeechRecognizer.ERROR_AUDIO -> Result.failure(VoiceFailure("Couldn’t record audio."))
                else -> Result.failure(VoiceFailure("Couldn’t recognize speech (error $error). Try again."))
            },
        )
    }

    override fun onReadyForSpeech(params: Bundle?) {}
    override fun onBeginningOfSpeech() {}
    override fun onRmsChanged(rmsdB: Float) {}
    override fun onBufferReceived(buffer: ByteArray?) {}
    override fun onEndOfSpeech() {}
    override fun onPartialResults(partialResults: Bundle?) {
        partialResults?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()?.takeIf { it.isNotBlank() }?.let { heard = it }
    }
    override fun onEvent(eventType: Int, params: Bundle?) {}
}
