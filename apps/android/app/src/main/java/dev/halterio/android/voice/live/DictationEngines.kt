package dev.halterio.android.voice.live

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import androidx.annotation.RequiresApi
import dev.halterio.android.voice.Pcm
import dev.halterio.android.voice.VoiceFailure
import dev.halterio.android.voice.VoiceText
import dev.halterio.android.voice.Wav
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.Locale
import kotlin.math.abs
import kotlin.math.sin
import kotlin.time.Duration.Companion.minutes

/** Halterio's [DictationEngine]s: this phone, one of the person's computers, and the demo. */
object DictationEngines {
    /**
     * On this phone, nothing leaving it. From Android 13 the recognizer takes the
     * app's own microphone audio, so the mic is live at the touch; on Android 12
     * it can only listen to the microphone itself, from when it is ready.
     */
    fun phone(context: Context, feed: File?, requestPermission: suspend () -> Boolean): DictationEngine = when {
        Build.VERSION.SDK_INT >= 33 -> {
            val speech = SpeechSetup(context)
            recording(context, feed, requestPermission, loadModel = { install -> speech.loadedModel(install).model() })
        }
        Build.VERSION.SDK_INT >= 31 -> DictationEngine(
            isPermissionGranted = { context.canRecord },
            requestPermission = requestPermission,
            startCapture = { _, _ -> DictationCapture(SPEECH_FORMAT) { DictationLevels.set(0f) } },
            loadModel = { withContext(Dispatchers.Main) { OwnMicrophoneSpeech(context).model() } },
        )
        else -> DictationEngine(
            isPermissionGranted = { true },
            requestPermission = requestPermission,
            startCapture = { _, _ -> throw DictationError.OnDeviceUnavailable() },
            loadModel = { throw DictationError.OnDeviceUnavailable() },
        )
    }

    /** Recorded here, transcribed there once it stops. */
    fun computer(
        context: Context,
        feed: File?,
        requestPermission: suspend () -> Boolean,
        transcribe: suspend (pcm16: ByteArray) -> String,
    ): DictationEngine = recording(context, feed, requestPermission, loadModel = { transcribedAtTheEnd(transcribe) }).let {
        DictationEngine(
            it.isPermissionGranted, it.requestPermission, it.startCapture, it.loadModel,
            // The computer may load its model first.
            finishTimeout = 2.minutes, timedOut = { DictationError.ComputerTimedOut() },
        )
    }

    /** The demo pretends: no microphone, a voice for the scope, and the words when it stops. */
    fun demo(transcribe: suspend () -> String): DictationEngine = DictationEngine(
        isPermissionGranted = { true },
        requestPermission = { true },
        startCapture = { _, _ ->
            DictationLevels.pretend = ::pretendLevel
            DictationCapture(SPEECH_FORMAT) { DictationLevels.pretend = null }
        },
        loadModel = { transcribedAtTheEnd { transcribe() } },
        finishTimeout = 2.minutes,
    )

    private fun recording(
        context: Context, feed: File?, requestPermission: suspend () -> Boolean, loadModel: suspend (Boolean) -> DictationModel,
    ) = DictationEngine(
        isPermissionGranted = { feed != null || context.canRecord },
        requestPermission = requestPermission,
        startCapture = { input, onEvent -> if (feed != null) feedFile(feed, input) else LiveCapture.start(context, input, onEvent) },
        loadModel = loadModel,
    )

    private val Context.canRecord: Boolean
        get() = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** Collects at most a minute of audio, then hands it over whole. In memory only, and gone with the press. */
    internal fun transcribedAtTheEnd(transcribe: suspend (ByteArray) -> String): DictationModel {
        val results = Channel<DictationResult>(Channel.UNLIMITED)
        val audio = ByteArrayOutputStream()
        var transcribing: Deferred<String>? = null
        return DictationModel(
            start = { input, format ->
                input.connect(
                    BufferConverter(format, SPEECH_FORMAT),
                    object : DictationInputSink {
                        override fun yield(samples: ShortArray) = synchronized(audio) {
                            val bytes = ByteBuffer.allocate(samples.size * 2).order(ByteOrder.LITTLE_ENDIAN)
                            bytes.asShortBuffer().put(samples)
                            audio.write(bytes.array(), 0, minOf(bytes.capacity(), Pcm.MAX_BYTES - audio.size()))
                        }

                        override fun finish() = Unit
                    },
                )
                results
            },
            finish = {
                val pcm = synchronized(audio) { audio.toByteArray().also { audio.reset() } }
                try {
                    val words = coroutineScope { async { transcribe(pcm) }.also { transcribing = it }.await() }
                    results.trySend(DictationResult(words, isFinal = true))
                    results.close()
                } catch (cancelled: CancellationException) {
                    results.close()
                    // Cancelled by [DictationModel.cancel], not from outside: done, with no words.
                    if (!currentCoroutineContext().isActive) throw cancelled
                } catch (failure: Exception) {
                    results.close(failure)
                }
            },
            cancel = {
                synchronized(audio) { audio.reset() }
                transcribing?.cancel()
                results.close()
            },
        )
    }

