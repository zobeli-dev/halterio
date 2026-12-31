// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import dev.halterio.android.voice.VoiceText
import kotlinx.coroutines.channels.ReceiveChannel
import kotlin.time.Duration
import kotlin.time.Duration.Companion.seconds

/** Why a dictation failed, in words for a person. */
sealed class DictationError(message: String) : Exception(message) {
    class MicrophoneDenied : DictationError(VoiceText.MICROPHONE_DENIED)
    class OnDeviceUnavailable : DictationError(VoiceText.ON_DEVICE_UNAVAILABLE)
    class LocaleUnsupported : DictationError(VoiceText.LANGUAGE_UNAVAILABLE)
    class AudioUnavailable : DictationError(VoiceText.MICROPHONE_FAILED)

    /** The recognizer failed. Its error code is logged, never shown. */
    class Recognizer : DictationError(VoiceText.RECOGNIZER_FAILED)

    /** The computer didn't answer in time. */
    class ComputerTimedOut : DictationError(VoiceText.COMPUTER_TIMED_OUT)
}

/** A warm-up load found the on-device language not installed: the first press installs it. */
class DictationModelNotInstalled : Exception("The dictation language isn’t installed yet")

/**
 * What [LiveDictation] drives: the microphone and what turns its audio into
 * words (`DictationEngines.kt`). Behind a seam so the ordering of presses,
 * stops and cancels is testable without either.
 */
class DictationEngine(
    /** Already granted: the press starts without the async permission hop. */
    val isPermissionGranted: () -> Boolean = { false },
    val requestPermission: suspend () -> Boolean,
    /** Starts the mic, feeding `input`. `onEvent` hears what ends a recording from outside. */
    val startCapture: (input: DictationInput, onEvent: (DictationCaptureEvent) -> Unit) -> DictationCapture,
    /**
     * A recognizer with its language ready. With `install` false (warming up
     * between presses) a language not yet on the phone fails the load instead
     * of downloading it; a press loads with `install` true.
     */
    val loadModel: suspend (install: Boolean) -> DictationModel,
    /** How long a stopped recording may take to finish its words. */
    val finishTimeout: Duration = 10.seconds,
    /** What went wrong when it took longer; `loading`: the model never came. */
    val timedOut: (loading: Boolean) -> DictationError = { loading ->
        if (loading) DictationError.LocaleUnsupported() else DictationError.Recognizer()
    },
)

enum class DictationCaptureEvent {
    /** A phone call, another recorder, or a route change stalled or changed the mic. */
    Interrupted,
}

class DictationCapture(
    /** The microphone's format. */
    val format: DictationAudioFormat,
    /** Stops the mic. */
    val stop: () -> Unit,
)

data class DictationResult(val text: String, val isFinal: Boolean)

/** One loaded speech model, used for one recording. */
class DictationModel(
    /** Starts transcribing `input`, heard in `format`. */
    val start: suspend (input: DictationInput, format: DictationAudioFormat) -> ReceiveChannel<DictationResult>,
    /** Transcribes to the end of the input, then ends the results. */
    val finish: suspend () -> Unit,
    /** Ends at once, transcribing nothing more. */
    val cancel: suspend () -> Unit,
)
