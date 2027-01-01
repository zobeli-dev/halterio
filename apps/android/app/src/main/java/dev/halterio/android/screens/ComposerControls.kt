package dev.halterio.android.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.unit.dp
import dev.halterio.android.voice.DictationRow
import dev.halterio.android.voice.DictationUi
import dev.halterio.android.voice.hiddenWhileDictating

/** Leave the mic mounted beside Send throughout a press. Only the settings
 * move to a separate line when the model and access no longer fit. */
@Composable
internal fun ComposerControls(
    dictation: DictationUi,
    newSession: Boolean = false,
    add: @Composable () -> Unit,
    settings: @Composable RowScope.() -> Unit,
    actions: @Composable RowScope.() -> Unit,
) {
    val recording = dictation.isUp
    DictationRow(dictation) {
        Layout(modifier = Modifier.fillMaxWidth(), content = {
            Box { add() }
            Row(
                Modifier.hiddenWhileDictating(dictation), verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp), content = settings,
            )
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp), content = actions)
        }) { children, constraints ->
            val width = constraints.maxWidth
            val gap = 4.dp.roundToPx()
            val loose = constraints.copy(minWidth = 0, minHeight = 0)
            val (leading, chips, trailing) = children.map { it.measure(loose) }
            val separate = leading.width + chips.width + trailing.width + gap * 2 > width
            val rowHeight = maxOf(leading.height, trailing.height, if (separate) 0 else chips.height)
            val top = if (separate && !recording) chips.height + gap else 0
            val trailingX = width - trailing.width
            layout(width, rowHeight + top) {
                leading.placeRelative(0, top + (rowHeight - leading.height) / 2)
                trailing.placeRelative(trailingX, top + (rowHeight - trailing.height) / 2)
                if (!recording) {
                    val x = if (newSession) {
                        (if (separate) width else trailingX - gap) - chips.width
                    } else if (separate) 0 else leading.width + gap
                    chips.placeRelative(x, if (separate) 0 else (rowHeight - chips.height) / 2)
                }
            }
        }
    }
}
