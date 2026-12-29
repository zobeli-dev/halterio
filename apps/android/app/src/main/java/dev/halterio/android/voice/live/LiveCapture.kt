// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioRecordingConfiguration
import android.media.AudioRouting
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.util.concurrent.Executor

/**
 * The microphone: an `AudioRecord` read loop feeding [DictationInput], and the
 * observers that end it from outside. Dictation listens alongside whatever is
 * playing and never as a call: no audio focus, no communication mode, no
 * Bluetooth SCO.
 */
object LiveCapture {
    /** The rates tried in order: the recognizer's own first, so nothing needs converting. */
    private val sampleRates = intArrayOf(16_000, 48_000, 44_100)

    /** Small buffers: the scope moves (and the first words are captured) as soon as the mic delivers. */
    private const val BUFFER_FRAMES = 1024

    private val callModes = setOf(
        AudioManager.MODE_IN_CALL,
        AudioManager.MODE_IN_COMMUNICATION,
        AudioManager.MODE_RINGTONE,
        AudioManager.MODE_CALL_SCREENING,
        AudioManager.MODE_CALL_REDIRECT,
        AudioManager.MODE_COMMUNICATION_REDIRECT,
    )

    @SuppressLint("MissingPermission") // Checked by the engine before every capture.
    fun start(context: Context, input: DictationInput, onEvent: (DictationCaptureEvent) -> Unit): DictationCapture {
        val rate = sampleRates.firstOrNull { minimumBuffer(it) > 0 }
            // No input at all (an emulator without a microphone, a route with none).
            ?: throw DictationError.AudioUnavailable()
        val format = DictationAudioFormat(sampleRate = rate, channelCount = 1)
        val record = try {
            AudioRecord.Builder()
                .setAudioSource(MediaRecorder.AudioSource.VOICE_RECOGNITION)
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(rate)
                        .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
                        .build(),
                )
                .setBufferSizeInBytes(maxOf(minimumBuffer(rate) * 2, BUFFER_FRAMES * 2 * 4))
                .build()
        } catch (denied: SecurityException) {
            throw DictationError.MicrophoneDenied()
        } catch (failure: Exception) {
            throw DictationError.AudioUnavailable()
        }
        val audioManager = context.getSystemService(AudioManager::class.java)
        preferredInput(audioManager)?.let(record::setPreferredDevice)
        val started = record.state == AudioRecord.STATE_INITIALIZED &&
            runCatching { record.startRecording() }.isSuccess && record.recordingState == AudioRecord.RECORDSTATE_RECORDING
        if (!started) {
            record.release()
            throw DictationError.AudioUnavailable()
        }
        // The mic keeps going if the app leaves mid-recording.
        val appContext = context.applicationContext
        DictationRecordingService.start(appContext)

        // A call or another recorder taking the mic, and route changes (a headset
        // plugged in) mid-recording, end it.
        val main = Handler(Looper.getMainLooper())
        var routed: Int? = null
        val routing = AudioRouting.OnRoutingChangedListener { router ->
            val id = router.routedDevice?.id
            val previous = routed
            routed = id
            if (previous != null && id != previous) onEvent(DictationCaptureEvent.Interrupted)
        }
        record.addOnRoutingChangedListener(routing, main)
        val removeModes = if (Build.VERSION.SDK_INT >= 31) {
            val modes = AudioManager.OnModeChangedListener { mode ->
                if (mode in callModes) onEvent(DictationCaptureEvent.Interrupted)
            }
            audioManager.addOnModeChangedListener(Executor(main::post), modes)
            fun() { audioManager.removeOnModeChangedListener(modes) }
        } else {
            fun() {}
        }
        val session = record.audioSessionId
        val recordings = object : AudioManager.AudioRecordingCallback() {
            override fun onRecordingConfigChanged(configs: MutableList<AudioRecordingConfiguration>) {
                val mine = configs.firstOrNull { it.clientAudioSessionId == session } ?: return
                if (Build.VERSION.SDK_INT >= 29 && mine.isClientSilenced) onEvent(DictationCaptureEvent.Interrupted)
            }
        }
        audioManager.registerAudioRecordingCallback(recordings, main)

        val running = Running(record) {
            record.removeOnRoutingChangedListener(routing)
            removeModes()
            audioManager.unregisterAudioRecordingCallback(recordings)
            DictationRecordingService.stop(appContext)
        }
        // The audio server died: this recorder will never deliver again.
        running.startReading(BUFFER_FRAMES, format, input) { onEvent(DictationCaptureEvent.Interrupted) }
        return DictationCapture(format = format, stop = running::stop)
    }

    private fun minimumBuffer(rate: Int) =
        AudioRecord.getMinBufferSize(rate, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)

    /** A wired or USB mic when one is plugged in, otherwise the phone's own. Bluetooth mics never: they'd need SCO. */
    private fun preferredInput(audioManager: AudioManager): AudioDeviceInfo? {
        val inputs = audioManager.getDevices(AudioManager.GET_DEVICES_INPUTS)
        fun first(vararg types: Int) = inputs.firstOrNull { it.type in types }
        return first(AudioDeviceInfo.TYPE_WIRED_HEADSET)
            ?: first(AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_ACCESSORY)
            ?: first(AudioDeviceInfo.TYPE_BUILTIN_MIC)
    }

    /** The recorder, its read loop and observers, stopped once. */
    private class Running(private val record: AudioRecord, private val onStop: () -> Unit) {
        @Volatile
        private var stopped = false
        private var thread: Thread? = null

        fun startReading(frames: Int, format: DictationAudioFormat, input: DictationInput, onDead: () -> Unit) {
            thread = Thread({
                val buffer = ShortArray(frames * format.channelCount)
                while (!stopped) {
                    val read = record.read(buffer, 0, buffer.size, AudioRecord.READ_BLOCKING)
                    if (read > 0) {
                        val samples = buffer.copyOf(read)
                        DictationLevels.update(samples)
                        input.append(DictationBuffer(samples, format))
                    } else if (read < 0) {
                        if (!stopped) onDead()
                        break
                    }
                }
            }, "voice-mic").apply {
                priority = Thread.MAX_PRIORITY
                start()
            }
        }

        @Synchronized
        fun stop() {
            if (stopped) return
            stopped = true
            runCatching { record.stop() }
            thread?.join(500)
            onStop()
            record.release()
            DictationLevels.set(0f)
        }
    }
}
