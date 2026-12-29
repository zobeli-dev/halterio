// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import androidx.compose.ui.geometry.Offset
import kotlin.math.max
import kotlin.math.min

/**
 * Where the recording is, as both halves of the bar draw it: the buttons and scope inside the
 * composer, and the hold layer's circle and lock target above it.
 */
data class DictationBarPose(
    val live: DictationController.Live,
    val drag: DictationDrag,
    val reducedMotion: Boolean,
    /** A sustained hold, not a tap: the circle has grown and the targets show. */
    val showsHoldGuides: Boolean,
    val isLeaving: Boolean,
) {
    val isLocked: Boolean get() = live.hold.isLocked

    /** Slid up and let go, rather than tapped. */
    val lockedBySliding: Boolean get() = isLocked && live.hold.armed == HoldArm.Lock
    val isFinishing: Boolean get() = !live.isRecording
    val isSending: Boolean get() = (live.phase as? DictationController.Phase.Finishing)?.send != null
    val isHolding: Boolean get() = !isLocked && !isFinishing && !isLeaving

    /** Let go with nothing armed: the circle flies off with the message. */
    val isSentFromHold: Boolean get() = !isLocked && isSending
    val cancelArmed: Boolean get() = isHolding && live.hold.armed == HoldArm.Cancel
    val lockArmed: Boolean get() = isHolding && live.hold.armed == HoldArm.Lock
    val guidesShown: Boolean get() = isHolding && (showsHoldGuides || live.hold.armed != null)

    /** The circle under the finger at its full size, rather than the mic's. */
    val showsGrownCircle: Boolean get() = showsHoldGuides && !isLeaving

    /** Each target's feedback: its progress, blended by direction. */
    val lockProgress: Float
        get() = if (!isHolding) 0f else min(1f, DictationHoldTracker.Progress.of(drag.translation).lock) * DictationHoldTracker.weights(drag.translation).lock
    val cancelProgress: Float
        get() = if (!isHolding) 0f else min(1f, DictationHoldTracker.Progress.of(drag.translation).cancel) * DictationHoldTracker.weights(drag.translation).cancel

    /** How far the circle leans after the finger (dp). Still under Reduce Motion. */
    val follow: Offset
        get() {
            if (!isHolding || reducedMotion) return Offset.Zero
            val weights = DictationHoldTracker.weights(drag.translation)
            val up = max(drag.translation.y * 0.3f, -(DictationHoldTracker.lockDistance * 0.3f + 4))
            val left = max(drag.translation.x * 0.3f, -(DictationHoldTracker.cancelDistance * 0.42f + 6))
            return Offset(min(4f, if (left < 0) left * weights.cancel else left), min(4f, if (up < 0) up * weights.lock else up))
        }

    companion object {
        const val holdDiameter = 68f
        const val targetDiameter = 38f
        const val spacing = 4f

        /** 48 dp, Android's minimum target. */
        const val slot = 48f
    }
}

/**
 * The live input level, eased for the hold circle's swell: quick to rise, slower to fall, never the
 * raw per-buffer value.
 */
class DictationLevelFollower {
    private var value = 0f
    private var lastNanos: Long? = null

    fun step(target: Float, nowNanos: Long): Float {
        val elapsed = min(0.1f, (nowNanos - (lastNanos ?: nowNanos)) / 1_000_000_000f)
        lastNanos = nowNanos
        val rate = if (target > value) 18f else 6f
        value += (target - value) * min(1f, elapsed * rate)
        return value
    }
}
