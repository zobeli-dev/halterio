package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material.icons.rounded.UnfoldMore
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui
import dev.halterio.android.link.ffi.CloudAgentUse
import dev.halterio.android.link.ffi.CloudUseRow
import dev.halterio.android.link.ffi.CloudUseSetting
import dev.halterio.android.link.ffi.cloudFirstMaximum
import dev.halterio.android.link.ffi.cloudMaximumBoundsText
import dev.halterio.android.link.ffi.cloudUsePage
import dev.halterio.android.link.ffi.parseCloudMaximum
import dev.halterio.android.model.cloudUse
import dev.halterio.android.model.refreshAccountCloud
import dev.halterio.android.model.setCloudUse
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.launch

// "How agents use Cloud" (docs/design/cloud-providers.md §5) on the Computers
// tab: the warning that many machines run, the row that says how it is set,
// and the page behind both. Port of the iOS `CloudUseScreen.swift`.

/** Many machines run: Halterio's sentence. It stops nothing; a tap opens the setting. */
@Composable
fun CloudWarningCard(text: String) {
    val app = LocalApp.current
    val shape = RoundedCornerShape(Metrics.cardRadius)
    Row(
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().clip(shape).background(Palette.panel)
            .clickable(onClickLabel = "Opens How agents use Cloud", role = Role.Button) { app.select(AppModel.Route.CloudUse) }
            .padding(14.dp),
    ) {
        Icon(Icons.Rounded.WarningAmber, null, tint = Palette.warning, modifier = Modifier.size(18.dp))
        Text(text, style = ui(13.5f), color = Palette.text, modifier = Modifier.weight(1f))
    }
}

/** "How agents use Cloud", and how it is set. */
@Composable
fun CloudUseCard(use: CloudAgentUse) {
    val app = LocalApp.current
    val shape = RoundedCornerShape(Metrics.cardRadius)
    // Split view: its page is open beside the list.
    val open = app.isSplit && app.path(AppModel.Tab.Computers).firstOrNull() == AppModel.Route.CloudUse
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxWidth().background(Palette.panel, shape)
            .then(if (open) Modifier.background(Palette.selected, shape) else Modifier)
            .clip(shape).clickable(role = Role.Button) { app.select(AppModel.Route.CloudUse) }.padding(14.dp),
    ) {
        Box(Modifier.size(42.dp).background(Color.White.copy(alpha = 0.07f), RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
            Icon(Icons.Rounded.Tune, null, tint = Palette.text, modifier = Modifier.size(20.dp))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text("How agents use Cloud", style = ui(16f, FontWeight.SemiBold), color = Palette.text)
            Text(cloudUsePage(use).summary, style = ui(12.5f), color = Palette.muted)
        }
        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
    }
}

/** As many machines as agents need or the person's own maximum, when to warn, and when idle machines stop and stopped sandboxes go. */
@Composable
fun CloudUseScreen() {
    val app = LocalApp.current
    val workspace = app.workspace
    val scope = rememberCoroutineScope()
    val haptics = rememberHaptics()
    var asking by rememberSaveable { mutableStateOf(false) }
    // Shown at once, before the next frame; it saves to the end by itself.
    fun change(setting: CloudUseSetting, value: UInt?) {
        haptics.selection()
        scope.launch(start = CoroutineStart.UNDISPATCHED) { workspace.setCloudUse(setting, value) }
    }

    LaunchedEffect(Unit) { workspace.refreshAccountCloud() }
    LaunchedEffect(app.demoAsksMaximum) {
        // Captures open it with the question up.
        if (app.demoAsksMaximum) {
            app.demoAsksMaximum = false
            asking = true
        }
    }

    Column(Modifier.fillMaxSize().background(Palette.canvas)) {
        ScreenHeader("How agents use Cloud", onBack = { app.pop() }, centered = true)
        // Gone with the account, or at an edge from before it.
        val use = workspace.cloudUse ?: return@Column
        val page = cloudUsePage(use)
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding().padding(bottom = 40.dp)) {
            GroupLabel("Machines agents may run at once")
            SettingsGroup(
                rows = listOf(
                    { Choice(page.manyTitle, page.manyDetail, use.maxRunning == null) { change(CloudUseSetting.MAX_RUNNING, null) } },
                    { Choice(page.mostTitle, page.mostDetail, use.maxRunning != null, label = "Asks for the number") { asking = true } },
                ),
            )
            GroupLabel("Warning and savings")
            SettingsGroup(rows = page.rows.map { row -> { Picked(row) { change(row.setting, it) } } })
            workspace.cloudUseEdits.error?.let { Footer(it, Palette.danger) }
            use.note?.let { Footer(it, Palette.faint) }
        }
        if (asking) {
            MaximumDialog(use.maxRunning ?: cloudFirstMaximum(), dismiss = { asking = false }) {
                asking = false
                change(CloudUseSetting.MAX_RUNNING, it)
            }
        }
    }
}

