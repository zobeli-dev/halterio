package dev.halterio.android.screens

import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.NotificationsNone
import androidx.compose.material.icons.rounded.Palette as PaletteIcon
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.halterio.android.BuildConfig
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.LocalWallpaper
import dev.halterio.android.design.MatteSegmented
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.ScreenTitle
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui
import dev.halterio.android.model.HalterioSite
import dev.halterio.android.wallpaper.Hero
import dev.halterio.android.wallpaper.WallpaperAdjustment
import dev.halterio.android.wallpaper.WallpaperEffect
import dev.halterio.android.wallpaper.WallpaperFraming
import dev.halterio.android.wallpaper.WallpaperHero
import dev.halterio.android.wallpaper.WallpaperStore
import dev.halterio.android.voice.VoiceSettingsRow
import kotlinx.coroutines.launch

/** The Settings tab: the Halterio account, a row per page, then About. */
@Composable
fun SettingsScreen() {
    val app = LocalApp.current
    val browser = LocalUriHandler.current
    TabRootScroll(heroHeight = 380.dp) {
        Spacer(Modifier.height(Metrics.minTarget))
        ScreenTitle("Settings")
        Column {
            AccountSection()

            GroupLabel("App")
            SettingsGroup(
                rows = listOf(
                    {
                        SettingsRow(onClick = { app.select(AppModel.Route.Notifications) }) {
                            Icon(Icons.Rounded.NotificationsNone, null, tint = Palette.muted, modifier = Modifier.size(20.dp))
                            Text("Notifications", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                        }
                    },
                    { VoiceSettingsRow() },
                    {
                        SettingsRow(onClick = { app.select(AppModel.Route.Appearance) }) {
                            Icon(Icons.Rounded.PaletteIcon, null, tint = Palette.muted, modifier = Modifier.size(20.dp))
                            Text("Appearance", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                        }
                    },
                ),
            )
            dev.halterio.android.lock.LockSettingsSection(app.lock)
            GroupLabel("About")
            SettingsGroup(
                rows = listOf(
                    {
                        SettingsRow {
                            Text("Version", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Text("${BuildConfig.VERSION_NAME} (${BuildConfig.VERSION_CODE})", style = ui(15f), color = Palette.muted)
                        }
                    },
                    {
                        SettingsRow {
                            Text("Data", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Text(
                                when {
                                    app.workspace.isDemo -> "Demo workspace"
                                    app.account.isSignedIn -> "Account and paired computers"
                                    else -> "Paired computers"
                                },
                                style = ui(15f), color = Palette.muted,
                            )
                        }
                    },
                    {
                        SettingsRow(onClick = { runCatching { browser.openUri(HalterioSite.PRIVACY) } }) {
                            Text("Privacy policy", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Icon(Icons.AutoMirrored.Rounded.OpenInNew, "Opens halterio.com", tint = Palette.faint, modifier = Modifier.size(16.dp))
                        }
                    },
                ),
            )
        }
    }
}

/** Settings → Appearance: the desktop's background settings on the phone. */
@Composable
fun AppearanceScreen() {
    val app = LocalApp.current
    val wallpaper = LocalWallpaper.current
    val haptics = rememberHaptics()
    val scope = rememberCoroutineScope()
    var adjusting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var confirmRemove by remember { mutableStateOf(false) }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) scope.launch {
            try {
                wallpaper.setImage(uri)
            } catch (failure: Exception) {
                error = failure.message
            }
        }
    }

    Column(Modifier.fillMaxSize().background(Palette.canvas)) {
        ScreenHeader("Appearance", onBack = { app.pop() }, centered = true)
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding()) {
            SettingsGroup(
                Modifier.padding(top = 12.dp),
                rows = listOf(
                    {
                        SettingsRow {
                            Text("Theme", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Text("Halterio Dark", style = ui(15f), color = Palette.muted)
                        }
                    },
                    {
                        SettingsRow {
                            Text("Glass", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            MatteSegmented(
                                wallpaper.glass, WallpaperStore.Glass.entries, { it.label },
                                Modifier.width(180.dp).background(Palette.canvas, CircleShape),
                            ) { wallpaper.glass = it }
                        }
                    },
                ),
            )

            GroupLabel("Background")
            Preview(onAdjust = { adjusting = true })
            if (wallpaper.hasImage) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 10.dp)) {
                    for (effect in WallpaperEffect.entries) {
                        val selected = wallpaper.effect == effect
                        Column(
                            horizontalAlignment = Alignment.CenterHorizontally,
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                            modifier = Modifier.weight(1f).clip(RoundedCornerShape(15.dp))
                                .clickable(role = Role.RadioButton, onClickLabel = effect.label) { haptics.selection(); wallpaper.effect = effect },
                        ) {
                            val shape = RoundedCornerShape(12.dp)
                            Box(
                                Modifier.fillMaxWidth().border(2.dp, if (selected) Palette.text else Color.Transparent, RoundedCornerShape(15.dp)).padding(3.dp),
                            ) {
                                val thumbnail = wallpaper.thumbnails[effect]
                                Box(Modifier.fillMaxWidth().aspectRatio(1f).clip(shape).background(Palette.panel).border(1.dp, Palette.edge, shape)) {
                                    if (thumbnail != null) {
                                        Image(thumbnail, null, contentScale = ContentScale.Crop, filterQuality = FilterQuality.None, modifier = Modifier.fillMaxSize())
                                    }
                                }
                            }
                            Text(effect.label, style = ui(11.5f, FontWeight.Medium), color = if (selected) Palette.text else Palette.muted)
                        }
                    }
                }
            }

            val pickRow: @Composable () -> Unit = {
                SettingsRow(onClick = { picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }) {
                    Text(
                        if (wallpaper.hasImage) "Choose another image" else "Choose from Photos",
                        style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f),
                    )
                    Icon(Icons.Rounded.Image, null, tint = Palette.text, modifier = Modifier.size(20.dp))
                }
            }
            val rows = mutableListOf(pickRow)
            if (wallpaper.hasImage) {
                rows += {
                    SettingsRow {
                        Text("Tint glass from image", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                        Switch(
                            wallpaper.tintGlass, { wallpaper.tintGlass = it },
                            colors = SwitchDefaults.colors(checkedTrackColor = Palette.accent, checkedThumbColor = Color.White),
                        )
                    }
                }
                rows += {
                    SettingsRow(onClick = { confirmRemove = true }) {
                        Text("Remove background", style = ui(15f, FontWeight.Medium), color = Palette.danger)
                    }
                }
            }
            SettingsGroup(Modifier.padding(top = 14.dp), rows = rows)
            Text(
                "The image stays on this phone. It shows behind New session and at the top of Sessions, Computers and Settings.",
                style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp, bottom = 40.dp),
            )
        }
    }

    if (adjusting) FramingEditor { adjusting = false }
    error?.let {
        AlertDialog(
            onDismissRequest = { error = null },
            title = { Text("Couldn’t use that image", style = ui(18f, FontWeight.SemiBold)) },
            text = { Text(it, style = ui(14f)) },
            confirmButton = { TextButton({ error = null }) { Text("OK", color = Palette.text) } },
            containerColor = Palette.panel,
        )
    }
    if (confirmRemove) {
        AlertDialog(
            onDismissRequest = { confirmRemove = false },
            title = { Text("Remove the background image?", style = ui(18f, FontWeight.SemiBold)) },
            confirmButton = {
                TextButton({ confirmRemove = false; wallpaper.remove() }) { Text("Remove", color = Palette.danger, style = ui(15f, FontWeight.SemiBold)) }
            },
            dismissButton = { TextButton({ confirmRemove = false }) { Text("Cancel", color = Palette.text) } },
            containerColor = Palette.panel,
        )
    }
}

