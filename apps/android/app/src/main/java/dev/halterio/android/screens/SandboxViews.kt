package dev.halterio.android.screens

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.Bedtime
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.Dns
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.PlayCircle
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.StopCircle
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material.icons.rounded.PendingActions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.link.ffi.AgentActivity
import dev.halterio.android.link.ffi.AgentRow
import dev.halterio.android.link.ffi.SandboxDot
import dev.halterio.android.link.ffi.SandboxHeld
import dev.halterio.android.link.ffi.SandboxTab
import dev.halterio.android.link.ffi.cloudBilledText
import dev.halterio.android.link.ffi.sandboxLabel
import dev.halterio.android.link.ffi.sandboxPick
import dev.halterio.android.link.ffi.sandboxSwitcher
import dev.halterio.android.link.ffi.SandboxLine
import dev.halterio.android.link.ffi.SandboxOutcomeKind
import dev.halterio.android.link.ffi.SandboxPortInfo
import dev.halterio.android.link.ffi.SandboxRecord
import dev.halterio.android.link.ffi.SandboxRow
import dev.halterio.android.link.ffi.SandboxRunInfo
import dev.halterio.android.link.ffi.SandboxState
import dev.halterio.android.link.ffi.SandboxTone
import dev.halterio.android.link.ffi.SandboxToolKind
import dev.halterio.android.link.ffi.SandboxWatchItem
import dev.halterio.android.link.ffi.sandboxChangeLabel
import dev.halterio.android.link.ffi.sandboxDurationText
import dev.halterio.android.link.ffi.sandboxHeader
import dev.halterio.android.link.ffi.sandboxHeldText
import dev.halterio.android.link.ffi.sandboxLine
import dev.halterio.android.link.ffi.sandboxHeldView
import dev.halterio.android.link.ffi.sandboxMiddleTruncate
import dev.halterio.android.link.ffi.sandboxOutputEndOffset
import dev.halterio.android.link.ffi.sandboxRunNotes
import dev.halterio.android.link.ffi.sandboxPollMs
import dev.halterio.android.link.ffi.sandboxRunDuration
import dev.halterio.android.link.ffi.sandboxRunFacts
import dev.halterio.android.link.ffi.sandboxRunOutcome
import dev.halterio.android.model.Host
import dev.halterio.android.model.SandboxEdgeAction
import dev.halterio.android.model.SandboxOutputBuffer
import dev.halterio.android.model.SandboxWatch
import dev.halterio.android.model.Scope
import dev.halterio.android.model.ToolLine
import dev.halterio.android.model.accountSandbox
import dev.halterio.android.model.cloudSandboxPicture
import dev.halterio.android.model.deleteSandbox
import dev.halterio.android.model.loadSandbox
import dev.halterio.android.model.loadSandboxSettings
import dev.halterio.android.model.resolveHeldChanges
import dev.halterio.android.model.sandboxHostAsleep
import dev.halterio.android.model.sandboxHostName
import dev.halterio.android.model.sandboxHostReachable
import dev.halterio.android.model.sandboxKey
import dev.halterio.android.model.sandboxRecord
import dev.halterio.android.model.sandboxRun
import dev.halterio.android.model.sandboxRunRows
import dev.halterio.android.model.sandboxScopes
import dev.halterio.android.model.setSandboxesEnabled
import dev.halterio.android.model.signedIn
import dev.halterio.android.model.stopSandbox
import dev.halterio.android.model.stopSandboxRun
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// Cloud sandboxes on the phone (docs/design/cloud-sandboxes.md §10.7), the iOS
// app's screens in Compose: the dock's line, the Sandbox sheet, a run's Output,
// the transcript's sandbox lines, and the Computers tab's agents.

/**
 * What opens the Sandbox sheet: the session, and where to land in it. [sandbox] picks one of the
 * session's sandboxes (its name; null: the first).
 */
data class SandboxSheetRequest(val threadId: String, val runId: String? = null, val held: Boolean = false, val sandbox: String? = null)

/** Opens a session's Sandbox sheet (the transcript's sandbox lines). */
val LocalOpenSandbox = staticCompositionLocalOf<((SandboxSheetRequest) -> Unit)?> { null }

/** Now, ticking every `everyMs` while shown. */
@Composable
private fun rememberNow(everyMs: Long): Long {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(everyMs) {
        while (true) {
            delay(everyMs)
            now = System.currentTimeMillis()
        }
    }
    return now
}

/**
 * One line cut in the middle to the room it has, as iOS's `.truncationMode(.middle)`: a
 * command's start and end both show ("cargo te…test e2e"), and nothing is cut twice.
 */
@Composable
fun MiddleTruncatedText(text: String, style: TextStyle, color: Color, modifier: Modifier = Modifier) {
    val measurer = rememberTextMeasurer()
    val one = remember(text) { sandboxMiddleTruncate(text, UInt.MAX_VALUE) }
    BoxWithConstraints(modifier) {
        val room = constraints.maxWidth
        val shown = remember(one, style, room) {
            fun fits(value: String) = measurer.measure(value, style, maxLines = 1, softWrap = false).size.width <= room
            if (room == Constraints.Infinity || fits(one)) return@remember one
            var low = 1
            var high = one.length - 1
            var best = sandboxMiddleTruncate(one, 5u)
            while (low <= high) {
                val mid = (low + high) / 2
                val cut = sandboxMiddleTruncate(one, mid.toUInt())
                if (fits(cut)) { best = cut; low = mid + 1 } else high = mid - 1
            }
            best
        }
        Text(shown, style = style, color = color, maxLines = 1, softWrap = false, overflow = TextOverflow.Clip)
    }
}

/** The sandbox's mark: the spinner while something happens, a warning on an error, else a server. */
@Composable
fun SandboxGlyph(busy: Boolean, tone: SandboxTone, modifier: Modifier = Modifier) {
    Box(modifier.size(18.dp).clearAndSetSemantics {}, contentAlignment = Alignment.Center) {
        if (busy) {
            // On a faint track, so it reads as a spinner at any frame (a bare arc can be a dot).
            CircularProgressIndicator(color = Palette.running, trackColor = Palette.running.copy(alpha = 0.22f), strokeWidth = 1.6.dp, modifier = Modifier.size(13.dp))
        } else {
            Icon(
                if (tone == SandboxTone.ERROR) Icons.Rounded.Warning else Icons.Rounded.Dns, null,
                tint = if (tone == SandboxTone.ERROR) Palette.danger else Palette.muted, modifier = Modifier.size(15.dp),
            )
        }
    }
}

