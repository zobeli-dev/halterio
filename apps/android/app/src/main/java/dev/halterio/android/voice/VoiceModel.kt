package dev.halterio.android.voice

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.halterio.android.model.Host
import dev.halterio.android.model.Workspace
import dev.halterio.android.voice.live.DictationComposer
import dev.halterio.android.voice.live.DictationController
import dev.halterio.android.voice.live.DictationEngines
import dev.halterio.android.voice.live.LiveDictation
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** A line under a composer: why its dictation added nothing. Dismissable; the next recording clears it. */
data class VoiceNotice(val text: String, val isError: Boolean)

/**
 * Phone voice mode (docs/design/mobile-app.md §4.11): one dictation at a time, into whichever
 * composer started it ([DictationController]), its words made on this phone or on a chosen
 * computer. Main thread.
 */
class VoiceModel(
    val settings: VoiceSettings,
    private val workspace: Workspace,
    private val transcriber: ComputerTranscriber,
    /** The phone's microphone and recognizer; null in the demo, which only pretends to record. */
    private val platform: VoicePlatform?,
) {
    sealed interface Readiness {
        data object Checking : Readiness
        data class Known(val readiness: VoiceReadiness) : Readiness
    }

    /** Captures: what the demo does once the composer is on screen. */
    sealed interface Script {
        data object Dictating : Script
        data class Dictated(val draft: String) : Script
    }

    var notices by mutableStateOf(mapOf<String, VoiceNotice>())
        private set

    /** Settings → Voice: what each computer said when last asked, by host id. */
    var readiness by mutableStateOf(mapOf<String, Readiness>())
        private set

    var script: Script? = null

    /** Changes the draft of a session that isn't on screen: where words land once it's left. */
    var editDraft: (key: String, edit: (String) -> String) -> Unit = { _, _ -> }

    /** How the composer on screen asks for the microphone. */
    val permission = DictationPermission()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val asking = mutableSetOf<String>()

    private val onPhone by lazy {
        LiveDictation(platform?.phone(permission::request) ?: DictationEngines.demo { delay(1000); VoiceText.DEMO_WORDS })
    }
    private val onComputer by lazy {
        val transcribe: suspend (ByteArray) -> String = { pcm16 ->
            computerProblem()?.let { throw VoiceFailure(it) }
            // Nothing said: a press let go at once.
            if (platform != null && pcm16.isEmpty()) "" else transcriber.transcribe(settings.computerId.orEmpty(), pcm16)
        }
        LiveDictation(platform?.computer(permission::request, transcribe) ?: DictationEngines.demo { transcribe(ByteArray(0)) })
    }

    val dictation = DictationController(
        scope,
        recorder = { if (settings.mode == VoiceMode.ThisPhone) onPhone else onComputer },
        limitSeconds = { Pcm.MAX_SECONDS.takeIf { settings.mode == VoiceMode.Computer } },
        problem = ::precheck,
        notice = { key, text, isError -> if (text == null) dismiss(key) else notices = notices + (key to VoiceNotice(text, isError)) },
        editDraft = { key, edit -> editDraft(key, edit) },
    )

    fun attach(composer: DictationComposer) {
        dictation.attach(composer)
        when (val script = script) {
            Script.Dictating -> {
                dictation.pressBegan(composer.key)
                dictation.pressLocked()
            }
            is Script.Dictated -> composer.setDraft(DictationText.join(script.draft, VoiceText.DEMO_WORDS))
            null -> {}
        }
        script = null
    }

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

    fun dismiss(key: String) {
        notices = notices - key
    }

    fun shutdown() {
        dictation.shutdown()
        scope.cancel()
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

/**
 * Asks for `RECORD_AUDIO`. The composer on screen registers how (its `ActivityResultLauncher`); a
 * press without the permission asks through it. With nothing registered the answer is no.
 */
class DictationPermission {
    private var requester: (suspend () -> Boolean)? = null

    /** Installs [requester]; returns its removal. Main thread. */
    fun register(requester: suspend () -> Boolean): () -> Unit {
        this.requester = requester
        return { if (this.requester === requester) this.requester = null }
    }

    suspend fun request(): Boolean = withContext(Dispatchers.Main) { requester?.invoke() ?: false }
}