/** The canvas in miniature: hero, cutout and a composer outline. */
@Composable
private fun Preview(onAdjust: () -> Unit) {
    val wallpaper = LocalWallpaper.current
    val density = LocalDensity.current
    val shape = RoundedCornerShape(16.dp)
    BoxWithConstraints(Modifier.padding(horizontal = 16.dp).fillMaxWidth().height(190.dp).clip(shape).background(Palette.canvas).border(1.dp, Palette.edge, shape)) {
        val composer = with(density) {
            Rect(28.dp.toPx(), (maxHeight - 82.dp).toPx(), (maxWidth - 28.dp).toPx(), (maxHeight - 36.dp).toPx())
        }
        WallpaperHero(maxHeight, cutout = composer)
        Box(
            Modifier.offset(28.dp, maxHeight - 82.dp).width(maxWidth - 56.dp).height(46.dp)
                .matteGlass(GlassTint.OverArt, RoundedCornerShape(15.dp)),
        )
        if (!wallpaper.hasImage) {
            Text("No background", style = ui(14f, FontWeight.Medium), color = Palette.faint, modifier = Modifier.align(Alignment.Center))
        } else {
            Box(
                Modifier.align(Alignment.TopEnd).padding(10.dp).height(30.dp).clip(CircleShape)
                    .matteGlass(GlassTint.OverArt, CircleShape).clickable(role = Role.Button, onClick = onAdjust).padding(horizontal = 12.dp),
                contentAlignment = Alignment.Center,
            ) { Text("Adjust", style = ui(13f, FontWeight.Medium), color = Palette.text) }
        }
    }
}

