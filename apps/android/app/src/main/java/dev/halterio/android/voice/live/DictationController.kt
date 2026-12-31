// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.halterio.android.voice.DictationText
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

enum class DictationHaptic { Tap, Threshold, Selection, Cancel, Error }

/** How a dictated message goes out: as the composer's Send does, or steering a running turn. */
enum class DictationDelivery { Default, Steer }

/** A composer on screen: its key (session id or "new"), its text, and what dictation does with it. */
class DictationComposer(
    val key: String,
    val draft: () -> String,
    val setDraft: (String) -> Unit,
    /** Sends [text] as a message, leaving the draft alone; false when it can't be sent now. */
    val send: (text: String, delivery: DictationDelivery) -> Boolean,
    /** Another recording may start while the last one's words are still on their way out. */
    val takesAnother: () -> Boolean = { true },
    val haptic: (DictationHaptic) -> Unit = {},
)

/**
 * Recording a message by voice (docs/design/mobile-app.md §4.11). The mic goes live as the finger
 * lands. Let go and the words are sent; tap, or slide up, and it records hands-free until Stop
 * (the words go into the draft) or Send; slide left and it's thrown away. The draft isn't touched
 * until the words land after it, so a cancel leaves it exactly as it was. Main thread.
 */
class DictationController(
    private val scope: CoroutineScope,
    /** What records the next press, by the settings as they are now. */
    private val recorder: () -> LiveDictation,
    /** The longest recording it takes, if there is one. */
    private val limitSeconds: () -> Int?,
    /** Why nothing can be recorded now, before the mic starts. */
    private val problem: () -> String?,
    /** A line under a composer; null clears it. */
    private val notice: (key: String, text: String?, isError: Boolean) -> Unit,
    /** Changes the draft of a session that's no longer on screen. */
    private val editDraft: (key: String, edit: (String) -> String) -> Unit,
) {
    sealed interface Phase {
        /** The mic is on (or its permission is being asked for) but the press isn't adopted yet. */
        data object Preparing : Phase
        data object Recording : Phase

        /** The mic is off and the last words are being recognized; with [send], they go out once they land. */
        data class Finishing(val send: DictationDelivery?) : Phase
    }

    data class Hold(
        /** Slid up or tapped: recording continues hands-free until Stop, Send or ×. */
        val isLocked: Boolean = false,
        /** What letting go will do instead of sending. A recording locked by sliding keeps [HoldArm.Lock]. */
        val armed: HoldArm? = null,
    )

    data class Live(val id: Int, val key: String, val phase: Phase = Phase.Preparing, val hold: Hold = Hold()) {
        val isRecording: Boolean get() = phase !is Phase.Finishing
    }

    /** A recording let go to send whose last words are still coming while a newer press records. */
    private data class Sending(
        val id: Int, val key: String, val draft: String, val delivery: DictationDelivery, val keepsAsDraft: Boolean = false,
    )

    private class Press(val recorder: LiveDictation, val token: Int) {
        /** The words so far. Not observed: they change many times a second and nothing draws them. */
        var words = ""
        var job: Job? = null
        var limit: Job? = null
    }

    var live by mutableStateOf<Live?>(null)
        private set

    /** The app is on screen and in front. Never sent while it isn't: the words wait in the draft. */
    var isActive = true

    private var sending: Sending? = null
    private val presses = HashMap<Int, Press>()
    private val composers = mutableListOf<DictationComposer>()
    private var lastId = 0

    val isBusy: Boolean get() = live != null || sending != null

    fun live(key: String): Live? = live?.takeIf { it.key == key }

    private fun composer(key: String) = composers.lastOrNull { it.key == key }
    private fun haptic(key: String, haptic: DictationHaptic) = composer(key)?.haptic?.invoke(haptic)

    // Composers

    fun attach(composer: DictationComposer) {
        composers += composer
        // The first press shouldn't stall behind the model.
        if (problem() == null) scope.launch { recorder().prepare() }
    }

    /** A composer leaving the screen ends its recording: the words go into its session's draft, unsent. */
    fun detach(composer: DictationComposer) {
        composers -= composer
        if (composer(composer.key) != null) return
        if (sending?.key == composer.key) sending = sending?.copy(keepsAsDraft = true)
        val live = live(composer.key) ?: return
        if (live.key == DictationText.NEW_SESSION) discard() else if (live.isRecording) finish(null) else dontSend()
    }

    /** The app left the screen: recording goes on, but nothing is sent from there. */
    fun enteredBackground() {
        isActive = false
        dontSend()
        sending = sending?.copy(keepsAsDraft = true)
    }

    private fun dontSend() {
        val live = live ?: return
        if (live.phase is Phase.Finishing) this.live = live.copy(phase = Phase.Finishing(null))
    }

    // The mic

    /** Touch down on the mic: recording starts now. */
    fun pressBegan(key: String) {
        val composer = composer(key) ?: return
        live?.let { last ->
            // Let go to send and pressed again before its last words landed: that message goes out
            // on its own, with its draft, and this press records the next one into an empty composer.
            val send = (last.phase as? Phase.Finishing)?.send
            if (last.key != key || send == null || sending != null || !composer.takesAnother()) return
            sending = Sending(last.id, key, composer.draft(), send)
            live = null
            composer.setDraft("")
        }
        notice(key, null, false)
        problem()?.let {
            composer.haptic(DictationHaptic.Error)
            return notice(key, it, true)
        }
        composer.haptic(DictationHaptic.Tap)
        start(key)
    }

    private fun start(key: String) {
        lastId += 1
        val id = lastId
        val recorder = recorder()
        // From the touch itself; the job below only adopts the recording.
        val press = Press(recorder, recorder.begin())
        presses[id] = press
        live = Live(id, key)
        press.job = scope.launch {
            val failure = try {
                val transcripts = recorder.start(press.token)
                ready(id, press)
                for (words in transcripts) press.words = words
                null
            } catch (cancelled: CancellationException) {
                if (!currentCoroutineContext().isActive) throw cancelled
                // Stopped before it reached the mic: over, with no words.
                null
            } catch (error: Exception) {
                error.message ?: DictationError.Recognizer().message
            }
            stopped(id, failure)
        }
    }

    private fun ready(id: Int, press: Press) {
        val live = live?.takeIf { it.id == id } ?: return
        if (live.phase == Phase.Preparing) this.live = live.copy(phase = Phase.Recording)
        val seconds = limitSeconds() ?: return
        press.limit = scope.launch {
            delay(seconds * 1000L)
            if (this@DictationController.live?.let { it.id == id && it.isRecording } != true) return@launch
            notice(live.key, DictationText.MINUTE_LIMIT, false)
            finish(null)
        }
    }

    /** The finger slid onto or off the lock or cancel target. */
    fun pressArmed(arm: HoldArm?) {
        val live = live ?: return
        if (live.hold.isLocked || live.hold.armed == arm || !live.isRecording) return
        haptic(live.key, if (arm == null) DictationHaptic.Selection else DictationHaptic.Threshold)
        this.live = live.copy(hold = live.hold.copy(armed = arm))
    }

    /** Tapped the mic (didn't hold): hands-free. */
    fun pressLocked() = lock(DictationHaptic.Selection)

    /** The system took the touch. That's no choice to stop or send, so recording goes on hands-free. */
    fun pressInterrupted() = lock(null)

    private fun lock(haptic: DictationHaptic?) {
        val live = live ?: return
        if (live.hold.isLocked || !live.isRecording) return
        haptic?.let { haptic(live.key, it) }
        this.live = live.copy(hold = Hold(isLocked = true))
    }

    /** Let go of a held mic: lock or cancel if armed, otherwise finish and send. */
    fun pressReleased() {
        val live = live ?: return
        if (live.hold.isLocked || !live.isRecording) return
        when {
            // The app is leaving, and that ended the touch: not letting go to send.
            !isActive -> pressInterrupted()
            live.hold.armed == HoldArm.Lock -> {
                haptic(live.key, DictationHaptic.Selection)
                // Stays armed: the bar knows it was slid open, not tapped.
                this.live = live.copy(hold = live.hold.copy(isLocked = true))
            }
            live.hold.armed == HoldArm.Cancel -> cancel()
            // Let go before the mic was ready: the permission prompt took the touch, or setup was
            // slow. Stopping now would lose it, so recording goes on hands-free, as after a tap.
            live.phase == Phase.Preparing -> pressInterrupted()
            else -> {
                haptic(live.key, DictationHaptic.Tap)
                finish(DictationDelivery.Default)
            }
        }
    }

    // The bar

    /** ×, or let go on the cancel target: nothing is kept and the draft was never touched. */
    fun cancel() {
        val live = live ?: return
        haptic(live.key, DictationHaptic.Cancel)
        discard()
    }

    /** ■: the words go into the draft. */
    fun stop() {
        val live = live ?: return
        if (!live.isRecording) return
        haptic(live.key, DictationHaptic.Tap)
        finish(null)
    }

    /** ↑: the words go out with the draft. After ■, while the last ones are still landing, too. */
    fun send(delivery: DictationDelivery) {
        val live = live ?: return
        if (live.phase == Phase.Finishing(null)) {
            haptic(live.key, DictationHaptic.Tap)
            this.live = live.copy(phase = Phase.Finishing(delivery))
        } else if (live.isRecording) {
            haptic(live.key, DictationHaptic.Tap)
            finish(delivery)
        }
    }

    private fun finish(send: DictationDelivery?) {
        val live = live ?: return
        val press = presses[live.id] ?: return
        this.live = live.copy(phase = Phase.Finishing(send))
        press.limit?.cancel()
        scope.launch { press.recorder.stop(press.token) }
    }

    /** Drop the recording: nothing is added and nothing is said. */
    fun discard() {
        val live = live ?: return
        this.live = null
        drop(live.id)
    }

    /** Drop everything, a message still on its way out too. */
    fun shutdown() {
        discard()
        sending?.let { drop(it.id) }
        sending = null
    }

    private fun drop(id: Int) {
        val press = presses.remove(id) ?: return
        press.job?.cancel()
        press.limit?.cancel()
        // The recorder's own scope: it must stop the mic even as this one ends.
        press.recorder.cancelNow(press.token)
    }

    // Where the words land

    private fun stopped(id: Int, failure: String?) {
        val press = presses.remove(id) ?: return
        press.limit?.cancel()
        val sending = sending?.takeIf { it.id == id }
        if (sending != null) {
            this.sending = null
            failure?.let { failed(sending.key, it) }
            val text = DictationText.join(sending.draft, press.words)
            val sent = failure == null && !sending.keepsAsDraft && deliver(sending.key, text, sending.delivery)
            // Ahead of anything typed since.
            if (!sent) edit(sending.key) { DictationText.join(text, it) }
            return
        }
        val live = live?.takeIf { it.id == id } ?: return
        this.live = null
        failure?.let { failed(live.key, it) }
        val delivery = (live.phase as? Phase.Finishing)?.send
        // The typed text as it is now: words follow it even if it changed under the recording.
        val composer = composer(live.key)
        if (delivery != null && failure == null && composer != null) {
            val typed = composer.draft()
            composer.setDraft("")
            val text = DictationText.join(typed, press.words)
            if (!deliver(live.key, text, delivery)) composer.setDraft(text)
        } else if (press.words.isNotBlank()) {
            edit(live.key) { DictationText.join(it, press.words) }
        }
    }

    private fun failed(key: String, message: String) {
        haptic(key, DictationHaptic.Error)
        notice(key, message, true)
    }

    private fun deliver(key: String, text: String, delivery: DictationDelivery): Boolean =
        isActive && composer(key)?.send?.invoke(text, delivery) == true

    private fun edit(key: String, change: (String) -> String) {
        val composer = composer(key)
        if (composer != null) composer.setDraft(change(composer.draft())) else editDraft(key, change)
    }
}
