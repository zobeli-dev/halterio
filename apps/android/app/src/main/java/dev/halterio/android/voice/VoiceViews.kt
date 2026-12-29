package dev.halterio.android.voice

import android.Manifest
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredHeight
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui
import dev.halterio.android.voice.live.DictationBarPose
import dev.halterio.android.voice.live.DictationBarPresence
import dev.halterio.android.voice.live.DictationComposer
import dev.halterio.android.voice.live.DictationController
import dev.halterio.android.voice.live.DictationDelivery
import dev.halterio.android.voice.live.DictationDrag
import dev.halterio.android.voice.live.DictationHaptic
import dev.halterio.android.voice.live.DictationHoldCircle
import dev.halterio.android.voice.live.DictationMotion
import dev.halterio.android.voice.live.DictationScopeBar
import dev.halterio.android.voice.live.MicPressCallbacks
import dev.halterio.android.voice.live.micPressGesture
import dev.halterio.android.voice.live.rememberReduceMotion
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay

/** One composer's dictation, as its views share it ([rememberDictation]). */
@Stable
class DictationUi internal constructor(val key: String, private val controller: DictationController) {
    internal var reducedMotion by mutableStateOf(false)
    internal var steers by mutableStateOf(false)
    internal var drag by mutableStateOf(DictationDrag())
    internal var showsHoldGuides by mutableStateOf(false)

    /** Root px. */
    internal var micFrame by mutableStateOf(Rect.Zero)
    internal var barFrame by mutableStateOf(Rect.Zero)

    /** The bar's last recording, drawn until it has faded out. */
    internal var leaving by mutableStateOf<DictationController.Live?>(null)

    internal val live: DictationController.Live? get() = controller.live(key)

    /** Recording, or finishing the last words: the composer is folded to the bar. */
    val isUp: Boolean get() = live != null

    /** What the composer's + does while recording: it's the ×. */
    val cancel: (() -> Unit)? get() = if (isUp) controller::cancel else null

    internal val pose: DictationBarPose?
        get() = (live ?: leaving)?.let { DictationBarPose(it, drag, reducedMotion, showsHoldGuides, isLeaving = live == null) }

    internal val callbacks = MicPressCallbacks(
        onBegan = { controller.pressBegan(key) },
        onDrag = { drag = it },
        onArmed = controller::pressArmed,
        onReleased = controller::pressReleased,
        onLocked = controller::pressLocked,
        onInterrupted = controller::pressInterrupted,
    )

    /** TalkBack's tap, which can't hold: hands-free at once. */
    internal fun activate(): Boolean {
        controller.pressBegan(key)
        controller.pressLocked()
        return true
    }

    internal fun stop() = controller.stop()
    internal fun send(delivery: DictationDelivery) = controller.send(delivery)
}

/**
 * Dictation into the composer [key], whose text is [draft]. [onSend] sends a dictated message and
 * says whether it could; [steers]: a turn runs and Send can steer it. [takesAnother]: a press may
 * record the next message while the last one's words are still coming.
 */
@Composable
fun rememberDictation(
    key: String,
    draft: String,
    onDraft: (String) -> Unit,
    steers: Boolean = false,
    takesAnother: Boolean = true,
    onSend: (text: String, delivery: DictationDelivery) -> Boolean,
): DictationUi {
    val voice = LocalApp.current.voice
    val haptics = rememberHaptics()
    val ui = remember(voice, key) { DictationUi(key, voice.dictation) }
    ui.steers = steers
    ui.reducedMotion = rememberReduceMotion()

    // The draft as it's written, not as it was last drawn: words land after what is there now.
    val text = remember(key) { arrayOf(draft) }
    text[0] = draft
    val currentOnDraft by rememberUpdatedState(onDraft)
    val currentOnSend by rememberUpdatedState(onSend)
    val currentTakesAnother by rememberUpdatedState(takesAnother)
    DisposableEffect(voice, key) {
        val composer = DictationComposer(
            key,
            draft = { text[0] },
            setDraft = { text[0] = it; currentOnDraft(it) },
            send = { words, delivery -> currentOnSend(words, delivery) },
            takesAnother = { currentTakesAnother },
            haptic = {
                when (it) {
                    DictationHaptic.Tap -> haptics.tap()
                    DictationHaptic.Threshold -> haptics.threshold()
                    DictationHaptic.Selection -> haptics.selection()
                    DictationHaptic.Cancel, DictationHaptic.Error -> haptics.warning()
                }
            },
        )
        voice.attach(composer)
        onDispose { voice.dictation.detach(composer) }
    }

    val asked = remember { arrayOf<CompletableDeferred<Boolean>?>(null) }
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted -> asked[0]?.complete(granted) }
    DisposableEffect(voice, launcher) {
        val remove = voice.permission.register {
            CompletableDeferred<Boolean>().also {
                asked[0] = it
                launcher.launch(Manifest.permission.RECORD_AUDIO)
            }.await()
        }
        onDispose(remove)
    }

    LifecycleResumeEffect(voice) {
        voice.dictation.isActive = true
        onPauseOrDispose { voice.dictation.isActive = false }
    }
    LifecycleEventEffect(Lifecycle.Event.ON_STOP) { voice.dictation.enteredBackground() }

    // A hold grows the circle and offers the lock target about 0.1 s in; a quick tap locks before
    // then and never shows them.
    val live = ui.live
    LaunchedEffect(ui, live?.id) {
        ui.showsHoldGuides = false
        if (live == null) return@LaunchedEffect
        delay(90)
        ui.showsHoldGuides = ui.live?.let { !it.hold.isLocked && it.isRecording } == true
    }
    LaunchedEffect(ui, live) { if (live != null) ui.leaving = live }
    return ui
}

