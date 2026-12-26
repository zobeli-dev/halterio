package dev.halterio.android.design

import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import kotlin.math.max

/**
 * A hit area of at least [min] around a control drawn at [width] × [height],
 * without changing its size in the layout: the rest of the chain (the
 * `clickable` and the drawing) is measured at the larger size and centred
 * over the smaller one, so the extra area reaches past the control's bounds.
 * Put it before `clickable`; draw the visible part at its own size inside.
 */
fun Modifier.hitArea(width: Dp, height: Dp = width, min: Dp = Metrics.touchTarget): Modifier = layout { measurable, _ ->
    val w = width.roundToPx()
    val h = height.roundToPx()
    val targetW = max(w, min.roundToPx())
    val targetH = max(h, min.roundToPx())
    val placeable = measurable.measure(Constraints.fixed(targetW, targetH))
    layout(w, h) { placeable.place((w - targetW) / 2, (h - targetH) / 2) }
}