/** A run's outcome as a short label: a spinner while it runs, "Passed", "Exit 101" in the error colour, "Timed out", "Stopped". */
@Composable
fun SandboxOutcomeLabel(run: SandboxRunInfo, reachable: Boolean = true) {
    val outcome = sandboxRunOutcome(run)
    val spoken = if (outcome.kind == SandboxOutcomeKind.RUNNING && !reachable) "Was running" else outcome.spoken
    Box(Modifier.clearAndSetSemantics { contentDescription = spoken }) {
        when (outcome.kind) {
            SandboxOutcomeKind.RUNNING -> if (reachable) {
                CircularProgressIndicator(color = Palette.running, trackColor = Palette.running.copy(alpha = 0.22f), strokeWidth = 1.6.dp, modifier = Modifier.size(12.dp))
            } else {
                Text("Was running", style = ui(12.5f, FontWeight.Medium), color = Palette.muted)
            }
            SandboxOutcomeKind.PASSED -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                Icon(Icons.Rounded.Check, null, tint = Palette.success, modifier = Modifier.size(13.dp))
                Text(outcome.label, style = ui(12.5f, FontWeight.Medium), color = Palette.success)
            }
            SandboxOutcomeKind.FAILED -> Text(outcome.label, style = ui(12.5f, FontWeight.Medium), color = Palette.danger)
            else -> Text(outcome.label, style = ui(12.5f, FontWeight.Medium), color = Palette.muted)
        }
    }
}

// The dock's line

/**
 * The sandbox's line in a session's dock (§10.3): what it does now, Stop while a run goes, and a line for held
 * changes. With several sandboxes the line counts them ("3 sandboxes · 2 running").
 */
@Composable
fun SandboxDockLine(threadId: String, record: SandboxRecord, open: (SandboxSheetRequest) -> Unit) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    val reachable = workspace.sandboxHostReachable(threadId)
    val full = sandboxLine(record)
    // The host asleep or offline: the line says what it last said, and nothing spins or stops.
    val line = if (reachable) full else full.copy(
        since = null, busy = false, stopRunId = null, message = full.message ?: "as last reported",
        tone = if (full.tone == SandboxTone.RUNNING) SandboxTone.MUTED else full.tone,
    )
    val stopId = line.stopRunId
    val stopping = stopId != null && workspace.sandbox.busy[stopId] != null
    val shape = RoundedCornerShape(16.dp)
    Column(
        Modifier.fillMaxWidth().background(Palette.panel.copy(alpha = 0.92f), shape).border(1.dp, Palette.hairline, shape)
            .padding(start = 12.dp, end = 6.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Row(
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.weight(1f).heightIn(min = Metrics.touchTarget)
                    .clickable(role = Role.Button, onClickLabel = "Open the sandbox") { open(SandboxSheetRequest(threadId)) }
                    .clearAndSetSemantics { contentDescription = spoken(line) },
            ) {
                SandboxGlyph(line.busy, line.tone)
                val now = if (line.since != null) rememberNow(1_000) else 0L
                // The state and command take what room is left (the command cut in its middle);
                // the time and counts after them never get cut.
                Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                    val command = line.command
                    if (command != null) {
                        Text(lineText(line.copy(command = null, message = null)) + AnnotatedString(" · ", SpanStyle(color = Palette.faint)), style = ui(13.5f), maxLines = 1, softWrap = false)
                        MiddleTruncatedText(command, uiMono(12.5f, FontWeight.Medium), Palette.text, Modifier.weight(1f, fill = false))
                    } else {
                        Text(lineText(line), style = ui(13.5f), maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    }
                    val meta = lineMeta(line, now)
                    if (meta.isNotEmpty()) Text(" · $meta", style = ui(13f), color = Palette.muted, maxLines = 1, softWrap = false)
                }
            }
            if (stopId != null) {
                CapsuleButton(
                    if (stopping) "Stopping…" else "Stop run",
                    { scope.launch { workspace.stopSandboxRun(threadId, stopId) } },
                    height = 30.dp, enabled = !stopping,
                    modifier = Modifier.semantics { contentDescription = "Stop the run in the sandbox" },
                )
            }
        }
        line.held?.let { held ->
            Row(
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.fillMaxWidth().heightIn(min = Metrics.touchTarget)
                    .clickable(role = Role.Button) { open(SandboxSheetRequest(threadId, held = true, sandbox = line.heldSandbox)) }
                    .clearAndSetSemantics { contentDescription = "$held. Review" },
            ) {
                Icon(Icons.Rounded.PendingActions, null, tint = Palette.muted, modifier = Modifier.size(16.dp))
                Text(held, style = ui(13f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Text("Review", style = ui(13f, FontWeight.SemiBold), color = Palette.text, modifier = Modifier.padding(end = 8.dp))
            }
        }
        stopId?.let { workspace.sandbox.errors[it] }?.let { Text(it, style = ui(12.5f), color = Palette.danger, modifier = Modifier.padding(bottom = 6.dp)) }
    }
}

private fun lineText(line: SandboxLine) = buildAnnotatedString {
    withStyle(SpanStyle(color = if (line.tone == SandboxTone.ERROR) Palette.danger else Palette.text, fontWeight = FontWeight.Medium)) {
        append(line.lead)
    }
    line.message?.let { withStyle(SpanStyle(color = Palette.muted)) { append(" · $it") } }
}

private fun lineMeta(line: SandboxLine, now: Long): String = buildList {
    if (line.command == null) line.size?.let { add(it) }
    line.since?.let { add(sandboxDurationText(now - it)) }
    line.background?.let { add(it) }
    line.trail?.let { add(it) }
}.joinToString(" · ")

/** What TalkBack says: never the ticking time. */
private fun spoken(line: SandboxLine): String = buildList {
    add(line.command?.let { "Sandbox running $it" } ?: line.lead)
    line.size?.let { add(it) }
    line.background?.let { add(it) }
    line.trail?.let { add(it) }
    line.message?.let { add(it) }
}.joinToString(". ")

// The transcript

/** A `sandbox_run` in the transcript (§10.6): "Sandbox · cargo test" with how it went. Tapping opens its Output. */
@Composable
fun SandboxRunLine(threadId: String, line: ToolLine, run: SandboxRunInfo?) {
    val workspace = LocalApp.current.workspace
    val open = LocalOpenSandbox.current
    val tool = line.sandbox ?: return
    val neverRan = run == null && tool.failed
    val reachable = workspace.sandboxHostReachable(threadId)
    val live = run != null && run.endedAt == null && reachable
    val now = rememberNow(if (live) 1_000 else 60_000)
    Row(
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 32.dp)
            .clickable(enabled = open != null && workspace.sandboxRecord(threadId) != null, role = Role.Button, onClickLabel = "Open its output") {
                open?.invoke(SandboxSheetRequest(threadId, run?.id, sandbox = tool.sandbox))
            },
    ) {
        Icon(
            if (neverRan) Icons.Rounded.Warning else Icons.Rounded.Dns, null,
            tint = if (neverRan) Palette.danger else Palette.faint, modifier = Modifier.size(14.dp),
        )
        // A named sandbox says its name: Sandbox “arm64”.
        Text(sandboxLabel(tool.sandbox), style = ui(13.5f), color = if (neverRan) Palette.danger else Palette.muted, maxLines = 1, softWrap = false)
        MiddleTruncatedText(tool.command ?: tool.detail, uiMono(12.5f), Palette.text, Modifier.weight(1f))
        if (neverRan) {
            Text("Couldn’t run in a sandbox", style = ui(12.5f), color = Palette.danger, maxLines = 1)
        } else if (run != null) {
            Text(sandboxDurationText(sandboxRunDuration(run, now)), style = uiMono(12f), color = Palette.faint)
            SandboxOutcomeLabel(run, reachable)
        }
    }
}

