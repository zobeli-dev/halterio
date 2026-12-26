package dev.halterio.android.lock

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Face
import androidx.compose.material.icons.rounded.Fingerprint
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.UnfoldMore
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.halterio.android.R
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Palette
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.ui
import dev.halterio.android.wallpaper.WallpaperHero

val LockBiometry.icon: ImageVector
    get() = when (this) {
        LockBiometry.Face -> Icons.Rounded.Face
        LockBiometry.ScreenLock -> Icons.Rounded.Lock
        else -> Icons.Rounded.Fingerprint
    }

/**
 * What covers the app: the wallpaper and the mark, plus Unlock while locked.
 * Unlocked but paused (recent apps, another app's dialog) it's the same
 * picture with nothing to press.
 */
@Composable
fun LockScreen(lock: AppLock) {
    val activity = LocalContext.current as? FragmentActivity
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    if (lock.isLocked && activity != null) {
        // Once by itself in front; after a cancel it waits for Unlock.
        LaunchedEffect(lock) { lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) { lock.autoUnlock(activity) } }
    }
    val top = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    BoxWithConstraints(Modifier.fillMaxSize().background(Palette.canvas)) {
        WallpaperHero(maxHeight * 0.72f + top)
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp),
            modifier = Modifier.fillMaxSize().navigationBarsPadding(),
        ) {
            Spacer(Modifier.weight(1f))
            Image(painterResource(R.drawable.halterio_logo), null, Modifier.width(64.dp))
            if (lock.isLocked) {
                Text(
                    "Halterio is locked", style = ui(20f, FontWeight.SemiBold), color = Palette.text,
                    modifier = Modifier.semantics { heading() },
                )
                val error = lock.error
                Text(
                    error ?: "Sessions keep running, and notifications still arrive.",
                    style = ui(14f), color = if (error == null) Palette.muted else Palette.warning,
                    textAlign = TextAlign.Center, modifier = Modifier.padding(horizontal = 40.dp),
                )
            }
            Spacer(Modifier.weight(1f))
            if (lock.isLocked) {
                val biometry = lock.availability.biometry
                CapsuleButton(
                    "Unlock",
                    onClick = { lock.unlock(activity) },
                    modifier = Modifier.padding(start = 32.dp, end = 32.dp, bottom = 24.dp),
                    kind = ButtonKind.Primary, height = 50.dp, expand = true,
                    enabled = !lock.state.authenticating, icon = biometry.icon,
                )
            }
        }
    }
}

/** Settings → Security: the lock switch and how long the app may be away. */
@Composable
fun LockSettingsSection(lock: AppLock) {
    val activity = LocalContext.current as? FragmentActivity
    val disabled = !lock.canTurnOn && !lock.isEnabled
    var choosing by remember { mutableStateOf(false) }
    GroupLabel("Security")
    SettingsGroup(
        rows = buildList {
            add {
                SettingsRow {
                    Icon(lock.availability.biometry.icon, null, tint = Palette.muted, modifier = Modifier.size(20.dp))
                    Text(
                        lock.title, style = ui(15f, FontWeight.Medium), color = Palette.text,
                        modifier = Modifier.weight(1f).alpha(if (disabled) 0.5f else 1f),
                    )
                    Switch(
                        lock.isEnabled, { on -> lock.setEnabled(on, activity) }, enabled = !disabled,
                        colors = SwitchDefaults.colors(checkedTrackColor = Palette.accent, checkedThumbColor = Color.White),
                    )
                }
            }
            if (lock.isEnabled) add {
                Box {
                    SettingsRow(onClick = { choosing = true }) {
                        Text("Lock again", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                        Text(lock.grace.title, style = ui(15f), color = Palette.muted)
                        Icon(Icons.Rounded.UnfoldMore, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                    }
                    Box(Modifier.align(Alignment.TopEnd)) {
                        HalterioMenu(choosing, onDismiss = { choosing = false }) {
                            for (grace in LockGrace.entries) {
                                MenuItem(grace.title, checked = grace == lock.grace) {
                                    lock.grace = grace
                                    choosing = false
                                }
                            }
                        }
                    }
                }
            }
        },
    )
    val unavailable = lock.availability as? LockAvailability.Unavailable
    val check = lock.availability.biometry.check
    Text(
        when {
            unavailable != null && !lock.isEnabled -> unavailable.reason
            lock.isEnabled -> "Halterio asks for your $check when it opens or comes back. Sessions keep running and notifications still arrive while it’s locked."
            else -> "Asks for your $check when Halterio opens, and hides it in recent apps."
        },
        style = ui(12.5f), color = if (unavailable != null && !lock.isEnabled) Palette.warning else Palette.faint,
        modifier = Modifier.fillMaxWidth().padding(start = 22.dp, end = 22.dp, top = 8.dp),
    )
}
