package dev.halterio.android.screens

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.ui
import dev.halterio.android.model.Snooze
import kotlinx.coroutines.delay
import java.time.Instant

/**
 * Snooze until (T21): the desktop's presets, each with when it ends. Opened
 * from a session's long-press menu (Android's swipe has one action a side,
 * and that one settles).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SnoozeSheet(threadId: String, onDismiss: () -> Unit) {
    val workspace = LocalApp.current.workspace
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val choices = remember(threadId) { Snooze.choices() }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = state,
        containerColor = Palette.canvas,
        shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius),
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 28.dp)) {
            Text("Snooze until", style = ui(22f, FontWeight.Bold), color = Palette.text, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp))
            Text(
                "It waits on the Snoozed shelf and comes back on its own, or sooner if it asks you something.",
                style = ui(14.5f), color = Palette.muted, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 6.dp),
            )
            SettingsGroup(
                Modifier.padding(top = 20.dp),
                rows = choices.map { choice ->
                    @Composable {
                        SettingsRow(onClick = { workspace.snooze(threadId, choice.until); onDismiss() }) {
                            Text(choice.label, style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Text(choice.detail, style = ui(14f), color = Palette.faint)
                        }
                    }
                },
            )
        }
    }
}

/** Moves the workspace's snooze clock when the soonest snooze ends: one timer, no polling. */
@Composable
fun SnoozeClock() {
    val workspace = LocalApp.current.workspace
    val next = workspace.nextSnoozeWake ?: return
    LaunchedEffect(next) {
        delay((next - Instant.now().toEpochMilli()).coerceAtLeast(0) + 50)
        workspace.tickSnoozeClock()
    }
}