/** Consecutive steps fold together; each `sandbox_run` stands alone between them. */
fun toolGroups(lines: List<ToolLine>): List<List<ToolLine>> {
    val out = mutableListOf<List<ToolLine>>()
    var rail = mutableListOf<ToolLine>()
    for (line in lines) {
        if (line.sandbox?.tool == SandboxToolKind.RUN) {
            if (rail.isNotEmpty()) out += rail
            rail = mutableListOf()
            out += listOf(line)
        } else {
            rail += line
        }
    }
    if (rail.isNotEmpty()) out += rail
    return out
}

/** A transcript row of tool steps, with `sandbox_run` lines drawn on their own. */
@Composable
fun ToolSteps(lines: List<ToolLine>, threadId: String, matches: Map<String, SandboxRunInfo>) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        for (group in toolGroups(lines)) {
            val only = group.singleOrNull()
            if (only?.sandbox?.tool == SandboxToolKind.RUN) {
                Row(Modifier.fillMaxWidth()) {
                    Box(Modifier.padding(start = 2.dp).width(2.dp).height(32.dp).background(Palette.selected))
                    Box(Modifier.padding(start = 12.dp)) { SandboxRunLine(threadId, only, matches[only.sandbox.key]) }
                }
            } else {
                ToolRail(group)
            }
        }
    }
}

// The sheet

/**
 * A session's sandbox (§10.7): what it is and what it costs, Stop and Delete, held changes, public links, and its
 * runs. A session with several has a switcher at the top (the first is "Sandbox", the others by name); the rest is
 * the one picked, and every call carries its name.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SandboxSheet(request: SandboxSheetRequest, onDismiss: () -> Unit) {
    val workspace = LocalApp.current.workspace
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var run by remember(request) { mutableStateOf(request.runId) }
    // A run opened from elsewhere is shown in the sandbox that ran it.
    var selected by remember(request) {
        mutableStateOf(request.sandbox ?: request.runId?.let { workspace.sandboxRun(request.threadId, it)?.second })
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = state,
        containerColor = Palette.panel,
        shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius),
    ) {
        Box(Modifier.fillMaxHeight(0.94f).navigationBarsPadding()) {
            val open = run
            if (open != null) {
                SandboxOutputScreen(request.threadId, open, selected) { run = null }
            } else {
                SandboxSheetContent(request.threadId, selected, { selected = it }, request.held, onDeleted = onDismiss) { run = it }
            }
        }
    }
}

/** The sheet's page: one of the session's sandboxes ([selected]: its name; null: the first). */
@Composable
fun SandboxSheetContent(
    threadId: String, selected: String?, onSelect: (String?) -> Unit, scrollToHeld: Boolean, onDeleted: () -> Unit, openRun: (String) -> Unit,
) {
    val workspace = LocalApp.current.workspace
    val session = workspace.sandboxRecord(threadId)
    val record = session?.let { sandboxPick(it, selected) }
    val name = record?.name
    val key = sandboxKey(threadId, name)
    val list = rememberLazyListState()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(key, record?.updatedAt) { workspace.loadSandbox(threadId, name) }
    // Gently while it shows: every 3 s while something happens, else every 15 s; never in the background.
    LaunchedEffect(key) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                delay(sandboxPollMs(workspace.sandboxRecord(threadId)).toLong())
                workspace.loadSandbox(threadId, name)
            }
        }
    }
    LaunchedEffect(scrollToHeld, record?.heldPatch != null) {
        if (scrollToHeld && record?.heldPatch != null) list.animateScrollToItem(1)
    }
    LazyColumn(state = list, contentPadding = PaddingValues(bottom = 30.dp), modifier = Modifier.fillMaxWidth()) {
        item(key = "head") {
            Column {
                Text(
                    "Sandbox", style = ui(17f, FontWeight.SemiBold), color = Palette.text,
                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, bottom = 4.dp).semantics { heading() },
                )
                if (session != null) {
                    SandboxSwitcher(sandboxSwitcher(session), name) { picked -> if (picked != name) onSelect(picked) }
                }
                if (record != null) {
                    SandboxHead(threadId, record, onDeleted)
                } else if (workspace.sandbox.details[key]?.loading == true) {
                    Box(Modifier.fillMaxWidth().padding(top = 60.dp), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(22.dp))
                    }
                } else {
                    Column(Modifier.fillMaxWidth().padding(top = 40.dp, start = 24.dp, end = 24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Icon(Icons.Rounded.Dns, null, tint = Palette.muted, modifier = Modifier.size(36.dp))
                        Text("This session has no sandbox", style = ui(17f, FontWeight.SemiBold), color = Palette.text, modifier = Modifier.padding(top = 10.dp))
                        Text("One is made the first time its agent runs something in a sandbox.", style = ui(14f), color = Palette.muted)
                    }
                }
            }
        }
        if (record == null) return@LazyColumn
        record.heldPatch?.let { held -> item(key = "held") { HeldSection(threadId, held, name) } }
        if (record.ports.isNotEmpty()) item(key = "links") { LinksSection(record.ports) }
        item(key = "runs") { RunsSection(threadId, record, openRun) }
    }
}