/** Drag to pan and pinch to zoom, on the New session canvas proportions. */
@Composable
private fun FramingEditor(onDone: () -> Unit) {
    val wallpaper = LocalWallpaper.current
    var adjustment by remember { mutableStateOf(wallpaper.adjustment) }
    BackHandler(onBack = onDone)
    BoxWithConstraints(Modifier.fillMaxSize().background(Palette.canvas)) {
        val density = LocalDensity.current
        val heroHeight = maxHeight * Hero.CANVAS_RATIO
        val bounds = with(density) { maxWidth.toPx() to heroHeight.toPx() }
        Box(
            Modifier.fillMaxSize().pointerInput(Unit) {
                detectTransformGestures { _, pan, zoom, _ ->
                    val source = wallpaper.sourceSize ?: return@detectTransformGestures
                    var next = adjustment.copy(zoom = adjustment.zoom * zoom).normalized
                    next = WallpaperFraming.panned(
                        next, pan.x.toDouble(), pan.y.toDouble(),
                        source.first.toDouble(), source.second.toDouble(), bounds.first.toDouble(), bounds.second.toDouble(),
                    )
                    adjustment = next
                }
            },
        ) {
            WallpaperHero(heroHeight, adjustment = adjustment)
        }
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 8.dp)) {
                TextButton(onDone) { Text("Cancel", style = ui(16f), color = Palette.text) }
                Spacer(Modifier.weight(1f))
                Text("Adjust", style = ui(16f, FontWeight.SemiBold), color = Palette.text)
                Spacer(Modifier.weight(1f))
                TextButton({ wallpaper.adjustment = adjustment; onDone() }) { Text("Done", style = ui(16f, FontWeight.SemiBold), color = Palette.text) }
            }
            Spacer(Modifier.weight(1f))
            Text("Drag to move, pinch to zoom", style = ui(13f, FontWeight.Medium), color = Palette.muted, modifier = Modifier.padding(bottom = 30.dp))
            CapsuleButton("Reset", { adjustment = WallpaperAdjustment() }, kind = ButtonKind.Secondary, height = 40.dp, modifier = Modifier.padding(bottom = 20.dp))
        }
    }
}
