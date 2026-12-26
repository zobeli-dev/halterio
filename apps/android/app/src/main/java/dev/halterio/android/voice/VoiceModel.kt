package dev.halterio.android.voice

import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.halterio.android.model.Host
import dev.halterio.android.model.Workspace
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/** A line under a composer: why its dictation added nothing. Dismissable; the next recording clears it. */
data class VoiceNotice(val text: String, val isError: Boolean)

/**
 * Phone voice mode (docs/design/mobile-app.md §4.11): one dictation at a
 * time, into whichever composer started it. Tap to record, tap to stop; the
 * words go into the composer as editable text by [DictationToken]'s rules and
 * are never sent. Main thread.
 */
class VoiceModel(
    val settings: VoiceSettings,
    private val workspace: Workspace,
    private val transcriber: ComputerTranscriber,
    /** The phone's microphone and recognizer; null in the demo, which only pretends to record. */
    private val platform: VoicePlatform?,
) {
    sealed interface Phase {
        data object Idle : Phase
        data class Recording(val key: String, val startedAt: Long) : Phase
        data class Transcribing(val key: String) : Phase
    }

    sealed interface Readiness {
        data object Checking : Readiness
        data class Known(val readiness: VoiceReadiness) : Readiness
    }

    /** A composer on screen: its key (session id or "new"), its text, and how to change it. */
    class Composer(val key: String, val draft: () -> String, val setDraft: (String) -> Unit)

    /** Captures: what the demo does once the composer is on screen. */
    sealed interface Script {
        data object Dictating : Script
        data class Dictated(val draft: String) : Script
    }

    var phase by mutableStateOf<Phase>(Phase.Idle)
        private set
    var elapsedSeconds by mutableStateOf(0)
        private set
    var notices by mutableStateOf(mapOf<String, VoiceNotice>())
        private set

    /** Settings → Voice: what each computer said when last asked, by host id. */
    var readiness by mutableStateOf(mapOf<String, Readiness>())
        private set

    var script: Script? = null

    val isDemo: Boolean get() = platform == null

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val composers = mutableListOf<Composer>()
    private var token: DictationToken? = null
    private var dictation: Dictation? = null
    private var ticker: Job? = null
    private val asking = mutableSetOf<String>()

    fun attach(composer: Composer) {
        composers += composer
        when (val script = script) {
            Script.Dictating -> {
                this.script = null
                start(composer.key, composer.draft(), since = 7_000)
            }
            is Script.Dictated -> {
                this.script = null
                val outcome = DictationToken(composer.key, script.draft).resolve(composer.key, script.draft, VoiceText.DEMO_WORDS)
                if (outcome is DictationOutcome.Inserted) composer.setDraft(outcome.draft)
            }
            null -> {}
        }
    }

    /** A composer leaving the screen takes its recording with it. */
    fun detach(composer: Composer) {
        composers -= composer
        if ((phase as? Phase.Recording)?.key == composer.key && composers.none { it.key == composer.key }) cancel()
    }

    // Recording

    fun isRecording(key: String) = (phase as? Phase.Recording)?.key == key
    fun isTranscribing(key: String) = (phase as? Phase.Transcribing)?.key == key

    /** The microphone is needed: not in the demo, nor for a computer fed from the debug WAV file. */
    val needsMicrophone: Boolean
        get() = platform != null && !(settings.mode == VoiceMode.Computer && platform.feedsFile)

    /** Why a recording can't start now, before asking for the microphone. */
    fun precheck(): String? = when (settings.mode) {
        VoiceMode.ThisPhone -> if (platform != null && !platform.onDeviceAvailable) VoiceText.ON_DEVICE_UNAVAILABLE else null
        VoiceMode.Computer -> computerProblem()
    }

    private fun computerProblem(): String? {
        val id = settings.computerId ?: return VoiceText.CHOOSE_COMPUTER
        val host = workspace.host(id)
            ?: return settings.computerName?.let(VoiceText::offline) ?: VoiceText.CHOOSE_COMPUTER
        return if (host.link.isOnline) null else VoiceText.offline(host.name)
    }

    fun fail(key: String, message: String) {
        notices = notices + (key to VoiceNotice(message, isError = true))
    }

    fun dismiss(key: String) {
        notices = notices - key
    }

    /** Start recording for the composer [key] holding [draft]. [since] backdates it (captures). */
    fun start(key: String, draft: String, since: Long = 0) {
        if (phase != Phase.Idle) return
        notices = notices - key
        precheck()?.let { return fail(key, it) }
        token = DictationToken(key, draft)
        val startedAt = SystemClock.elapsedRealtime() - since
        phase = Phase.Recording(key, startedAt)
        elapsedSeconds = (since / 1000).toInt()
        dictation = try {
            begin()
        } catch (failure: Exception) {
            token = null
            phase = Phase.Idle
            return fail(key, failure.message ?: "Couldn’t start recording.")
        }
        if (phase !is Phase.Recording) return
        ticker = scope.launch {
            while (isActive) {
                val elapsed = SystemClock.elapsedRealtime() - startedAt
                elapsedSeconds = (elapsed / 1000).toInt()
                if (elapsed >= Pcm.MAX_SECONDS * 1000L) return@launch stop()
                delay(250)
            }
        }
    }

    private fun begin(): Dictation {
        val platform = platform ?: return DemoDictation()
        return when (settings.mode) {
            VoiceMode.ThisPhone -> platform.recognize(::finish)
            VoiceMode.Computer -> ComputerDictation(platform.capture().also { it.start() }, settings.computerId.orEmpty())
        }
    }

    /** Stop recording; the words follow. */
    fun stop() {
        val recording = phase as? Phase.Recording ?: return
        ticker?.cancel()
        phase = Phase.Transcribing(recording.key)
        dictation?.stop()
    }

    /** Drop the dictation: nothing is added and nothing is said. */
    fun cancel() {
        ticker?.cancel()
        dictation?.cancel()
        dictation = null
        token = null
        phase = Phase.Idle
    }

    fun shutdown() {
        cancel()
        scope.cancel()
    }

    private fun finish(result: Result<String>) {
        val token = token ?: return
        this.token = null
        ticker?.cancel()
        dictation = null
        phase = Phase.Idle
        result.fold(
            onSuccess = { words ->
                val composer = composers.lastOrNull()
                when (val outcome = token.resolve(composer?.key, composer?.draft?.invoke(), words)) {
                    is DictationOutcome.Inserted -> composer?.setDraft(outcome.draft)
                    else -> outcome.notice?.let { notices = notices + (token.composerKey to VoiceNotice(it, isError = false)) }
                }
            },
            onFailure = { fail(token.composerKey, it.message ?: "Couldn’t transcribe that.") },
        )
    }

    /** Records into memory; on stop, the computer transcribes it and the audio is dropped. */
    private inner class ComputerDictation(private val capture: PcmCapture, private val hostId: String) : Dictation {
        private var job: Job? = null

        override fun stop() {
            job = scope.launch {
                val result = try {
                    // In memory only, and gone with this block.
                    val pcm = capture.stop()
                    computerProblem()?.let { throw VoiceFailure(it) }
                    Result.success(transcriber.transcribe(hostId, pcm))
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    Result.failure(failure)
                }
                finish(result)
            }
        }

        override fun cancel() {
            job?.cancel()
            capture.cancel()
        }
    }

    /** The demo pretends: no microphone, and about a second of "Transcribing". */
    private inner class DemoDictation : Dictation {
        private var job: Job? = null

        override fun stop() {
            job = scope.launch {
                val words = try {
                    if (settings.mode == VoiceMode.Computer) {
                        transcriber.transcribe(settings.computerId.orEmpty(), ByteArray(0))
                    } else {
                        delay(1000)
                        VoiceText.DEMO_WORDS
                    }
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    return@launch finish(Result.failure(failure))
                }
                finish(Result.success(words))
            }
        }

        override fun cancel() {
            job?.cancel()
        }
    }

    // Settings → Voice

    /** The computers a recording can go to: paired and the account's (relayed WSL distros aren't hosts). */
    val computers: List<Host> get() = workspace.hosts

    /** Ask each online computer whether it can transcribe; offline ones aren't asked. */
    fun checkReadiness() {
        for (host in computers) {
            if (!host.link.isOnline || host.id in asking) continue
            asking += host.id
            if (host.id !in readiness) readiness = readiness + (host.id to Readiness.Checking)
            scope.launch {
                val answer = try {
                    transcriber.readiness(host.id)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (failure: Exception) {
                    VoiceReadiness(false, message = failure.message)
                } finally {
                    asking -= host.id
                }
                readiness = readiness + (host.id to Readiness.Known(answer))
            }
        }
    }

    /** A computer's line in Settings → Voice. */
    fun status(host: Host): String {
        if (!host.link.isOnline) return "Offline"
        return when (val known = readiness[host.id]) {
            null, Readiness.Checking -> "Checking…"
            is Readiness.Known -> when {
                known.readiness.ready -> "Ready"
                known.readiness.needsUpdate -> "Needs an update"
                else -> known.readiness.message ?: "Can’t transcribe right now"
            }
        }
    }

    fun isReady(host: Host): Boolean = host.link.isOnline && (readiness[host.id] as? Readiness.Known)?.readiness?.ready == true

    companion object {
        fun demo(workspace: Workspace) = VoiceModel(VoiceSettings(VoicePreferences.Memory()), workspace, DemoTranscriber(), null)
    }
}