@Composable
private fun SandboxHead(threadId: String, record: SandboxRecord, onDeleted: () -> Unit) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    // The sandbox shown (its name; null: the session's first), and where its state is kept.
    val sandbox = record.name
    val key = sandboxKey(threadId, sandbox)
    val header = sandboxHeader(record, workspace.sandbox.details[key]?.runs?.hoursUsed)
    val reachable = workspace.sandboxHostReachable(threadId)
    val busy = workspace.sandbox.busy[key]
    val name = workspace.sandboxHostName(threadId)
    // Through the host, or the edge while the host sleeps.
    val canAct = if (reachable) Scope.Drive in workspace.sandboxScopes(threadId) else workspace.signedIn && record.sandboxId != null
    var confirmDelete by remember { mutableStateOf(false) }
    Column(
        verticalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.padding(horizontal = 12.dp).padding(top = 10.dp).fillMaxWidth()
            .background(Palette.canvas, RoundedCornerShape(18.dp)).padding(16.dp),
    ) {
        Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Box(Modifier.size(36.dp).background(Color.White.copy(alpha = 0.07f), RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
                SandboxGlyph(header.busy && reachable, if (record.state == SandboxState.ERROR) SandboxTone.ERROR else SandboxTone.MUTED)
            }
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(
                    buildAnnotatedString {
                        withStyle(ui(17f, FontWeight.SemiBold).toSpanStyle().copy(color = Palette.text)) { append(header.state) }
                        header.size?.let { withStyle(ui(15f).toSpanStyle().copy(color = Palette.muted)) { append(" · $it") } }
                    },
                    modifier = Modifier.semantics { heading() },
                )
                header.awake?.let { Text(it, style = ui(13.5f), color = Palette.muted) }
            }
        }
        header.message?.let { Text(it, style = ui(13.5f), color = if (record.state == SandboxState.ERROR) Palette.danger else Palette.muted) }
        if (!reachable) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Rounded.Bedtime, null, tint = Palette.muted, modifier = Modifier.size(16.dp).padding(top = 2.dp))
                Text(
                    if (workspace.sandboxHostAsleep(threadId)) "$name is asleep. This is how its sandbox last reported."
                    else "$name is offline. This is how its sandbox last reported.",
                    style = ui(13.5f), color = Palette.muted,
                )
            }
        }
        Text("A separate machine this session’s agent uses to build and test. It stops by itself when idle.", style = ui(13.5f), color = Palette.faint)
        // A deleted sandbox has nothing to stop or delete; its runs stay readable below.
        if (header.canStop || header.canDelete) Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
            if (header.canStop) {
                CapsuleButton(
                    if (busy == "Stopping…") "Stopping…" else "Stop sandbox",
                    { scope.launch { workspace.stopSandbox(threadId, sandbox) } }, height = 40.dp, enabled = busy == null && canAct,
                )
            }
            if (header.canDelete) Box(
                Modifier.heightIn(min = Metrics.touchTarget).clip(CircleShape)
                    .clickable(enabled = busy == null && canAct, role = Role.Button) { confirmDelete = true }.padding(horizontal = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    if (busy == "Deleting…") "Deleting…" else "Delete sandbox…", style = ui(15f, FontWeight.SemiBold),
                    color = Palette.danger.copy(alpha = if (busy == null && canAct) 1f else 0.4f),
                )
            }
        }
        if (!canAct && (header.canStop || header.canDelete)) {
            Text(
                if (reachable) "Stopping it needs Drive access on $name. Allow it there in Settings → Remote access."
                else "Sign in to Halterio on this phone to stop it while $name is away.",
                style = ui(12.5f), color = Palette.faint,
            )
        }
        workspace.sandbox.errors[key]?.let { Text(it, style = ui(12.5f), color = Palette.danger) }
    }
    if (confirmDelete) {
        AlertDialog(
            onDismissRequest = { confirmDelete = false },
            title = { Text("Delete this sandbox?", style = ui(18f, FontWeight.SemiBold)) },
            text = { Text("Its build caches are lost. The session’s files aren’t affected.", style = ui(14f)) },
            confirmButton = {
                TextButton({
                    confirmDelete = false
                    scope.launch {
                        workspace.deleteSandbox(threadId, sandbox)
                        // One of several goes: the sheet stays for the others.
                        val more = workspace.sandboxRecord(threadId)?.others?.isNotEmpty() == true
                        if (workspace.sandbox.errors[key] == null && !more) onDeleted()
                    }
                }) { Text("Delete sandbox", color = Palette.danger, style = ui(15f, FontWeight.SemiBold)) }
            },
            dismissButton = { TextButton({ confirmDelete = false }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
            containerColor = Palette.panel,
        )
    }
}

@Composable
private fun HeldSection(threadId: String, held: SandboxHeld, sandbox: String?) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    val busy = workspace.sandbox.busy[sandboxKey(threadId, sandbox)]
    val reachable = workspace.sandboxHostReachable(threadId)
    val canResolve = Scope.Workspace in workspace.sandboxScopes(threadId) && reachable
    val name = workspace.sandboxHostName(threadId)
    // Why they were held, and whether Apply can work (not when held for safety).
    val view = sandboxHeldView(held, workspace.sandboxRunRows(threadId, sandbox))
    var confirmDrop by remember { mutableStateOf(false) }
    Column {
        GroupLabel(view.title)
        Column(Modifier.padding(horizontal = 12.dp).fillMaxWidth().background(Palette.canvas, RoundedCornerShape(14.dp))) {
            Text(
                view.reason, style = ui(13.5f), color = if (view.canApply) Palette.muted else Palette.danger,
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            )
            for (file in held.files) {
                Box(Modifier.padding(start = 14.dp).fillMaxWidth().height(1.dp).background(Palette.hairline))
                Row(
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(horizontal = 14.dp)
                        .semantics(mergeDescendants = true) {},
                ) {
                    Text(file.path, style = uiMono(12.5f), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                    Text(sandboxChangeLabel(file.change), style = ui(12.5f), color = Palette.faint)
                }
            }
            Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
            if (canResolve) {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.padding(12.dp)) {
                    if (view.canApply) CapsuleButton(
                        if (busy == "Applying…") "Applying…" else "Apply", { scope.launch { workspace.resolveHeldChanges(threadId, true, sandbox) } },
                        Modifier.weight(1f), kind = ButtonKind.Primary, height = 40.dp, expand = true, enabled = busy == null,
                    )
                    CapsuleButton(
                        if (busy == "Dropping…") "Dropping…" else "Drop", { confirmDrop = true },
                        Modifier.weight(1f), height = 40.dp, expand = true, enabled = busy == null,
                    )
                }
            } else {
                Text(
                    when {
                        !reachable -> if (view.canApply) "$name is away. Apply or drop them once it’s back." else "$name is away. Drop them once it’s back."
                        view.canApply -> "Applying them needs Workspace access on $name. Allow it there in Settings → Remote access."
                        else -> "Dropping them needs Workspace access on $name. Allow it there in Settings → Remote access."
                    },
                    style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(14.dp),
                )
            }
        }
    }
    if (confirmDrop) {
        AlertDialog(
            onDismissRequest = { confirmDrop = false },
            title = { Text("Drop these changes?", style = ui(18f, FontWeight.SemiBold)) },
            text = { Text("The sandbox’s changes to these files are thrown away. The session’s own files stay as they are.", style = ui(14f)) },
            confirmButton = {
                TextButton({
                    confirmDrop = false
                    scope.launch { workspace.resolveHeldChanges(threadId, false, sandbox) }
                }) { Text("Drop changes", color = Palette.danger, style = ui(15f, FontWeight.SemiBold)) }
            },
            dismissButton = { TextButton({ confirmDrop = false }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
            containerColor = Palette.panel,
        )
    }
}

@Composable
private fun LinksSection(ports: List<SandboxPortInfo>) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf<Int?>(null) }
    Column {
        GroupLabel("Public links")
        Column(Modifier.padding(horizontal = 12.dp).fillMaxWidth().background(Palette.canvas, RoundedCornerShape(14.dp))) {
            ports.forEachIndexed { index, port ->
                if (index > 0) Box(Modifier.padding(start = 14.dp).fillMaxWidth().height(1.dp).background(Palette.hairline))
                Row(
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(start = 14.dp, end = 4.dp),
                ) {
                    Column(Modifier.weight(1f)) {
                        Text("Port ${port.port}", style = ui(15f, FontWeight.Medium), color = Palette.text)
                        MiddleTruncatedText(port.url, uiMono(12f), Palette.muted)
                    }
                    CapsuleButton("Open", {
                        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(port.url)))
                    }, height = 30.dp, modifier = Modifier.semantics { contentDescription = "Open port ${port.port} in the browser" })
                    Box(
                        Modifier.size(Metrics.touchTarget).clip(CircleShape).clickable(role = Role.Button) {
                            copy(context, port.url)
                            copied = port.port.toInt()
                        }.semantics { contentDescription = if (copied == port.port.toInt()) "Link copied" else "Copy the link to port ${port.port}" },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(if (copied == port.port.toInt()) Icons.Rounded.Check else Icons.Rounded.ContentCopy, null, tint = Palette.text, modifier = Modifier.size(17.dp))
                    }
                }
            }
        }
        Text(
            "Anyone with a link can open it while the sandbox is awake.", style = ui(12.5f), color = Palette.faint,
            modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
        )
    }
}

