package dev.halterio.android.screens

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.halterio.android.R
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.wallpaper.WallpaperHero

/**
 * Split view's pane with nothing open (tablets, unfolded phones): the wallpaper
 * fading down from the top, as on New session, and what to do next.
 */
@Composable
fun EmptyDetail(tab: AppModel.Tab) {
    val app = LocalApp.current
    BoxWithConstraints(Modifier.fillMaxSize().background(Palette.canvas)) {
        WallpaperHero(maxHeight * 0.6f)
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.align(Alignment.Center).widthIn(max = 420.dp).padding(horizontal = 32.dp),
        ) {
            Image(
                painterResource(R.drawable.halterio_logo), null,
                colorFilter = ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(0f) }),
                modifier = Modifier.width(56.dp).alpha(0.35f),
            )
            val (title, line) = when (tab) {
                AppModel.Tab.Threads ->
                    if (app.workspace.hosts.isEmpty()) "No computers yet" to "Pair a computer, or sign in to the Halterio account your computers use."
                    else "No session open" to "Pick one from the list, or start a new one."
                AppModel.Tab.Computers -> "No computer open" to "Pick one to see its projects, sessions and what it lets this device do."
                AppModel.Tab.Settings -> "Settings" to "Pick a setting from the list."
            }
            Text(title, style = ui(19f, FontWeight.SemiBold), color = Palette.text, modifier = Modifier.semantics { heading() })
            Text(line, style = ui(14.5f), color = Palette.muted, textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth())
            when (tab) {
                AppModel.Tab.Threads -> if (app.workspace.hosts.isNotEmpty()) {
                    CapsuleButton(
                        "New session", { app.newThread = AppModel.NewThreadRequest() },
                        kind = ButtonKind.Primary, height = 46.dp, modifier = Modifier.padding(top = 10.dp),
                    )
                    Text("Ctrl+N", style = uiMono(12f), color = Palette.faint)
                } else {
                    CapsuleButton(
                        "Pair a computer", { app.pairing = AppModel.PairingRequest() },
                        kind = ButtonKind.Primary, height = 46.dp, modifier = Modifier.padding(top = 10.dp),
                    )
                }
                AppModel.Tab.Computers -> CapsuleButton(
                    "Pair a computer", { app.pairing = AppModel.PairingRequest() }, height = 40.dp, modifier = Modifier.padding(top = 10.dp),
                )
                AppModel.Tab.Settings -> Box(Modifier)
            }
        }
    }
}
