// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import android.provider.Settings
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.platform.LocalContext
import kotlin.math.PI

/** Dictation's springs and fades. Under Reduce Motion everything is one short cross-fade. */
internal object DictationMotion {
    private val easeOut = CubicBezierEasing(0f, 0f, 0.58f, 1f)
    private val easeInOut = CubicBezierEasing(0.42f, 0f, 0.58f, 1f)

    /** Small things: they arrive with a little bounce and leave faster. */
    fun <T> micro(arriving: Boolean, reduced: Boolean): FiniteAnimationSpec<T> =
        if (reduced) fade() else if (arriving) springOf(0.26, 0.15) else springOf(0.18)

    /** The composer folding to its control row, and opening again. */
    fun <T> fold(folding: Boolean, reduced: Boolean): FiniteAnimationSpec<T> =
        if (reduced) fade() else springOf(if (folding) 0.26 else 0.34)

    /** The controls under the bar: out at once, back a beat after the row opens. */
    fun <T> swap(arriving: Boolean, reduced: Boolean): FiniteAnimationSpec<T> = when {
        reduced -> fade()
        arriving -> tween(220, delayMillis = 50, easing = easeOut)
        else -> tween(140, easing = easeOut)
    }

    /** The held circle leaning after the finger. */
    fun <T> follow(reduced: Boolean): FiniteAnimationSpec<T> = if (reduced) tween(0) else springOf(0.18)

    private fun <T> fade(): FiniteAnimationSpec<T> = tween(200, easing = easeInOut)

    private fun <T> springOf(seconds: Double, bounce: Double = 0.0): FiniteAnimationSpec<T> {
        val omega = 2 * PI / seconds
        return spring(dampingRatio = (1 - bounce).toFloat(), stiffness = (omega * omega).toFloat())
    }
}

/** Animations are off in Android's settings (Remove animations). */
@Composable
internal fun rememberReduceMotion(): Boolean {
    val context = LocalContext.current
    return remember { Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f }
}
