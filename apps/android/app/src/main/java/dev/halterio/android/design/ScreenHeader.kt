package dev.halterio.android.design

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

/** The header of pushed screens: a matte back button, the title, and optional trailing controls. */
@Composable
fun ScreenHeader(
    title: String,
    onBack: () -> Unit,
    subtitle: String? = null,
    centered: Boolean = false,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    // On a page narrower than its pane, the header (and its hairline) still spans the pane.
    Column(Modifier.spanPane(LocalPaneWidth.current).fillMaxWidth().background(Palette.canvas).statusBarsPadding()) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxWidth().padding(start = 6.dp, end = 6.dp, bottom = 6.dp),
        ) {
            // Split view's first screen goes back by picking in the list beside it.
            if (LocalPaneRoot.current) Spacer(Modifier.width(if (centered) Metrics.minTarget else 8.dp)) else BackButton(onBack)
            Column(
                horizontalAlignment = if (centered) Alignment.CenterHorizontally else Alignment.Start,
                modifier = Modifier.weight(1f).semantics(mergeDescendants = true) { heading() },
            ) {
                Text(
                    title, style = ui(16f, FontWeight.SemiBold), color = Palette.text, maxLines = 1,
                    overflow = TextOverflow.Ellipsis, textAlign = if (centered) TextAlign.Center else TextAlign.Start,
                )
                if (!subtitle.isNullOrEmpty()) {
                    Text(subtitle, style = uiMono(11.5f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically,
                modifier = if (centered) Modifier.widthIn(min = Metrics.minTarget) else Modifier,
                content = trailing,
            )
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
    }
}
