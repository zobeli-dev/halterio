// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import android.os.SystemClock
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.LockOpen
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Palette
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** After a tap opens the bar, a quick second tap on the mic would land on a bar button; they ignore taps this long. */
private const val TAP_GUARD_MILLIS = 400L

/**
 * The bar and its hold layer fade (and scale) in where they sit, as the composer folds. Leaving is
 * state, not a removal, so it fades out in place, and [onLeft] runs once that has finished. Locked
 * again mid-fade, it comes back from where it is and stays.
 */
@Composable
internal fun DictationBarPresence(
    isLeaving: Boolean, reducedMotion: Boolean, modifier: Modifier = Modifier, onLeft: () -> Unit = {}, content: @Composable () -> Unit,
) {
    val presence = remember { Animatable(0f) }
    val left by rememberUpdatedState(onLeft)
    LaunchedEffect(isLeaving) {
        val spec = when {
            !isLeaving && presence.value == 0f -> DictationMotion.fold<Float>(folding = true, reducedMotion)
            else -> DictationMotion.micro(arriving = !isLeaving, reducedMotion)
        }
        presence.animateTo(if (isLeaving) 0f else 1f, spec)
        // A cancelled fade (recording again) never gets here.
        if (isLeaving) left()
    }
    val p = presence.value
    Box(
        modifier.alpha(p.coerceIn(0f, 1f)).scale(if (reducedMotion) 1f else 0.96f + 0.04f * p)
            // Leaving, it's gone for TalkBack.
            .then(if (isLeaving) Modifier.clearAndSetSemantics { } else Modifier),
    ) { content() }
}

/**
 * Recording takes the composer's control row: × (the composer's own + turned, beneath) · the scope ·
 * ■ Stop, into the draft · ↑ Send. While the mic is held only × and the scope show and the bar takes
 * no touches; locked, Stop and Send fade and scale in in their own places.
 *
 * [micCenterX] is the mic's centre in the bar (dp from its left), or null when unmeasured.
 */