@Composable
private fun RunsSection(threadId: String, record: SandboxRecord, openRun: (String) -> Unit) {
    val workspace = LocalApp.current.workspace
    val key = sandboxKey(threadId, record.name)
    val rows = workspace.sandboxRunRows(threadId, record.name)
    val reachable = workspace.sandboxHostReachable(threadId)
    val now = rememberNow(if (rows.any { it.endedAt == null } && reachable) 1_000 else 60_000)
    Column {
        GroupLabel("Runs")
        if (rows.isEmpty()) {
            Text(
                if (workspace.sandbox.details[key]?.loading == true) "Loading runs…" else "Nothing has run here yet.",
                style = ui(14f), color = Palette.muted, modifier = Modifier.padding(horizontal = 22.dp),
            )
        } else {
            Column(Modifier.padding(horizontal = 12.dp).fillMaxWidth().background(Palette.canvas, RoundedCornerShape(14.dp))) {
                rows.forEachIndexed { index, run ->
                    if (index > 0) Box(Modifier.padding(start = 14.dp).fillMaxWidth().height(1.dp).background(Palette.hairline))
                    Row(
                        verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).clickable(role = Role.Button, onClickLabel = "Open its output") { openRun(run.id) }
                            .padding(horizontal = 14.dp, vertical = 12.dp),
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                            Text(run.command, style = uiMono(13f, FontWeight.Medium), color = Palette.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                                SandboxOutcomeLabel(run, reachable)
                                Text(sandboxRunFacts(run, record.cores, now).joinToString(" · "), style = ui(12.5f), color = Palette.muted, maxLines = 2)
                            }
                        }
                        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp).padding(top = 2.dp))
                    }
                }
            }
        }
        workspace.sandbox.details[key]?.error?.let {
            Text(it, style = ui(12.5f), color = Palette.danger, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp))
        }
    }
}

// A run's output

/**
 * A run's output (§10.4): from the host's mirror, read from the end, earlier pages on
 * request; a live run follows `WatchCloudSandboxRun` and stays at the end until the
 * person scrolls up.
 */
