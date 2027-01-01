package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material.icons.rounded.StarBorder
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.PickerScreen
import dev.halterio.android.design.ProviderMark
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.AgentCatalog
import dev.halterio.android.model.AgentInfo
import dev.halterio.android.model.CatalogModel
import dev.halterio.android.model.Harness
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.ModelOption
import dev.halterio.android.model.ModelPicker
import dev.halterio.android.model.ModelRow
import dev.halterio.android.model.PickerTab

/**
 * The model chip: provider mark, model, effort, and ⚡ when fast mode is on. Opens the
 * picker sheet (the desktop panel, docs/design/mobile-app.md): rail of agents, model
 * rows with stars, Reasoning, settings, and the Standard | Fast footer.
 */
@Composable
fun ModelMenu(
    choice: ModelChoice,
    catalog: AgentCatalog,
    /** The computer the catalog is from: an agent's models are fetched there on demand. */
    hostId: String?,
    prominent: Boolean = false,
    wraps: Boolean = false,
    /** Opens the sheet at once (a demo screen). */
    startOpen: Boolean = false,
    onChange: (ModelChoice) -> Unit,
) {
    // Keyed: a demo screen opened over another one (captures) still starts open.
    var open by remember(startOpen) { mutableStateOf(startOpen) }
    val chip = ModelPicker.chip(choice, catalog)
    val effort = chip.effort?.let { ", $it effort" }.orEmpty()
    val shape = if (wraps) RoundedCornerShape(15.dp) else CircleShape
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.heightIn(min = if (wraps) Metrics.touchTarget else Metrics.minTarget).clip(shape)
            .clickable(role = Role.Button, onClickLabel = "Model: ${choice.harness.displayName} ${chip.model}$effort${if (chip.fast) ", fast" else ""}") { open = true },
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.heightIn(min = 30.dp)
                .background(if (prominent) Color.Transparent else Color.White.copy(alpha = 0.06f), shape)
                .padding(horizontal = if (prominent) 4.dp else 10.dp, vertical = 5.dp),
        ) {
            ProviderMark(choice.harness, if (prominent) 14.dp else 12.dp)
            val size = if (prominent) 13.5f else 12.5f
            val style = ui(size, if (prominent) FontWeight.SemiBold else FontWeight.Medium)
            if (wraps) {
                val summary = buildAnnotatedString {
                    append(chip.model)
                    chip.effort?.let { level ->
                        withStyle(SpanStyle(color = Palette.faint, fontWeight = FontWeight.Medium)) { append(" $level") }
                    }
                }
                Text(
                    summary, style = style, color = Palette.text, maxLines = 3,
                    overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
            } else {
                Text(chip.model, style = style, color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 120.dp))
                chip.effort?.let { Text(it, style = ui(size, FontWeight.Medium), color = Palette.faint, maxLines = 1) }
            }
            if (chip.fast) Icon(Icons.Rounded.Bolt, null, tint = Palette.accent, modifier = Modifier.size(13.dp))
        }
    }
    if (open) ModelPickerSheet(choice, catalog, hostId, onDismiss = { open = false }, onChange = onChange)
}

/** The model picker: a screen of its own on a phone, a dialog on a tablet ([PickerScreen]). */
@Composable
fun ModelPickerSheet(choice: ModelChoice, catalog: AgentCatalog, hostId: String?, onDismiss: () -> Unit, onChange: (ModelChoice) -> Unit) {
    PickerScreen(onDismiss) { close ->
        Column(Modifier.fillMaxSize()) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 20.dp, end = 8.dp, top = 6.dp, bottom = 6.dp)) {
                Text("Model", style = ui(17f, FontWeight.SemiBold), color = Palette.text)
                Spacer(Modifier.weight(1f))
                TextButton(close) { Text("Done", style = ui(16f, FontWeight.SemiBold), color = Palette.text) }
            }
            HorizontalDivider(color = Palette.hairline)
            PickerBody(choice, catalog, hostId, onChange, Modifier.weight(1f))
        }
    }
}

