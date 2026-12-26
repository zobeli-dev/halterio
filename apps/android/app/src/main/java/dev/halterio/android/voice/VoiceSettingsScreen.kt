package dev.halterio.android.voice

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui

/** Settings' row for voice mode: where speech is recognized now. */
@Composable
fun VoiceSettingsRow() {
    val app = LocalApp.current
    val settings = app.voice.settings
    SettingsRow(onClick = { app.select(AppModel.Route.Voice) }) {
        Icon(Icons.Rounded.Mic, null, tint = Palette.muted, modifier = Modifier.size(20.dp))
        Text("Voice", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
        val summary = when (settings.mode) {
            VoiceMode.ThisPhone -> VoiceMode.ThisPhone.title
            VoiceMode.Computer -> settings.computerId?.let { app.workspace.host(it)?.name ?: settings.computerName } ?: VoiceMode.Computer.title
        }
        Text(summary, style = ui(15f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
    }
}

/** Settings → Voice: recognize speech on this phone, or have one of the person's computers transcribe it. */
@Composable
fun VoiceSettingsScreen() {
    val app = LocalApp.current
    val voice = app.voice
    val settings = voice.settings
    val haptics = rememberHaptics()
    val online = voice.computers.filter { it.link.isOnline }.map { it.id }
    LaunchedEffect(online) { voice.checkReadiness() }

    Column(Modifier.fillMaxSize().background(Palette.canvas)) {
        ScreenHeader("Voice", onBack = { app.pop() }, centered = true)
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 40.dp)) {
            GroupLabel("Transcribe on")
            SettingsGroup(
                rows = VoiceMode.entries.map { mode ->
                    {
                        val selected = settings.mode == mode
                        SettingsRow(onClick = { haptics.selection(); settings.choose(mode) }) {
                            Column(Modifier.weight(1f).semantics { this.selected = selected }, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                Text(mode.title, style = ui(15f, FontWeight.Medium), color = Palette.text)
                                Text(
                                    if (mode == VoiceMode.ThisPhone) VoiceText.THIS_PHONE_DETAIL else VoiceText.COMPUTER_DETAIL,
                                    style = ui(12.5f), color = Palette.faint,
                                )
                            }
                            Check(selected)
                        }
                    }
                },
            )

            if (settings.mode == VoiceMode.Computer) {
                GroupLabel("Computer")
                val computers = voice.computers
                if (computers.isEmpty()) {
                    Text(
                        "No computers yet. Pair one on Computers, or sign in to Halterio.",
                        style = ui(14f), color = Palette.muted, modifier = Modifier.padding(horizontal = 22.dp),
                    )
                } else {
                    SettingsGroup(
                        rows = computers.map { host ->
                            {
                                val selected = settings.computerId == host.id
                                SettingsRow(onClick = { haptics.selection(); settings.chooseComputer(host.id, host.name) }) {
                                    Column(Modifier.weight(1f).semantics { this.selected = selected }, verticalArrangement = Arrangement.spacedBy(2.dp)) {
                                        Text(host.name, style = ui(15f, FontWeight.Medium), color = Palette.text)
                                        Text(
                                            voice.status(host), style = ui(12.5f),
                                            color = if (voice.isReady(host)) Palette.success else Palette.faint,
                                        )
                                    }
                                    Check(selected)
                                }
                            }
                        },
                    )
                }
                Text(
                    VoiceText.COMPUTER_FOOTER,
                    style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
                )
            }
        }
    }
}

@Composable
private fun Check(selected: Boolean) {
    Box(Modifier.size(20.dp)) {
        if (selected) Icon(Icons.Rounded.Check, "Selected", tint = Palette.accent, modifier = Modifier.size(20.dp))
    }
}