@Composable
fun SandboxOutputScreen(threadId: String, runId: String, sandbox: String? = null, onBack: () -> Unit) {
    val workspace = LocalApp.current.workspace
    val backend = workspace.backend?.sandboxes
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var buffer by remember(runId) { mutableStateOf(SandboxOutputBuffer()) }
    var version by remember(runId) { mutableStateOf(0) }
    var loading by remember(runId) { mutableStateOf(true) }
    var loadingEarlier by remember(runId) { mutableStateOf(false) }
    var error by remember(runId) { mutableStateOf<String?>(null) }
    var ended by remember(runId) { mutableStateOf<SandboxRunInfo?>(null) }
    var copied by remember(runId) { mutableStateOf(false) }
    val list = rememberLazyListState()
    // Whichever of the session's sandboxes ran it ([sandbox]: the sheet's, as far as known).
    val found = workspace.sandboxRun(threadId, runId)
    val owner = found?.second ?: sandbox
    val run = ended ?: found?.first
    val live = run?.endedAt == null
    val reachable = workspace.sandboxHostReachable(threadId)
    val now = rememberNow(if (live && reachable) 1_000 else 60_000)
    // Following the end: true until the person scrolls up.
    var following by remember(runId) { mutableStateOf(true) }
    LaunchedEffect(list) {
        snapshotFlow { list.layoutInfo.let { info -> (info.visibleItemsInfo.lastOrNull()?.index ?: 0) >= info.totalItemsCount - 2 } }
            .collect { following = it }
    }
    LaunchedEffect(version) { if (following && list.layoutInfo.totalItemsCount > 0) list.scrollToItem(list.layoutInfo.totalItemsCount - 1) }
    // Opened straight on a run (a transcript line): the host's whole runs carry its detail
    // (the files it made executable, what it left running), the record's summaries don't.
    LaunchedEffect(threadId) { if (workspace.sandbox.details[sandboxKey(threadId, owner)]?.runs == null) workspace.loadSandbox(threadId, owner) }

    DisposableEffect(runId) {
        var watch: SandboxWatch? = null
        var gone = false
        // Follows the run from `from`; a dropped link resumes from where the host said
        // the next output starts, a few times, before it says it lost the output.
        fun follow(from: ULong, tries: Int) {
            if (backend == null || gone) return
            watch = backend.watchSandboxRun(threadId, runId, from, workspace, { item ->
                when (item) {
                    is SandboxWatchItem.Output -> { buffer.append(item.offset, item.data, item.nextOffset); version++ }
                    is SandboxWatchItem.End -> {
                        ended = item.run
                        scope.launch { workspace.loadSandbox(threadId, owner) }
                    }
                }
            }) { message ->
                if (gone || ended != null) return@watchSandboxRun
                if (tries < 3 && workspace.sandboxHostReachable(threadId)) {
                    scope.launch {
                        delay(1_000L shl tries)
                        follow(buffer.end, tries + 1)
                    }
                } else if (message != null) {
                    error = "Lost the run’s output. $message"
                }
            }
        }
        val job = scope.launch {
            if (backend == null) return@launch
            try {
                // The end in one read; an older host ignores fromEnd and answers from 0.
                val page = SandboxOutputBuffer.PAGE
                var first = backend.sandboxOutput(threadId, runId, 0uL, page, workspace, fromEnd = true)
                sandboxOutputEndOffset(first, page)?.let { first = backend.sandboxOutput(threadId, runId, it, page, workspace) }
                buffer = SandboxOutputBuffer(first.offset).also { it.append(first.offset, first.data, first.nextOffset) }
                version++
                loading = false
                if (first.live) follow(buffer.end, 0)
            } catch (cancelled: kotlinx.coroutines.CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                loading = false
                error = if (workspace.sandboxHostReachable(threadId)) "Couldn’t load the run’s output. ${failure.message ?: ""}".trim()
                else "${workspace.sandboxHostName(threadId)} is away, and the output lives there. Try again once it’s back."
            }
        }
        onDispose {
            gone = true
            job.cancel()
            watch?.cancel()
        }
    }

    Column(Modifier.fillMaxWidth()) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().padding(horizontal = 6.dp)) {
            Box(
                Modifier.size(Metrics.touchTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = "Back to the sandbox", onClick = onBack),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back", tint = Palette.text) }
            Text("Output", style = ui(17f, FontWeight.SemiBold), color = Palette.text, modifier = Modifier.weight(1f).semantics { heading() })
            if (live && reachable && Scope.Drive in workspace.sandboxScopes(threadId)) {
                val stopping = workspace.sandbox.busy[runId]
                CapsuleButton(stopping ?: "Stop run", { scope.launch { workspace.stopSandboxRun(threadId, runId) } }, height = 30.dp, enabled = stopping == null,
                    modifier = Modifier.semantics { contentDescription = "Stop the run" })
            }
            Box(
                Modifier.size(Metrics.touchTarget).clip(CircleShape).clickable(role = Role.Button) { copy(context, buffer.text); copied = true }
                    .semantics { contentDescription = if (copied) "Output copied" else "Copy the output" },
                contentAlignment = Alignment.Center,
            ) { Icon(if (copied) Icons.Rounded.Check else Icons.Rounded.ContentCopy, null, tint = Palette.text, modifier = Modifier.size(18.dp)) }
            Box(
                Modifier.size(Metrics.touchTarget).clip(CircleShape).clickable(role = Role.Button) {
                    context.startActivity(Intent.createChooser(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, buffer.text), null))
                }.semantics { contentDescription = "Share the output" },
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Rounded.Share, null, tint = Palette.text, modifier = Modifier.size(18.dp)) }
        }
        if (run != null) {
            Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                SelectionContainer { Text(run.command, style = uiMono(13f, FontWeight.Medium), color = Palette.text, maxLines = 3, overflow = TextOverflow.Ellipsis) }
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    SandboxOutcomeLabel(run, reachable)
                    Text(sandboxRunFacts(run, null, now).joinToString(" · "), style = ui(12.5f), color = Palette.muted, maxLines = 1)
                }
                for (note in sandboxRunNotes(run)) Text(note, style = ui(12.5f), color = Palette.muted)
            }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
        @Suppress("UNUSED_EXPRESSION") version
        SelectionContainer {
            LazyColumn(
                state = list,
                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 10.dp),
                modifier = Modifier.fillMaxWidth().weight(1f).background(Palette.codeBlock),
            ) {
                if (buffer.hasEarlier) item(key = "earlier") {
                    Box(
                        Modifier.fillMaxWidth().heightIn(min = Metrics.touchTarget).clickable(enabled = !loadingEarlier, role = Role.Button) {
                            loadingEarlier = true
                            following = false
                            scope.launch {
                                val page = SandboxOutputBuffer.PAGE
                                val from = if (buffer.start > page) buffer.start - page else 0uL
                                try {
                                    backend?.sandboxOutput(threadId, runId, from, buffer.start - from, workspace)?.let { buffer.prepend(it.offset, it.data) }
                                    version++
                                } catch (failure: Exception) {
                                    error = "Couldn’t load the earlier output. ${failure.message ?: ""}".trim()
                                }
                                loadingEarlier = false
                            }
                        },
                        contentAlignment = Alignment.Center,
                    ) { Text(if (loadingEarlier) "Loading earlier output…" else "Load earlier output", style = ui(13.5f, FontWeight.SemiBold), color = Palette.text) }
                }
                if (buffer.dropped > 0) item(key = "dropped") {
                    Text("Earlier lines were let go to keep this light.", style = ui(12f), color = Palette.faint, modifier = Modifier.padding(vertical = 6.dp))
                }
                itemsIndexed(buffer.lines, key = { index, _ -> "l${buffer.dropped + index}" }) { _, line -> OutputLine(line) }
                if (buffer.tail.isNotEmpty()) item(key = "tail") { OutputLine(buffer.tail) }
                if (loading) item(key = "loading") {
                    Box(Modifier.fillMaxWidth().padding(top = 30.dp), contentAlignment = Alignment.Center) {
                        CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(22.dp))
                    }
                } else if (buffer.isEmpty && error == null) item(key = "empty") {
                    Text(if (live) "No output yet." else "No output.", style = ui(14f), color = Palette.muted, modifier = Modifier.padding(top = 20.dp))
                }
                error?.let { item(key = "error") { Text(it, style = ui(13f), color = Palette.danger, modifier = Modifier.padding(top = 12.dp)) } }
            }
        }
    }
}