@Composable
private fun Choice(title: String, detail: String, selected: Boolean, label: String? = null, pick: () -> Unit) {
    Row(
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().clickable(onClickLabel = label, role = Role.RadioButton, onClick = pick)
            .semantics { this.selected = selected }.padding(horizontal = 14.dp, vertical = 12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(title, style = ui(15f, FontWeight.Medium), color = Palette.text)
            Text(detail, style = ui(12.5f), color = Palette.faint)
        }
        Box(Modifier.size(20.dp)) {
            if (selected) Icon(Icons.Rounded.Check, null, tint = Palette.accent, modifier = Modifier.size(20.dp))
        }
    }
}

@Composable
private fun Picked(row: CloudUseRow, pick: (UInt?) -> Unit) {
    var choosing by remember { mutableStateOf(false) }
    Box {
        SettingsRow(onClick = { choosing = true }) {
            Column(Modifier.weight(1f).padding(vertical = 4.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(row.title, style = ui(15f, FontWeight.Medium), color = Palette.text)
                Text(row.detail, style = ui(12.5f), color = Palette.faint)
            }
            Text(row.label, style = ui(15f), color = Palette.muted, maxLines = 1)
            Icon(Icons.Rounded.UnfoldMore, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
        }
        Box(Modifier.align(Alignment.TopEnd)) {
            HalterioMenu(choosing, onDismiss = { choosing = false }) {
                for (choice in row.choices) {
                    MenuItem(choice.label, checked = choice.value == row.value) {
                        choosing = false
                        pick(choice.value)
                    }
                }
            }
        }
    }
}

@Composable
private fun Footer(text: String, color: Color) {
    Text(text, style = ui(12.5f), color = color, modifier = Modifier.fillMaxWidth().padding(start = 22.dp, end = 22.dp, top = 8.dp))
}

@Composable
private fun MaximumDialog(first: UInt, dismiss: () -> Unit, save: (UInt) -> Unit) {
    var typed by rememberSaveable(stateSaver = TextFieldValue.Saver) {
        mutableStateOf(first.toString().let { TextFieldValue(it, TextRange(0, it.length)) })
    }
    val most = parseCloudMaximum(typed.text)
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text("At most how many at once?", style = ui(18f, FontWeight.SemiBold)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(cloudMaximumBoundsText(), style = ui(13.5f), color = Palette.muted)
                Box(
                    Modifier.fillMaxWidth().heightIn(min = 46.dp)
                        .background(Color.Black.copy(alpha = 0.22f), RoundedCornerShape(12.dp)).padding(horizontal = 14.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    BasicTextField(
                        value = typed,
                        onValueChange = { typed = it },
                        singleLine = true,
                        textStyle = ui(16f).copy(color = Palette.text),
                        cursorBrush = SolidColor(Palette.accent),
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { most?.let(save) }),
                        modifier = Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = "Number" },
                    )
                }
            }
        },
        confirmButton = {
            TextButton({ most?.let(save) }, enabled = most != null) {
                Text("Save", color = if (most != null) Palette.accent else Palette.faint, style = ui(15f, FontWeight.Medium))
            }
        },
        dismissButton = { TextButton(dismiss) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
        containerColor = Palette.panel,
        titleContentColor = Palette.text,
    )
}