/** What recording folds away: everything over the composer's control row. It stays mounted, so the draft, files and focus are there when it opens again. */
@Composable
fun DictationFold(dictation: DictationUi, content: @Composable ColumnScope.() -> Unit) {
    val up = dictation.isUp
    val fold by animateFloatAsState(if (up) 1f else 0f, DictationMotion.fold(up, dictation.reducedMotion), label = "composerFold")
    Column(
        verticalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxWidth()
            .then(if (fold > 0f) Modifier.clipToBounds() else Modifier)
            // The edge glides down over it: it keeps its place above the row.
            .layout { measurable, constraints ->
                val placeable = measurable.measure(constraints)
                val full = placeable.height + 12.dp.roundToPx()
                val height = (full * (1 - fold.coerceIn(0f, 1f))).toInt()
                layout(placeable.width, height) { placeable.place(0, height - full) }
            }
            .hiddenWhileDictating(dictation),
        content = content,
    )
}

/** The composer's control row, with the recording bar over it. */
@Composable
fun DictationRow(dictation: DictationUi, content: @Composable RowScope.() -> Unit) {
    val density = LocalDensity.current
    Box {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp), content = content)
        val pose = dictation.pose
        if (pose != null) {
            DictationBarPresence(
                pose.isLeaving, pose.reducedMotion, onLeft = { dictation.leaving = null },
                // 48 dp targets, centred on the row whatever its height.
                modifier = Modifier.matchParentSize().requiredHeight(DictationBarPose.slot.dp),
            ) {
                val mic = dictation.micFrame
                val bar = dictation.barFrame
                DictationScopeBar(
                    pose, dictation.steers,
                    micCenterX = if (mic == Rect.Zero || bar == Rect.Zero) null else (mic.center.x - bar.left) / density.density,
                    onStop = dictation::stop, onSend = dictation::send,
                    modifier = Modifier.fillMaxWidth().requiredHeight(DictationBarPose.slot.dp).onGloballyPositioned { dictation.barFrame = it.boundsInRoot() },
                )
            }
        }
    }
}

/** The circle under a held finger and its lock target, over the composer (the last thing in its Box). */
@Composable
fun BoxScope.DictationHoldLayer(dictation: DictationUi) {
    val pose = dictation.pose ?: return
    DictationBarPresence(pose.isLeaving, pose.reducedMotion, Modifier.matchParentSize()) {
        DictationHoldCircle(pose, dictation.micFrame, Modifier.matchParentSize())
    }
}

/** The bar takes the place of the composer's own controls. */
@Composable
fun Modifier.hiddenWhileDictating(dictation: DictationUi): Modifier {
    val up = dictation.isUp
    val alpha by animateFloatAsState(if (up) 0f else 1f, DictationMotion.swap(arriving = !up, dictation.reducedMotion), label = "composerControls")
    return this.alpha(alpha.coerceIn(0f, 1f)).then(if (up) Modifier.clearAndSetSemantics { } else Modifier)
}

/**
 * The mic beside Send. Recording starts as the finger lands: let go to send, tap or slide up to
 * record hands-free, slide left to cancel. It stays mounted under the bar, because it owns the
 * finger until it lifts.
 */
@Composable
fun DictationButton(dictation: DictationUi) {
    val locked = dictation.live?.hold?.isLocked == true
    Box(
        Modifier.hiddenWhileDictating(dictation)
            .size(Metrics.minTarget)
            .micPressGesture(isEnabled = !locked, dictation.callbacks)
            .onGloballyPositioned { dictation.micFrame = it.boundsInRoot() }
            .semantics(mergeDescendants = true) {
                role = Role.Button
                contentDescription = "Dictate"
                onClick(label = "record hands-free") { dictation.activate() }
            },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(34.dp).background(Color.White.copy(alpha = 0.08f), CircleShape), contentAlignment = Alignment.Center) {
            Icon(Icons.Rounded.Mic, null, tint = Palette.text, modifier = Modifier.size(18.dp))
        }
    }
}

/** What went wrong with the last dictation into this composer; × dismisses it. */
@Composable
fun DictationNotice(composerKey: String, modifier: Modifier = Modifier) {
    val voice = LocalApp.current.voice
    val notice = voice.notices[composerKey] ?: return
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        Text(
            notice.text, style = ui(12.5f), color = if (notice.isError) Palette.danger else Palette.muted,
            modifier = Modifier.weight(1f),
        )
        Icon(
            Icons.Rounded.Close, "Dismiss", tint = Palette.faint,
            modifier = Modifier.size(28.dp).clip(CircleShape).clickable(role = Role.Button) { voice.dismiss(composerKey) }.padding(6.dp),
        )
    }
}
