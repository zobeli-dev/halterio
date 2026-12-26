package dev.halterio.android.screens

import android.Manifest
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.NotificationsOff
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import dev.halterio.android.app.HalterioApplication
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.ui
import dev.halterio.android.model.Host
import dev.halterio.android.notifications.NotificationCategory
import dev.halterio.android.notifications.NotificationSettings
import kotlinx.coroutines.launch

/**
 * Settings → Notifications (docs/design/mobile-app.md §4.9): what notifies,
 * from which computers, and what Android allows. Android has no Live
 * Activity, so there's no lock screen group.
 */
@Composable
fun NotificationsScreen() {
    val app = LocalApp.current
    val context = LocalContext.current
    val settings = HalterioApplication.notifier(context).settings
    val scope = rememberCoroutineScope()
    val denied = settings.permission == NotificationSettings.Permission.Denied

    // Android 13+ asks with its own prompt, which needs an activity: the page lends its own.
    val launcher = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { settings.answered(it) }
    DisposableEffect(settings, launcher) {
        settings.requester = { launcher.launch(Manifest.permission.POST_NOTIFICATIONS) }
        onDispose { settings.requester = null }
    }
    // Back from Android settings.
    LifecycleResumeEffect(settings) {
        settings.refresh()
        onPauseOrDispose {}
    }

    Column(Modifier.fillMaxSize().background(Palette.canvas)) {
        ScreenHeader("Notifications", onBack = { app.pop() }, centered = true)
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding()) {
            if (denied) DeniedCard(Modifier.padding(top = 12.dp)) { settings.openSystemSettings(context) }

            GroupLabel("Notify me when a session")
            SettingsGroup(
                rows = NotificationCategory.entries.map<NotificationCategory, @Composable () -> Unit> { category ->
                    {
                        SwitchRow(category.title, detail = category.detail, on = settings.isOn(category), disabled = denied) { on ->
                            scope.launch { settings.set(category, on) }
                        }
                    }
                },
            )

            GroupLabel("Computers")
            val hosts = app.workspace.hosts
            SettingsGroup(
                rows = if (hosts.isEmpty()) {
                    listOf<@Composable () -> Unit> { SettingsRow { Text("No computers yet", style = ui(15f), color = Palette.muted) } }
                } else {
                    hosts.map<Host, @Composable () -> Unit> { host ->
                        {
                            SwitchRow(host.name, icon = host.kindIcon, on = settings.isOn(computer = host.id), disabled = denied) { on ->
                                scope.launch { settings.set(computer = host.id, on) }
                            }
                        }
                    }
                },
            )
            Footnote("A computer that’s off here never notifies, whatever the switches above say.")

            Footnote(
                "Halterio notifies while it’s running: there’s no push service yet. When Android stops the app, " +
                    "nothing arrives until you open Halterio again. Answering a request from the lock screen asks you to unlock first.",
                Modifier.padding(top = 10.dp, bottom = 40.dp),
            )
        }
    }
}

@Composable
private fun DeniedCard(modifier: Modifier = Modifier, openSettings: () -> Unit) {
    Column(
        verticalArrangement = Arrangement.spacedBy(10.dp),
        modifier = modifier.padding(horizontal = 16.dp).fillMaxWidth()
            .background(Palette.requestFill, RoundedCornerShape(14.dp)).padding(16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Rounded.NotificationsOff, null, tint = Palette.needsYou, modifier = Modifier.size(18.dp))
            Text("Notifications are off", style = ui(15f, FontWeight.SemiBold), color = Palette.text)
        }
        Text(
            "Android doesn’t let Halterio notify you. Turn notifications on for Halterio in Android settings, then come back.",
            style = ui(13.5f), color = Palette.muted,
        )
        CapsuleButton("Open Android settings", openSettings, Modifier.padding(top = 2.dp), kind = ButtonKind.Primary, height = 38.dp)
    }
}

@Composable
private fun SwitchRow(
    title: String,
    detail: String? = null,
    icon: ImageVector? = null,
    on: Boolean,
    disabled: Boolean,
    set: (Boolean) -> Unit,
) {
    SettingsRow {
        if (icon != null) Icon(icon, null, tint = Palette.muted, modifier = Modifier.size(20.dp))
        Column(Modifier.weight(1f).padding(vertical = if (detail == null) 0.dp else 6.dp).alpha(if (disabled) 0.5f else 1f)) {
            Text(title, style = ui(15f, FontWeight.Medium), color = Palette.text)
            if (detail != null) Text(detail, style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(top = 2.dp))
        }
        Switch(
            on, set, enabled = !disabled,
            colors = SwitchDefaults.colors(checkedTrackColor = Palette.accent, checkedThumbColor = Color.White),
        )
    }
}

@Composable
private fun Footnote(text: String, modifier: Modifier = Modifier) {
    Text(text, style = ui(12.5f), color = Palette.faint, modifier = modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp))
}
