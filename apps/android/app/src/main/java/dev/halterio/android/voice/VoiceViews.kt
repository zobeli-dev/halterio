package dev.halterio.android.voice

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Mic
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono

/**
 * The mic beside Send: tap to record, tap to stop. While recording it shows
 * the time and a stop square; while transcribing, a spinner. The words land
 * in [draft] through [onDraft], never sent.
 */
@Composable
fun DictationButton(composerKey: String, draft: String, onDraft: (String) -> Unit) {
    val voice = LocalApp.current.voice
    val context = LocalContext.current
    val haptics = rememberHaptics()
    val currentDraft by rememberUpdatedState(draft)
    val currentOnDraft by rememberUpdatedState(onDraft)
    DisposableEffect(voice, composerKey) {
        val composer = VoiceModel.Composer(composerKey, { currentDraft }, { currentOnDraft(it) })
        voice.attach(composer)
        onDispose { voice.detach(composer) }
    }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) voice.start(composerKey, currentDraft) else voice.fail(composerKey, VoiceText.MICROPHONE_DENIED)
    }

    val recording = voice.isRecording(composerKey)
    val transcribing = voice.isTranscribing(composerKey)
    val busyElsewhere = voice.phase != VoiceModel.Phase.Idle && !recording && !transcribing
    fun tap() {
        haptics.selection()
        if (recording) return voice.stop()
        voice.precheck()?.let { return voice.fail(composerKey, it) }
        val granted = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        if (voice.needsMicrophone && !granted) permission.launch(Manifest.permission.RECORD_AUDIO) else voice.start(composerKey, currentDraft)
    }

    Row(verticalAlignment = Alignment.CenterVertically) {
        if (recording) {
            val seconds = voice.elapsedSeconds
            Text(
                "%d:%02d".format(seconds / 60, seconds % 60), style = uiMono(13f, FontWeight.Medium), color = Palette.danger,
                modifier = Modifier.semantics { contentDescription = "Recording, $seconds seconds" },
            )
        }
        val label = when {
            recording -> "Stop dictating"
            transcribing -> "Transcribing"
            else -> "Dictate"
        }
        Box(
            Modifier.size(Metrics.minTarget).clip(CircleShape)
                .clickable(enabled = !transcribing && !busyElsewhere, role = Role.Button, onClick = ::tap)
                .semantics {
                    role = Role.Button
                    contentDescription = label
                },
            contentAlignment = Alignment.Center,
        ) {
            Box(
                Modifier.size(34.dp).alpha(if (busyElsewhere) 0.35f else 1f)
                    .background(if (recording) Palette.danger.copy(alpha = 0.22f) else Color.White.copy(alpha = 0.08f), CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                when {
                    recording -> Box(Modifier.size(11.dp).background(Palette.danger, RoundedCornerShape(2.5.dp)))
                    transcribing -> CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
                    else -> Icon(Icons.Rounded.Mic, null, tint = Palette.text, modifier = Modifier.size(18.dp))
                }
            }
        }
    }
}

/** Why the last dictation into this composer added nothing; × dismisses it. */
@Composable
fun DictationNotice(composerKey: String, modifier: Modifier = Modifier) {
    val voice = LocalApp.current.voice
    val notice = voice.notices[composerKey] ?: return
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        Text(
            notice.text, style = ui(12.5f), color = if (notice.isError) Palette.danger else Palette.muted,
            modifier = Modifier.weight(1f),
        )
        Icon(
            Icons.Rounded.Close, "Dismiss", tint = Palette.faint,
            modifier = Modifier.size(28.dp).clip(CircleShape).clickable(role = Role.Button) { voice.dismiss(composerKey) }.padding(6.dp),
        )
    }
}