    /** The debug feed: the WAV file in real time, then silence, in place of the microphone. */
    private fun feedFile(file: File, input: DictationInput): DictationCapture {
        // Never the microphone in its place: a feed that can't be read says so.
        val pcm = try {
            Wav.toPcm16Mono(file.readBytes())
        } catch (failure: Exception) {
            throw VoiceFailure("Can’t use the voice input file ${file.path}: ${failure.message}")
        }
        val samples = ShortArray(pcm.size / 2).also { ByteBuffer.wrap(pcm).order(ByteOrder.LITTLE_ENDIAN).asShortBuffer().get(it) }
        val step = SPEECH_FORMAT.sampleRate / 20
        val thread = Thread({
            var at = 0
            try {
                while (!Thread.currentThread().isInterrupted) {
                    val chunk = ShortArray(step) { samples.getOrElse(at + it) { 0 } }
                    at += step
                    DictationLevels.update(chunk)
                    input.append(DictationBuffer(chunk, SPEECH_FORMAT))
                    Thread.sleep(50)
                }
            } catch (_: InterruptedException) {
                // Stopped.
            }
        }, "voice-feed").apply { start() }
        return DictationCapture(SPEECH_FORMAT) {
            thread.interrupt()
            thread.join(500)
            DictationLevels.set(0f)
        }
    }

    /** Speech-paced, for captures and the demo. */
    private fun pretendLevel(seconds: Double): Float {
        val syllables = abs(sin(seconds * 8.3)) * (0.55 + 0.45 * abs(sin(seconds * 3.1 + 1.4)))
        return (0.18 + 0.62 * syllables).toFloat()
    }
}

/**
 * Android 12's on-device recognizer, which can't be given audio: it opens the
 * microphone itself when it starts, and ends on its own after a long pause.
 */
@RequiresApi(31)
private class OwnMicrophoneSpeech(private val context: Context) : RecognitionListener {
    private val results = Channel<DictationResult>(Channel.UNLIMITED)
    private val done = CompletableDeferred<Unit>()
    private var recognizer: SpeechRecognizer? = null

    fun model() = DictationModel(
        start = { _, _ ->
            withContext(Dispatchers.Main) { listen() }
            results
        },
        finish = {
            withContext(Dispatchers.Main) { recognizer?.stopListening() }
            done.await()
        },
        cancel = {
            withContext(Dispatchers.Main) {
                recognizer?.cancel()
                end(null)
            }
        },
    )

    private fun listen() {
        if (!SpeechRecognizer.isOnDeviceRecognitionAvailable(context)) return end(DictationError.OnDeviceUnavailable())
        val recognizer = SpeechRecognizer.createOnDeviceSpeechRecognizer(context).also { this.recognizer = it }
        recognizer.setRecognitionListener(this)
        recognizer.startListening(
            Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE, Locale.getDefault().toLanguageTag())
                .putExtra(RecognizerIntent.EXTRA_PREFER_OFFLINE, true)
                .putExtra(RecognizerIntent.EXTRA_MAX_RESULTS, 1)
                // Partial results too: some recognizers put the words only there.
                .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
                // Pauses in dictation are long; ask it not to end on the first one.
                .putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_COMPLETE_SILENCE_LENGTH_MILLIS, 10_000L)
                .putExtra(RecognizerIntent.EXTRA_SPEECH_INPUT_POSSIBLY_COMPLETE_SILENCE_LENGTH_MILLIS, 10_000L),
        )
    }

    private fun end(failure: Throwable?) {
        results.close(failure)
        recognizer?.destroy()
        recognizer = null
        done.complete(Unit)
    }

    private fun hear(bundle: Bundle?, isFinal: Boolean) {
        val words = bundle?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull()
        if (!words.isNullOrBlank()) results.trySend(DictationResult(words, isFinal))
    }

    override fun onPartialResults(partialResults: Bundle?) = hear(partialResults, isFinal = false)

    override fun onResults(results: Bundle?) {
        hear(results, isFinal = true)
        end(null)
    }

    override fun onError(error: Int) = end(
        when (error) {
            SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT, SpeechRecognizer.ERROR_CLIENT -> null
            SpeechRecognizer.ERROR_INSUFFICIENT_PERMISSIONS -> DictationError.MicrophoneDenied()
            SpeechRecognizer.ERROR_LANGUAGE_NOT_SUPPORTED, SpeechRecognizer.ERROR_LANGUAGE_UNAVAILABLE -> DictationError.LocaleUnsupported()
            SpeechRecognizer.ERROR_AUDIO -> DictationError.AudioUnavailable()
            else -> DictationError.Recognizer()
        },
    )

    /** About −2 dB in silence to 10 dB for loud speech. */
    override fun onRmsChanged(rmsdB: Float) = DictationLevels.set((rmsdB + 2) / 12)
    override fun onReadyForSpeech(params: Bundle?) = Unit
    override fun onBeginningOfSpeech() = Unit
    override fun onBufferReceived(buffer: ByteArray?) = Unit
    override fun onEndOfSpeech() = Unit
    override fun onEvent(eventType: Int, params: Bundle?) = Unit
}