/** One line of output: monospaced, wrapped like the Changes sheet's code. */
@Composable
private fun OutputLine(text: String) {
    Text(text.ifEmpty { " " }, style = uiMono(11.5f), color = Palette.text, modifier = Modifier.fillMaxWidth().padding(vertical = 1.dp))
}

/** The session's sandboxes, one compact button each with its state dot: the first is "Sandbox", the others by name. Shown with more than one. */
@Composable
fun SandboxSwitcher(tabs: List<SandboxTab>, selected: String?, pick: (String?) -> Unit) {
    if (tabs.size < 2) return
    Row(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 12.dp).padding(top = 4.dp, bottom = 2.dp),
    ) {
        for (tab in tabs) {
            val on = tab.name == selected
            Box(Modifier.heightIn(min = Metrics.touchTarget), contentAlignment = Alignment.Center) {
                Row(
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp),
                    modifier = Modifier.height(32.dp).clip(CircleShape)
                        .background(if (on) Palette.selected else Color.Transparent)
                        .border(1.dp, if (on) Color.Transparent else Palette.hairline, CircleShape)
                        .clickable(role = Role.Tab) { pick(tab.name) }
                        .padding(horizontal = 12.dp)
                        .clearAndSetSemantics { contentDescription = tab.spoken; this.selected = on },
                ) {
                    Box(
                        Modifier.size(7.dp).background(
                            when (tab.dot) {
                                SandboxDot.WORKING -> Palette.running
                                SandboxDot.READY -> Palette.success
                                SandboxDot.FAILED -> Palette.danger
                                SandboxDot.QUIET -> Palette.faint
                            },
                            CircleShape,
                        ),
                    )
                    Text(
                        tab.label, style = ui(13.5f, if (on) FontWeight.SemiBold else FontWeight.Medium),
                        color = if (on) Palette.text else Palette.muted, maxLines = 1, softWrap = false,
                    )
                }
            }
        }
    }
}

// The Computers tab

