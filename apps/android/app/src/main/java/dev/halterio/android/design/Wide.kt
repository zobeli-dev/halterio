package dev.halterio.android.design

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.unit.Dp

/**
 * True for the first screen in split view's detail pane (tablets, unfolded phones):
 * the list beside it is where you go back to, so its header has no back button.
 */
val LocalPaneRoot = staticCompositionLocalOf { false }

/** Full width up to [max], centred beyond it: transcripts, composers and forms on a wide pane. */
fun Modifier.centredMaxWidth(max: Dp): Modifier =
    fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = max)

/**
 * The pane's whole width while a page is drawn narrower, centred in it (RootView's
 * `Destination`). The page's header still spans the pane ([spanPane]).
 */
val LocalPaneWidth = staticCompositionLocalOf<Dp?> { null }

/** Lays this out across [width] (wider than its column), centred on the column. Nothing when null. */
fun Modifier.spanPane(width: Dp?): Modifier = if (width == null) this else layout { measurable, constraints ->
    if (!constraints.hasBoundedWidth) return@layout measurable.measure(constraints).let { layout(it.width, it.height) { it.place(0, 0) } }
    val full = maxOf(width.roundToPx(), constraints.maxWidth)
    val placeable = measurable.measure(constraints.copy(minWidth = full, maxWidth = full))
    layout(constraints.maxWidth, placeable.height) { placeable.place((constraints.maxWidth - full) / 2, 0) }
}