@Composable
private fun PickerBody(choice: ModelChoice, catalog: AgentCatalog, hostId: String?, onChange: (ModelChoice) -> Unit, modifier: Modifier) {
    val workspace = LocalApp.current.workspace
    val rail = ModelPicker.railAgents(catalog.agents, choice.wireHarness)
    var view by remember { mutableStateOf<PickerTab>(PickerTab.Agent(choice.wireHarness)) }
    var query by remember { mutableStateOf("") }
    // A tab with no models yet (an agent that isn't turned on but a session uses): ask its computer.
    val viewed = (view as? PickerTab.Agent)?.id
    LaunchedEffect(viewed, catalog.state) {
        if (viewed != null && catalog.state is AgentCatalog.State.Loaded && catalog.models(viewed).isEmpty()) workspace.loadModels(hostId, viewed)
    }

    when {
        catalog.state is AgentCatalog.State.Failed && catalog.agents.isEmpty() -> {
            Empty(modifier, (catalog.state as AgentCatalog.State.Failed).message.ifEmpty { "Couldn’t load the agents." }, null)
            return
        }
        catalog.state is AgentCatalog.State.Loaded && rail.isEmpty() -> {
            Empty(modifier, "No agents available", "Turn on an installed agent in Settings → Providers on the computer, or install an agent CLI there.")
            return
        }
    }

    val favorites = workspace.favorites
    val models = catalog.models(choice.wireHarness)
    val selected = ModelPicker.selectedModel(models, choice)
    // A choice saved at the old `ultracode` level reads as X-High with the switch on.
    val shown = ModelPicker.upgradeUltracode(choice, selected)
    val rows = ModelPicker.modelRows(query, view, rail, catalog, favorites)
    val twice = ModelPicker.ambiguousLabels(rows)
    val fast = ModelPicker.fastMode(selected, shown.modelOptions)
    val switches = ModelPicker.switchOptions(selected)

    Column(modifier.fillMaxWidth()) {
        Row(Modifier.weight(1f).fillMaxWidth()) {
            Rail(rail, view) { view = it; query = "" }
            Box(Modifier.width(1.dp).fillMaxHeight().background(Palette.hairline))
            Column(Modifier.weight(1f)) {
                SearchField(query) { query = it }
                val note = when {
                    rows.isNotEmpty() -> null
                    query.isNotBlank() -> "No models found"
                    view is PickerTab.Favorites -> "No starred models yet. Tap a model’s star."
                    catalog.state is AgentCatalog.State.Loading -> "Loading models…"
                    else -> "No models available"
                }
                LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 8.dp, vertical = 4.dp)) {
                    if (note != null) {
                        item {
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(12.dp)) {
                                if (catalog.state is AgentCatalog.State.Loading && query.isBlank()) {
                                    CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(14.dp))
                                }
                                Text(note, style = ui(14f), color = Palette.faint)
                            }
                        }
                    }
                    items(rows, key = { "${it.harness}/${it.model.id}" }) { row ->
                        ModelRowView(
                            row,
                            checked = row.harness == choice.wireHarness && row.model.id == selected?.id,
                            starred = ModelPicker.isFavorite(favorites, row.harness, row.model.id),
                            showDescription = row.model.label in twice,
                            onPick = {
                                // Another agent's model starts from its defaults; the sheet stays open for the effort.
                                onChange(ModelPicker.pick(shown, row.harness, row.model))
                            },
                            onStar = { workspace.favorites = ModelPicker.toggleFavorite(favorites, row.harness, row.model.id) },
                        )
                    }
                }
                HorizontalDivider(color = Palette.hairline)
                Side(shown, selected, catalog.agent(choice.wireHarness)?.reasoningLevels.orEmpty(), onChange)
            }
        }
        if (fast != null || switches.isNotEmpty()) {
            HorizontalDivider(color = Palette.hairline)
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 12.dp, vertical = 8.dp),
            ) {
                if (fast != null) SpeedSegment(fast.fast) { on ->
                    if (on != fast.fast) onChange(ModelPicker.withOption(shown, selected, fast.optionId, if (on) fast.on else fast.off))
                }
                Spacer(Modifier.weight(1f))
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    for (option in switches) {
                        val (on, off) = ModelPicker.switchValues(option) ?: continue
                        val isOn = ModelPicker.optionChoice(option, shown.modelOptions) == on
                        SwitchTag(option, isOn) { onChange(ModelPicker.withOption(shown, selected, option.id, if (isOn) off else on)) }
                    }
                }
            }
        }
    }
}