/** A computer's agents: working, waiting on the person, or with a sandbox, newest activity first; and its sandbox switch. */
@Composable
fun ComputerAgentsGroup(host: Host) {
    val app = LocalApp.current
    val workspace = app.workspace
    var sheet by remember { mutableStateOf<SandboxSheetRequest?>(null) }
    val now = rememberNow(30_000)
    val agents = workspace.cloudSandboxPicture(java.time.Instant.ofEpochMilli(now)).computers.firstOrNull { it.deviceId == host.id }?.agents.orEmpty()
    // "Agents" is the sign-ins group below; this one is what they do.
    GroupLabel("Agents at work")
    if (agents.isEmpty()) {
        Text(
            "No agents running here.", style = ui(14f), color = Palette.muted,
            modifier = Modifier.padding(horizontal = 16.dp).fillMaxWidth().background(Palette.panel, RoundedCornerShape(14.dp)).padding(16.dp),
        )
    } else {
        Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth().background(Palette.panel, RoundedCornerShape(14.dp))) {
            agents.forEachIndexed { index, agent ->
                if (index > 0) Box(Modifier.padding(start = 14.dp).fillMaxWidth().height(1.dp).background(Palette.hairline))
                AgentRowView(agent, open = { app.push(AppModel.Route.Thread(agent.sessionId)) }, stop = { workspace.stop(agent.sessionId) }) { name ->
                    sheet = SandboxSheetRequest(agent.sessionId, sandbox = name)
                }
            }
        }
    }
    SandboxSwitchGroup(host)
    sheet?.let { SandboxSheet(it) { sheet = null } }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun AgentRowView(agent: AgentRow, open: () -> Unit, stop: () -> Unit, openSandbox: (String?) -> Unit) {
    // A working agent's own Stop, "Stop agent", beside its sandbox's "Stop sandbox".
    var menu by remember { mutableStateOf(false) }
    val working = agent.activity == AgentActivity.WORKING
    Column {
        Box {
            HalterioMenu(menu, { menu = false }) {
                MenuItem("Stop agent", Icons.Rounded.StopCircle) { menu = false; stop() }
            }
        }
        Row(
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp)
                .combinedClickable(
                    role = Role.Button, onClickLabel = "Open the session", onClick = open,
                    onLongClickLabel = if (working) "Stop agent" else null, onLongClick = if (working) ({ menu = true }) else null,
                )
                .padding(horizontal = 14.dp).semantics(mergeDescendants = true) {
                    if (working) customActions = listOf(CustomAccessibilityAction("Stop agent") { stop(); true })
                },
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                Text(agent.title, style = ui(15.5f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(
                    buildAnnotatedString {
                        withStyle(SpanStyle(color = Palette.muted)) { append(agent.agent) }
                        withStyle(SpanStyle(color = Palette.faint)) { append(" · ") }
                        withStyle(SpanStyle(color = when (agent.activity) {
                            AgentActivity.WORKING -> Palette.running
                            AgentActivity.WAITING_ON_YOU -> Palette.needsYou
                            AgentActivity.ERRORED -> Palette.danger
                            AgentActivity.DONE -> Palette.muted
                        })) { append(agent.status) }
                    },
                    style = ui(12.5f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
        }
        // Its sandboxes: the first, then the ones it added by name.
        for (row in listOfNotNull(agent.sandbox) + agent.more) {
            Box(Modifier.padding(start = 14.dp, end = 6.dp, bottom = 8.dp)) { SandboxRowView(row, { openSandbox(row.name) }) }
        }
    }
}

/** A sandbox: state and what it runs, size and time awake; Stop or Start and Delete through the edge, which work while its host sleeps. */
@Composable
fun SandboxRowView(row: SandboxRow, open: (() -> Unit)?, showsTitle: Boolean = false) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    val busy = row.id?.let { workspace.sandbox.busy[it] }
    var menu by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    val facts = buildList {
        if (showsTitle) row.hostName?.let { add("on $it") }
        row.size?.let { add(it) }
        row.awake?.let { add(it) }
    }.joinToString(" · ")
    val spoken = buildList {
        add(if (showsTitle) row.title else sandboxLabel(row.name))
        add(row.state)
        row.running?.let { add("running $it") }
        add(facts)
        row.error?.let { add(it) }
    }.joinToString(". ")
    Row(
        verticalAlignment = Alignment.Top,
        modifier = Modifier.fillMaxWidth().background(Palette.canvas.copy(alpha = 0.7f), RoundedCornerShape(12.dp)).padding(start = 10.dp),
    ) {
        Row(
            verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.weight(1f).clickable(enabled = open != null, role = Role.Button, onClickLabel = "Open the sandbox") { open?.invoke() }
                .padding(vertical = 10.dp).clearAndSetSemantics { contentDescription = spoken },
        ) {
            SandboxGlyph(row.busy || busy != null, row.tone, Modifier.padding(top = 2.dp))
            Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                if (showsTitle) Text(row.title, style = ui(15f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        buildAnnotatedString {
                            // A named sandbox says its name first: "arm64 · Stopped".
                            val name = row.name
                            if (!showsTitle && name != null) {
                                withStyle(SpanStyle(color = Palette.text, fontWeight = FontWeight.SemiBold)) { append(name) }
                                withStyle(SpanStyle(color = Palette.faint)) { append(" · ") }
                            }
                            withStyle(SpanStyle(color = when (row.tone) {
                                SandboxTone.ERROR -> Palette.danger
                                SandboxTone.RUNNING -> Palette.running
                                SandboxTone.MUTED -> Palette.text
                            }, fontWeight = FontWeight.Medium)) { append(busy ?: row.state) }
                            if (row.running != null) withStyle(SpanStyle(color = Palette.faint)) { append(" · ") }
                        },
                        style = ui(13.5f), maxLines = 1, softWrap = false,
                    )
                    // The command cut in its middle to the room left.
                    row.running?.let { MiddleTruncatedText(it, uiMono(12.5f), Palette.text, Modifier.weight(1f, fill = false)) }
                }
                Text(facts, style = ui(12.5f), color = Palette.muted, maxLines = 2)
                (row.error ?: row.id?.let { workspace.sandbox.errors[it] })?.let { Text(it, style = ui(12.5f), color = Palette.danger) }
            }
        }
        val id = row.id
        if (id != null && (row.canStart || row.canStop || row.canDelete)) {
            Box {
                Box(
                    Modifier.size(Metrics.touchTarget).clip(CircleShape).clickable(enabled = busy == null, role = Role.Button, onClickLabel = "Sandbox actions") { menu = true },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Rounded.MoreHoriz, "Sandbox actions", tint = Palette.text, modifier = Modifier.size(18.dp)) }
                HalterioMenu(menu, { menu = false }) {
                    if (row.canStop) MenuItem("Stop sandbox", Icons.Rounded.StopCircle) { menu = false; scope.launch { workspace.accountSandbox(SandboxEdgeAction.Stop, id) } }
                    if (row.canStart) MenuItem("Start sandbox", Icons.Rounded.PlayCircle) { menu = false; scope.launch { workspace.accountSandbox(SandboxEdgeAction.Start, id) } }
                    if (row.canDelete) MenuItem("Delete sandbox…", Icons.Rounded.Delete, destructive = true) { menu = false; confirmDelete = true }
                }
            }
            if (confirmDelete) {
                AlertDialog(
                    onDismissRequest = { confirmDelete = false },
                    title = { Text("Delete this sandbox?", style = ui(18f, FontWeight.SemiBold)) },
                    text = { Text("Its build caches are lost. The session’s files aren’t affected.", style = ui(14f)) },
                    confirmButton = {
                        TextButton({
                            confirmDelete = false
                            scope.launch { workspace.accountSandbox(SandboxEdgeAction.Delete, id) }
                        }) { Text("Delete sandbox", color = Palette.danger, style = ui(15f, FontWeight.SemiBold)) }
                    },
                    dismissButton = { TextButton({ confirmDelete = false }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
                    containerColor = Palette.panel,
                )
            }
        }
    }
}

/** "Agents on this computer can use sandboxes": that computer's own switch. Changing it needs the `admin` scope there. */
@Composable
private fun SandboxSwitchGroup(host: Host) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    val settings = workspace.sandbox.settings[host.id]
    val canChange = Scope.Admin in host.scopes && host.link.isOnline
    LaunchedEffect(host.id, host.link.isOnline) { if (host.link.isOnline && settings == null) workspace.loadSandboxSettings(host.id) }
    if (settings == null) return
    Spacer(Modifier.height(10.dp))
    SettingsGroup(rows = listOf {
        SettingsRow {
            Column(Modifier.weight(1f)) {
                Text("Agents on this computer can use sandboxes", style = ui(15f, FontWeight.Medium), color = Palette.text)
                Text(cloudBilledText(), style = ui(12.5f), color = Palette.faint)
            }
            if (canChange) {
                Switch(
                    checked = settings.enabled,
                    onCheckedChange = { value -> scope.launch { workspace.setSandboxesEnabled(value, host.id) } },
                    colors = SwitchDefaults.colors(checkedTrackColor = Palette.accent, checkedThumbColor = Palette.onAccent),
                    modifier = Modifier.semantics { contentDescription = "Agents on this computer can use sandboxes" },
                )
            } else {
                Text(if (settings.enabled) "On" else "Off", style = ui(15f), color = Palette.muted)
            }
        }
    })
    val error = workspace.sandbox.errors[host.id]
    val note = when {
        error != null -> error
        canChange -> null
        !host.link.isOnline -> "Reconnect to ${host.name} to check this setting."
        host.isCloudComputer -> "Change this in Settings → Cloud on your computer."
        else -> "Change this on ${host.name} in Settings → Cloud. To change it from this phone, allow Admin in Settings → Remote access."
    }
    note?.let {
        Text(it, style = ui(12.5f), color = if (error != null) Palette.danger else Palette.faint, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp))
    }
}

/** The sandboxes the edge lists whose session the phone can't open: they may still run. */
@Composable
fun OtherSandboxesSection(others: List<SandboxRow>) {
    if (others.isEmpty()) return
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Other sandboxes", style = ui(13f, FontWeight.Medium), color = Palette.muted, modifier = Modifier.padding(start = 6.dp, end = 6.dp, top = 14.dp))
        for (row in others) SandboxRowView(row, open = null, showsTitle = true)
        Text(
            "Their sessions are on computers this device can’t see. ${cloudBilledText()}",
            style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(horizontal = 6.dp),
        )
    }
}