@Composable
internal fun DictationScopeBar(
    pose: DictationBarPose,
    /** A turn runs and can be steered: holding ↑ offers the choice. */
    steers: Boolean,
    micCenterX: Float?,
    onStop: () -> Unit,
    onSend: (DictationDelivery) -> Unit,
    modifier: Modifier = Modifier,
) {
    val density = LocalDensity.current
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    var width by remember { mutableFloatStateOf(0f) }
    var lockedAt by remember { mutableLongStateOf(-1L) }
    val diameter = min(34f * density.fontScale, 44f)
    // Initial too: TalkBack opens the bar already locked, and the tap guard still applies.
    LaunchedEffect(pose.isLocked, pose.live.id) { if (pose.isLocked) lockedAt = SystemClock.uptimeMillis() }
    val guarded: (() -> Unit) -> Unit = { action ->
        val recent = lockedAt >= 0 && SystemClock.uptimeMillis() - lockedAt < TAP_GUARD_MILLIS
        if (pose.lockedBySliding || !recent) action()
    }
    val slot = DictationBarPose.slot
    val leadingInset = if (pose.isHolding) 84f else 6 + slot + 2
    val edgeDistance = if (micCenterX == null) 0f else if (rtl) micCenterX else width - micCenterX
    val trailingInset = if (pose.isHolding && micCenterX != null && width > 0) {
        max(6f, edgeDistance + 48 - min(0f, pose.follow.x))
    } else {
        6 + slot * 2 + DictationBarPose.spacing + 2
    }
    val guides by animateFloatAsState(
        if (pose.guidesShown) 1f else 0f, DictationMotion.micro(pose.guidesShown, pose.reducedMotion), label = "barGuides",
    )
    Box(modifier.onSizeChanged { width = it.width / density.density }) {
        DotScopeView(
            if (rtl) DotScopeInsets(trailingInset, leadingInset) else DotScopeInsets(leadingInset, trailingInset),
            pose.reducedMotion,
            // 6 dp past the bar on every side, as its insets count.
            Modifier.matchParentSize().outset(6.dp).alpha(if (pose.cancelArmed) 0.28f else 1 - pose.cancelProgress * 0.35f),
        )
        Row(Modifier.matchParentSize(), verticalAlignment = Alignment.CenterVertically) {
            // The composer's × beneath takes these touches.
            Spacer(Modifier.width(slot.dp))
            // Locked, the bar owns every touch past the ×: a tap on a disabled ■ or ↑, or between
            // them, never falls through to the controls beneath. Holding, it takes none.
            Spacer(
                Modifier.weight(1f).fillMaxHeight()
                    .then(if (pose.isLocked) Modifier.pointerInput(Unit) { detectTapGestures { } } else Modifier),
            )
            LockedReveal(pose) {
                val finishing = pose.isFinishing && !pose.isSending
                BarButton(
                    Icons.Rounded.Stop, 20.dp, Palette.text, Palette.selected, diameter.dp,
                    // Not "Stop": while a turn runs that's the composer's Stop agent.
                    label = if (finishing) "Finishing dictation" else "Stop recording",
                    hint = "Put the words in your message",
                    showsProgress = finishing, enabled = pose.isLocked && !pose.isFinishing, hidden = !pose.isLocked || pose.isLeaving,
                ) { guarded(onStop) }
            }
            Spacer(Modifier.width(DictationBarPose.spacing.dp))
            LockedReveal(pose) {
                var menu by remember { mutableStateOf(false) }
                BarButton(
                    Icons.Rounded.ArrowUpward, 18.dp, Palette.onPlate, Palette.plate, diameter.dp,
                    label = if (pose.isSending) "Sending" else if (steers) "Queue" else "Send",
                    showsProgress = pose.isSending, enabled = pose.isLocked && !pose.isSending, hidden = !pose.isLocked || pose.isLeaving,
                    onLongClick = if (steers) ({ guarded { menu = true } }) else null,
                    steer = if (steers) ({ guarded { onSend(DictationDelivery.Steer) } }) else null,
                ) { guarded { onSend(DictationDelivery.Default) } }
                HalterioMenu(menu, { menu = false }) {
                    MenuItem("Steer now") { menu = false; onSend(DictationDelivery.Steer) }
                    MenuItem("Queue") { menu = false; onSend(DictationDelivery.Default) }
                }
            }
        }
        if (guides > 0f) {
            Icon(
                Icons.Rounded.ChevronLeft, null, tint = Palette.muted,
                modifier = Modifier.align(Alignment.CenterStart).padding(start = 46.dp).size(20.dp).alpha((guides * (1 - pose.cancelProgress * 0.6f)).coerceIn(0f, 1f)),
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun BarButton(
    icon: ImageVector, glyph: Dp, foreground: Color, background: Color, diameter: Dp,
    label: String, showsProgress: Boolean, enabled: Boolean, hidden: Boolean,
    hint: String? = null, onLongClick: (() -> Unit)? = null, steer: (() -> Unit)? = null,
    onClick: () -> Unit,
) {
    Box(
        Modifier.size(DictationBarPose.slot.dp).clip(CircleShape)
            .then(
                if (enabled) {
                    Modifier.combinedClickable(role = Role.Button, onClickLabel = hint, onLongClickLabel = onLongClick?.let { "Steer or queue" }, onLongClick = onLongClick, onClick = onClick)
                } else {
                    Modifier
                },
            )
            .then(
                if (hidden) {
                    Modifier.clearAndSetSemantics { }
                } else {
                    Modifier.semantics(mergeDescendants = true) {
                        contentDescription = label
                        if (steer != null && enabled) customActions = listOf(CustomAccessibilityAction("Steer now") { steer(); true })
                    }
                },
            ),
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(diameter).background(background, CircleShape), contentAlignment = Alignment.Center) {
            if (showsProgress) {
                CircularProgressIndicator(color = foreground, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
            } else {
                Icon(icon, null, tint = foreground, modifier = Modifier.size(glyph))
            }
        }
    }
}

/** Stop and Send appear in their own places once a recording locks. */
@Composable
private fun LockedReveal(pose: DictationBarPose, content: @Composable () -> Unit) {
    val p by animateFloatAsState(if (pose.isLocked) 1f else 0f, DictationMotion.micro(pose.isLocked, pose.reducedMotion), label = "lockedReveal")
    Box(Modifier.alpha(p.coerceIn(0f, 1f)).scale(if (pose.reducedMotion) 1f else 0.6f + 0.4f * p)) { content() }
}

/**
 * The parts of a held recording that leave the bar's row, drawn above the composer: the circle that
 * grows out of the mic under the finger and the lock target above it. Locking fades both out where
 * they are. Purely visual. [mic] is in root px; this layer finds its own place under it.
 */
@Composable
internal fun DictationHoldCircle(pose: DictationBarPose, mic: Rect, modifier: Modifier = Modifier) {
    val density = LocalDensity.current
    var origin by remember { mutableStateOf(Offset.Zero) }
    val follower = remember { DictationLevelFollower() }
    var swell by remember { mutableFloatStateOf(0f) }
    val reduced = pose.reducedMotion
    val swells = pose.isHolding && pose.showsHoldGuides && !reduced
    LaunchedEffect(swells) {
        if (!swells) swell = 0f else while (true) withFrameNanos { now -> swell = follower.step(DictationLevels.level, now) }
    }
    val guides by animateFloatAsState(if (pose.guidesShown) 1f else 0f, DictationMotion.micro(pose.guidesShown, reduced), label = "holdGuides")
    // Locked or sent, the circle and the target leave where they are.
    val shown = !pose.isLocked && !pose.isSentFromHold && !pose.isLeaving
    val circleAlpha by animateFloatAsState(if (shown) 1f else 0f, DictationMotion.micro(shown, reduced), label = "holdCircleAlpha")
    val circleScale by animateFloatAsState(
        if (reduced || shown) 1f else if (pose.isSentFromHold) 0.5f else 0.8f, DictationMotion.micro(shown, reduced), label = "holdCircleScale",
    )
    val sentRise by animateFloatAsState(if (pose.isSentFromHold && !reduced) -36f else 0f, DictationMotion.swap(arriving = false, reduced), label = "holdSentRise")
    val grown = pose.showsGrownCircle
    val diameter by animateFloatAsState(
        if (grown) DictationBarPose.holdDiameter else min(34f * density.fontScale, 44f), DictationMotion.micro(grown, reduced), label = "holdCircleSize",
    )
    val follow = pose.follow
    val followX by animateFloatAsState(follow.x, DictationMotion.follow(reduced), label = "followX")
    val followY by animateFloatAsState(follow.y, DictationMotion.follow(reduced), label = "followY")
    val armed by animateFloatAsState(if (pose.lockArmed) 1f else 0f, DictationMotion.micro(pose.lockArmed, reduced), label = "lockArmed")
    val sign = if (LocalLayoutDirection.current == LayoutDirection.Rtl) -1f else 1f
    val center = (mic.center - origin) / density.density
    Layout(
        modifier = modifier.onGloballyPositioned { origin = it.positionInRoot() }.clearAndSetSemantics { },
        content = {
            Icon(
                Icons.Rounded.KeyboardArrowUp, null, tint = Palette.muted,
                modifier = Modifier.size(20.dp).alpha((guides * (1 - pose.lockProgress * 0.6f)).coerceIn(0f, 1f)),
            )
            Box(
                Modifier.size(DictationBarPose.targetDiameter.dp).alpha(guides.coerceIn(0f, 1f)).scale(if (reduced) 1f else 1f + 0.1f * armed)
                    // A ring apart from whatever it floats over, an amber button too.
                    .background(Palette.canvas, CircleShape).padding(2.dp).background(Palette.selected, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Box(Modifier.fillMaxSize().alpha(armed.coerceIn(0f, 1f)).background(Palette.plate, CircleShape))
                Icon(
                    if (pose.lockArmed) Icons.Rounded.Lock else Icons.Rounded.LockOpen, null,
                    tint = if (pose.lockArmed) Palette.onPlate else Palette.muted, modifier = Modifier.size(18.dp),
                )
            }
            Box(
                Modifier.size(diameter.coerceAtLeast(0f).dp).scale(circleScale * (1 + swell * 0.1f)).alpha(circleAlpha.coerceIn(0f, 1f))
                    .background(Palette.plate, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Rounded.Mic, null, tint = Palette.onPlate, modifier = Modifier.size(if (grown) 28.dp else 18.dp))
            }
        },
    ) { measurables, constraints ->
        val placeables = measurables.map { it.measure(Constraints()) }
        layout(constraints.maxWidth, constraints.maxHeight) {
            fun place(index: Int, x: Float, y: Float) {
                val placeable = placeables[index]
                placeable.place((x.dp.toPx() - placeable.width / 2f).roundToInt(), (y.dp.toPx() - placeable.height / 2f).roundToInt())
            }
            // Before the mic is measured there's nowhere to draw.
            if (mic == Rect.Zero) return@layout
            if (guides > 0f) {
                place(0, center.x, center.y - DictationBarPose.holdDiameter / 2 - 15 + followY * 0.5f)
                place(1, center.x, center.y - DictationBarPose.holdDiameter / 2 - 30 - DictationBarPose.targetDiameter / 2)
            }
            place(2, center.x + followX * sign, center.y + followY + sentRise)
        }
    }
}

/** Lays the element out [by] past its incoming bounds on every side, without changing its own size. */
private fun Modifier.outset(by: Dp): Modifier = layout { measurable, constraints ->
    val extra = (by * 2).roundToPx()
    val placeable = measurable.measure(Constraints.fixed(constraints.maxWidth + extra, constraints.maxHeight + extra))
    layout(constraints.maxWidth, constraints.maxHeight) { placeable.place(-by.roundToPx(), -by.roundToPx()) }
}