@Composable
private fun Empty(modifier: Modifier, title: String, detail: String?) {
    Column(
        modifier.fillMaxWidth().padding(32.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(Icons.Rounded.Terminal, null, tint = Palette.muted, modifier = Modifier.size(22.dp))
        Text(title, style = ui(15f, FontWeight.SemiBold), color = Palette.text)
        if (detail != null) Text(detail, style = ui(13.5f), color = Palette.faint)
    }
}

/** ★ Favorites, a hairline, then one provider mark per agent; the viewed tab wears the amber bar. */
@Composable
private fun Rail(agents: List<AgentInfo>, view: PickerTab, onView: (PickerTab) -> Unit) {
    Column(
        Modifier.width(56.dp).fillMaxHeight().verticalScroll(rememberScrollState()).padding(vertical = 8.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        RailTab("Favorites", view is PickerTab.Favorites, { onView(PickerTab.Favorites) }) {
            Icon(Icons.Rounded.Star, null, tint = Palette.text, modifier = Modifier.size(18.dp))
        }
        Box(Modifier.padding(vertical = 4.dp).width(24.dp).height(1.dp).background(Palette.hairline))
        for (agent in agents) {
            RailTab(agent.name, view == PickerTab.Agent(agent.id), { onView(PickerTab.Agent(agent.id)) }) {
                if (agent.harness == Harness.Other) {
                    Icon(Icons.Rounded.Terminal, null, tint = Palette.text, modifier = Modifier.size(18.dp))
                } else {
                    ProviderMark(agent.harness, 18.dp)
                }
            }
        }
    }
}

@Composable
private fun RailTab(label: String, selected: Boolean, onClick: () -> Unit, content: @Composable () -> Unit) {
    Box(
        Modifier.fillMaxWidth().height(44.dp)
            .drawBehind {
                // The amber accent bar on the rail's edge.
                if (selected) drawRect(Palette.accent, topLeft = Offset(size.width - 3.dp.toPx(), 8.dp.toPx()), size = androidx.compose.ui.geometry.Size(3.dp.toPx(), size.height - 16.dp.toPx()))
            }
            .semantics { contentDescription = label; this.selected = selected }
            .clickable(role = Role.Tab, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(
            Modifier.size(38.dp).clip(RoundedCornerShape(10.dp)).background(if (selected) Palette.selected else Color.Transparent),
            contentAlignment = Alignment.Center,
        ) { content() }
    }
}

@Composable
private fun SearchField(query: String, onChange: (String) -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth().padding(start = 10.dp, end = 10.dp, top = 8.dp, bottom = 4.dp)
            .height(38.dp).background(Palette.input, RoundedCornerShape(10.dp)).padding(horizontal = 10.dp),
    ) {
        Icon(Icons.Rounded.Search, null, tint = Palette.faint, modifier = Modifier.size(16.dp))
        Box(Modifier.weight(1f)) {
            if (query.isEmpty()) Text("Search models…", style = ui(15f), color = Palette.faint)
            BasicTextField(
                query, onChange, singleLine = true, textStyle = ui(15f).copy(color = Palette.text), cursorBrush = SolidColor(Palette.accent),
                modifier = Modifier.fillMaxWidth().semantics { contentDescription = "Search models" },
            )
        }
    }
}

@Composable
private fun ModelRowView(row: ModelRow, checked: Boolean, starred: Boolean, showDescription: Boolean, onPick: () -> Unit, onStar: () -> Unit) {
    val shape = RoundedCornerShape(10.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 46.dp).clip(shape)
            .background(if (checked) Palette.selected else Color.Transparent)
            .then(if (checked) Modifier.border(1.dp, Palette.edge, shape) else Modifier)
            .semantics { this.selected = checked }
            .clickable(role = Role.Button, onClickLabel = "Use ${row.model.label}", onClick = onPick)
            .padding(start = 10.dp),
    ) {
        val harness = Harness.of(row.harness)
        if (harness == Harness.Other) Icon(Icons.Rounded.Terminal, null, tint = Palette.muted, modifier = Modifier.size(15.dp)) else ProviderMark(harness, 15.dp)
        Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.weight(1f, fill = false)) {
                Text(row.model.label, style = ui(15f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (showDescription) row.model.description?.let {
                    Text(it, style = ui(12f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            if (checked) Icon(Icons.Rounded.Check, "Selected", tint = Palette.muted, modifier = Modifier.size(16.dp))
        }
        Box(
            Modifier.size(Metrics.minTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = if (starred) "Unstar" else "Star", onClick = onStar),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                if (starred) Icons.Rounded.Star else Icons.Rounded.StarBorder,
                if (starred) "Starred" else "Not starred",
                tint = if (starred) Palette.needsYou else Palette.faint, modifier = Modifier.size(18.dp),
            )
        }
    }
}

/** "Reasoning" with the model on the right, the ladder as chips (Default marked, a check on the pick), then setting rows. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Side(choice: ModelChoice, model: CatalogModel?, agentLadder: List<String>, onChange: (ModelChoice) -> Unit) {
    val levels = ModelPicker.effortLevels(model, agentLadder, choice)
    val fromOption = levels.isNotEmpty() && ModelPicker.effortFromOption(model, agentLadder)
    val settings = ModelPicker.settingOptions(model, fromOption)
    if (levels.isEmpty() && settings.isEmpty()) return
    Column(Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 6.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(if (levels.isNotEmpty()) "Reasoning" else "Settings", style = ui(13.5f, FontWeight.SemiBold), color = Palette.muted)
            Spacer(Modifier.weight(1f))
            model?.let { Text(it.label, style = ui(13f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        if (levels.isNotEmpty()) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                for (level in levels) {
                    val shape = CircleShape
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                        modifier = Modifier.height(34.dp).clip(shape)
                            .background(if (level.selected) Palette.selected else Color.White.copy(alpha = 0.05f))
                            .border(1.dp, if (level.selected) Palette.accent.copy(alpha = 0.7f) else Palette.hairline, shape)
                            .semantics { selected = level.selected }
                            .clickable(role = Role.RadioButton) { onChange(level.pick(choice)) }
                            .padding(horizontal = 12.dp),
                    ) {
                        if (level.selected) Icon(Icons.Rounded.Check, null, tint = Palette.text, modifier = Modifier.size(14.dp))
                        Text(level.label, style = ui(14f, FontWeight.Medium), color = if (level.selected) Palette.text else Palette.muted)
                        if (level.isDefault) Text("Default", style = ui(11f, FontWeight.Medium), color = Palette.faint)
                    }
                }
            }
        }
        for (option in settings) SettingRow(option, choice, model, onChange)
    }
}

/** "Context window  200K ›": a menu of the option's choices. */
@Composable
private fun SettingRow(option: ModelOption, choice: ModelChoice, model: CatalogModel?, onChange: (ModelChoice) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val current = ModelPicker.optionChoice(option, choice.modelOptions)
    Box {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.fillMaxWidth().heightIn(min = 40.dp).clip(RoundedCornerShape(10.dp))
                .clickable(role = Role.Button, onClickLabel = "${option.label}: ${option.choices.firstOrNull { it.id == current }?.label ?: current}") { open = true }
                .padding(horizontal = 4.dp),
        ) {
            Text(option.label, style = ui(15f), color = Palette.text)
            Spacer(Modifier.weight(1f))
            Text(option.choices.firstOrNull { it.id == current }?.label ?: current, style = ui(15f), color = Palette.muted)
            Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
        }
        HalterioMenu(open, { open = false }) {
            for (c in option.choices) {
                MenuItem(c.label, checked = c.id == current, subtitle = if (c.id == option.defaultChoice) "Default" else null) {
                    open = false
                    onChange(ModelPicker.withOption(choice, model, option.id, c.id))
                }
            }
        }
    }
}

/** `Standard | ⚡ Fast`. */
@Composable
private fun SpeedSegment(fast: Boolean, onSelect: (Boolean) -> Unit) {
    Row(Modifier.background(Palette.canvas, RoundedCornerShape(12.dp)).padding(3.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        for (on in listOf(false, true)) {
            val selected = on == fast
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.height(36.dp).clip(RoundedCornerShape(9.dp))
                    .background(if (selected) Palette.selected else Color.Transparent)
                    .semantics { this.selected = selected }
                    .clickable(role = Role.RadioButton) { onSelect(on) }
                    .padding(horizontal = 14.dp),
            ) {
                if (on) Icon(Icons.Rounded.Bolt, null, tint = if (selected) Palette.accent else Palette.muted, modifier = Modifier.size(15.dp))
                Text(if (on) "Fast" else "Standard", style = ui(14.5f, FontWeight.Medium), color = if (selected) Palette.text else Palette.muted)
            }
        }
    }
}

/** An on/off option as the desktop's mono tag: `ultracode` with a dashed underline off, `<ultracode/>` on an amber wash on. */
@Composable
private fun SwitchTag(option: ModelOption, on: Boolean, onToggle: () -> Unit) {
    val name = option.label.lowercase().replace(Regex("\\s+"), "")
    Box(
        Modifier.heightIn(min = Metrics.minTarget).clip(RoundedCornerShape(8.dp))
            .semantics { contentDescription = "${option.label}, ${if (on) "on" else "off"}" }
            .clickable(role = Role.Switch, onClick = onToggle),
        contentAlignment = Alignment.Center,
    ) {
        if (on) {
            Text(
                "<$name/>", style = uiMono(15f, FontWeight.Medium), color = Palette.accent,
                modifier = Modifier.background(Palette.accent.copy(alpha = 0.14f), RoundedCornerShape(6.dp)).padding(horizontal = 8.dp, vertical = 4.dp),
            )
        } else {
            Text(
                name, style = uiMono(15f, FontWeight.Medium), color = Palette.muted,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp).drawBehind {
                    val y = size.height - 1.dp.toPx()
                    drawLine(
                        Palette.faint, Offset(0f, y), Offset(size.width, y), strokeWidth = 1.dp.toPx(),
                        pathEffect = PathEffect.dashPathEffect(floatArrayOf(3.dp.toPx(), 3.dp.toPx())),
                    )
                },
            )
        }
    }
}
