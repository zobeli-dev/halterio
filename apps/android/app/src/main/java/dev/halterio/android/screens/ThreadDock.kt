package dev.halterio.android.screens

import dev.halterio.android.model.sandboxRecord
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.LiveHelp
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.GppMaybe
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Chevron
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuDivider
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.MenuSection
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.hitArea
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ProviderMark
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.CatalogModel
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.CloudAction
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.Harness
import dev.halterio.android.model.Host
import dev.halterio.android.model.LinkState
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.accountCloudComputer
import dev.halterio.android.model.accountComputer
import dev.halterio.android.model.capitalizedFirst
import dev.halterio.android.model.cloudComputer
import dev.halterio.android.voice.DictationButton
import dev.halterio.android.voice.DictationFold
import dev.halterio.android.voice.DictationHoldLayer
import dev.halterio.android.voice.DictationNotice
import dev.halterio.android.voice.hiddenWhileDictating
import dev.halterio.android.voice.live.DictationDelivery
import dev.halterio.android.voice.rememberDictation
import kotlinx.coroutines.launch
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import dev.halterio.android.model.SlashPlace

/**
 * What sits under the transcript: a pending request, queued follow-ups, then
 * the composer, or an offline notice in its place.
 */
@Composable
fun ThreadDock(thread: ThreadSummary, host: Host?, draft: String, onDraft: (String) -> Unit) {
    val workspace = LocalApp.current.workspace
    Column(
        verticalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth()
            .background(Brush.verticalGradient(0f to Palette.canvas.copy(alpha = 0f), 0.22f to Palette.canvas))
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        // Measure the composer before allocating the remaining keyboard viewport
        // to the request. Short requests keep just their natural height.
        thread.pending?.let { request ->
            key(thread.id, request.id) {
                RequestCard(thread.id, request, host?.link?.isOnline == true, Modifier.weight(1f, fill = false))
            }
        }
        workspace.queued[thread.id]?.takeIf { it.isNotEmpty() }?.let { QueueChips(thread.id, it) }
        // Its Cloud sandbox, when it has one (docs/design/cloud-sandboxes.md §10.3).
        val openSandbox = LocalOpenSandbox.current
        workspace.sandboxRecord(thread.id)?.let { record -> SandboxDockLine(thread.id, record) { openSandbox?.invoke(it) } }
        if (host != null && !host.link.isOnline) {
            OfflineNotice(host)
        } else {
            val computer = workspace.cloudComputer(thread)
            if (computer != null && !computer.status.running && !computer.status.busy && thread.indicator != ChatIndicator.Working) {
                // MC1: sending to a stopped Cloud computer starts it.
                Row(
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp),
                ) {
                    Icon(Icons.Rounded.Cloud, null, tint = Palette.muted, modifier = Modifier.size(14.dp))
                    Text("${computer.name} is stopped. Sending starts it.", style = ui(12.5f), color = Palette.muted)
                }
            }
            ThreadComposer(thread, draft, onDraft)
        }
    }
}

/** Permission and question requests (`respondInput`). */
@Composable
fun RequestCard(threadId: String, request: PendingRequest, online: Boolean, modifier: Modifier = Modifier) {
    val workspace = LocalApp.current.workspace
    val haptics = rememberHaptics()
    val submitting = workspace.isAnswering(threadId)
    val error = workspace.responseError(threadId)
    val enabled = online && !submitting
    fun respond(decision: Workspace.Decision) {
        if (!enabled) return
        if (decision == Workspace.Decision.Deny) haptics.warning() else haptics.success()
        workspace.respond(threadId, decision, requestId = request.id)
    }
    val shape = RoundedCornerShape(22.dp)
    Column(
        verticalArrangement = Arrangement.spacedBy(10.dp),
        modifier = modifier.fillMaxWidth().heightIn(max = 340.dp).clip(shape)
            .background(Palette.requestFill).border(1.dp, Palette.requestEdge, shape)
            .verticalScroll(rememberScrollState()).padding(14.dp),
    ) {
        when (val kind = request.kind) {
            is PendingRequest.Kind.Permission -> {
                Label(Icons.Rounded.Shield, "${request.harness.displayName} requests approval")
                val codeShape = RoundedCornerShape(10.dp)
                SelectionContainer {
                    Text(
                        kind.command, style = uiMono(13f, FontWeight.Medium), color = Palette.text,
                        modifier = Modifier.fillMaxWidth().background(Palette.codeBlock, codeShape)
                            .border(1.dp, Palette.hairline, codeShape).padding(horizontal = 11.dp, vertical = 9.dp),
                    )
                }
                RequestStatus(online, submitting, error)
                PermissionActions(
                    enabled = enabled,
                    onDeny = { respond(Workspace.Decision.Deny) },
                    onAllowSession = if (request.allowsSession) ({ respond(Workspace.Decision.AllowForThread) }) else null,
                    onAllow = { respond(Workspace.Decision.Allow) },
                )
            }
            is PendingRequest.Kind.Question -> {
                Label(Icons.AutoMirrored.Rounded.LiveHelp, "${request.harness.displayName} asks")
                QuestionRequest(request, online, submitting, error, ::respond)
            }
        }
    }
}

@Composable
internal fun RequestStatus(online: Boolean, submitting: Boolean, error: String?, question: Boolean = false) {
    val status = when {
        submitting -> "Submitting…"
        !online -> if (question) "Reconnect to submit your answer." else "Reconnect to respond."
        else -> error ?: return
    }
    Text(
        status, style = ui(13f), color = if (online && !submitting) Palette.danger else Palette.muted,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    )
}

/** Keep the same action order when the full labels need a column. */
@Composable
internal fun PermissionActions(
    enabled: Boolean,
    onDeny: () -> Unit,
    onAllow: () -> Unit,
    onOpen: (() -> Unit)? = null,
    onAllowSession: (() -> Unit)? = null,
) {
    // Measure the actual buttons once. Composing a second set for a
    // fallback layout would also expose its actions to accessibility.
    Layout(modifier = Modifier.fillMaxWidth(), content = {
        CapsuleButton("Deny", onDeny, kind = ButtonKind.Ghost, enabled = enabled, expand = true, multiline = true)
        if (onOpen != null) {
            CapsuleButton("Open", onOpen, expand = true, multiline = true)
        } else if (onAllowSession != null) {
            CapsuleButton("Allow for session", onAllowSession, enabled = enabled, expand = true, multiline = true)
        }
        CapsuleButton("Allow", onAllow, kind = ButtonKind.Primary, enabled = enabled, expand = true, multiline = true)
    }) { buttons, constraints ->
        val width = constraints.maxWidth
        val gap = 8.dp.roundToPx()
        val widths = buttons.map { it.maxIntrinsicWidth(Constraints.Infinity) }.toMutableList()
        val spare = width - widths.sum() - gap * buttons.lastIndex
        if (spare < 0) {
            val rows = buttons.map { it.measure(Constraints.fixedWidth(width)) }
            val spacing = 4.dp.roundToPx()
            layout(width, rows.sumOf { it.height } + spacing * rows.lastIndex) {
                var y = 0
                for (row in rows) {
                    row.placeRelative(0, y)
                    y += row.height + spacing
                }
            }
        } else {
            // Share the remaining space in the dock, without squeezing either
            // label. In the list, leave the spare room after Deny.
            if (onOpen == null) {
                widths[widths.lastIndex - 1] += spare / 2
                widths[widths.lastIndex] += spare - spare / 2
            }
            val cells = buttons.mapIndexed { i, button -> button.measure(Constraints.fixedWidth(widths[i])) }
            val height = cells.maxOf { it.height }
            layout(width, height) {
                var x = 0
                cells.forEachIndexed { i, cell ->
                    if (i == 1 && onOpen != null) x += spare
                    cell.placeRelative(x, (height - cell.height) / 2)
                    x += cell.width + gap
                }
            }
        }
    }
}

@Composable
private fun Label(icon: androidx.compose.ui.graphics.vector.ImageVector, text: String) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Icon(icon, null, tint = Palette.needsYou, modifier = Modifier.size(16.dp))
        Text(text, style = ui(13f, FontWeight.SemiBold), color = Palette.needsYou)
    }
}

@Composable
private fun QueueChips(threadId: String, queue: List<String>) {
    val workspace = LocalApp.current.workspace
    Row(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 4.dp),
    ) {
        Text("Queued", style = ui(12f, FontWeight.SemiBold), color = Palette.faint)
        queue.forEachIndexed { offset, text ->
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier.heightIn(min = 28.dp).background(Palette.panel, CircleShape).padding(horizontal = 10.dp, vertical = 5.dp),
            ) {
                Text(text, style = ui(12.5f), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 180.dp))
                // A 14 dp glyph, tapped within 48 dp.
                Box(
                    Modifier.hitArea(14.dp).clip(CircleShape).clickable(role = Role.Button) { workspace.unqueue(threadId, offset) },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Rounded.Close, "Remove from queue", tint = Palette.text, modifier = Modifier.size(14.dp)) }
            }
        }
    }
}

@Composable
private fun OfflineNotice(host: Host) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    // One of the account's Cloud computers (MC2): it says what it is doing,
    // and Start brings it back.
    val computer = workspace.accountComputer(host)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 58.dp)
            .matteGlass(GlassTint.Flat, RoundedCornerShape(Metrics.composerRadius)).padding(horizontal = 16.dp, vertical = 8.dp),
    ) {
        Icon(if (computer == null) Icons.Rounded.WifiOff else Icons.Rounded.Cloud, null, tint = Palette.muted)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            if (computer != null && !computer.status.running) {
                Text("${host.name}: ${computer.status.label.lowercase()}", style = ui(15f, FontWeight.Medium), color = Palette.text)
                workspace.cloudErrors[computer.id]?.let { Text(it, style = ui(12.5f), color = Palette.danger) }
            } else if (computer != null) {
                Text("Connecting to ${host.name}…", style = ui(15f, FontWeight.Medium), color = Palette.text)
            } else {
                Text("${host.name} is offline", style = ui(15f, FontWeight.Medium), color = Palette.text)
                (host.link as? LinkState.Offline)?.let {
                    Text(Formatting.lastSeen(it.lastSeen).capitalizedFirst(), style = ui(12.5f), color = Palette.faint)
                }
            }
        }
        if (computer != null) {
            if (computer.status.busy) {
                CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
            } else if (computer.status.canStart) {
                CapsuleButton(
                    "Start", { scope.launch { workspace.accountCloudComputer(CloudAction.Start, computer.id) } },
                    Modifier.semantics { contentDescription = "Start ${host.name}" }, kind = ButtonKind.Primary,
                )
            }
        }
    }
}

/**
 * The desktop composer pill: text, model and access chips, stop while
 * running, and send (which queues while running; long-press steers now).
 */
@Composable
fun ThreadComposer(thread: ThreadSummary, draft: String, onDraft: (String) -> Unit) {
    val app = LocalApp.current
    val workspace = app.workspace
    val haptics = rememberHaptics()
    val scope = rememberCoroutineScope()
    val running = thread.indicator == ChatIndicator.Working
    val key = thread.id
    val files = workspace.attachments[key].orEmpty()
    val uploading = workspace.uploads[key] != null
    val focus = remember { FocusRequester() }
    var focusWanted by remember { mutableStateOf(false) }
    // Captures: the keyboard up under the dock.
    androidx.compose.runtime.LaunchedEffect(Unit) {
        if (app.demoFocusComposer) {
            app.demoFocusComposer = false
            kotlinx.coroutines.delay(400)
            runCatching { focus.requestFocus() }
        }
    }
    fun send(steer: Boolean, text: String = draft) {
        if (files.isEmpty()) {
            // A dictated message goes out beside whatever the draft holds by now.
            if (text == draft) onDraft("")
            haptics.success()
            workspace.send(text, thread.id, steer)
            return
        }
        // Files go up first; the draft and the files stay until the computer has them.
        onDraft(text)
        workspace.notice(key, null)
        scope.launch {
            try {
                workspace.sendWithAttachments(text, thread.id, files)
                haptics.success()
                files.forEach { workspace.detach(key, it.id) }
                onDraft("")
            } catch (failure: Exception) {
                if (failure is kotlinx.coroutines.CancellationException) throw failure
                haptics.warning()
                workspace.notice(key, failure.message?.takeIf { it.startsWith("Couldn’t") || it.startsWith("Files") } ?: "Couldn’t send. ${failure.message.orEmpty()}".trim())
            }
        }
    }
    val dictation = rememberDictation(key, draft, onDraft, steers = running && files.isEmpty(), takesAnother = files.isEmpty()) { text, delivery ->
        val ready = (text.isNotBlank() || files.isNotEmpty()) && !uploading
        // Files need a new request: no steering while they're attached.
        if (ready) send(steer = delivery == DictationDelivery.Steer && files.isEmpty(), text)
        ready
    }
    val place = workspace.host(thread.hostId)?.takeIf { it.link.isOnline }?.let { SlashPlace(thread.hostId, thread.model.wireHarness, chatId = thread.id) }
    SlashSuggestions(draft, place) { onDraft(it); focusWanted = true }
    Box {
        Column(
            modifier = Modifier.fillMaxWidth().matteGlass(GlassTint.Flat, RoundedCornerShape(Metrics.composerRadius))
                .padding(start = 16.dp, end = 12.dp, top = 12.dp, bottom = 12.dp),
        ) {
            DictationFold(dictation) {
                AttachmentStrip(key, enabled = !uploading)
                ComposerField(
                    draft, onDraft, if (running) "Steer, or queue a follow-up…" else replyPlaceholder(thread.model.harness), minLines = 1, maxLines = 6,
                    focusRequester = focus,
                    onSubmit = { if (!dictation.isUp && (draft.isNotBlank() || files.isNotEmpty()) && !uploading) send(steer = false) },
                )
                FocusOnRequest(focusWanted, focus) { focusWanted = false }
                DictationNotice(thread.id)
                ComposerStatus(key)
            }
            ComposerControls(dictation, add = {
                AttachButton(key, cancel = dictation.cancel) {
                    if (!draft.startsWith("/")) onDraft("/$draft")
                    focusWanted = true
                }
            }, settings = {
                Box(Modifier.weight(1f, fill = false)) {
                    ModelMenu(
                        thread.model, workspace.catalogFor(thread.hostId), thread.hostId,
                        wraps = true, startOpen = app.pickerOpenFor == key,
                    ) { workspace.setModel(it, thread.id) }
                }
                AccessMenu(
                    thread.access,
                    enforcesSandbox = workspace.catalogFor(thread.hostId).agent(thread.model.wireHarness)?.enforcesSandbox ?: false,
                    compact = true,
                ) { workspace.setAccess(it, thread.id) }
            }) {
                if (running) {
                    // Reserve the entire stop target so it never overlaps the mic.
                    Box(
                        Modifier.hiddenWhileDictating(dictation).size(Metrics.touchTarget).clip(CircleShape)
                            .clickable(role = Role.Button, onClickLabel = "Stop agent") { workspace.stop(thread.id) }
                            // "Stop agent": the sandbox's line above has its own Stop run.
                            .semantics { contentDescription = "Stop agent" },
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(Modifier.size(34.dp).clip(CircleShape).background(Color.White.copy(alpha = 0.08f)), contentAlignment = Alignment.Center) {
                            Box(Modifier.size(11.dp).background(Palette.text, RoundedCornerShape(2.5.dp)))
                        }
                    }
                }
                DictationButton(dictation)
                // Files need a new request: no steering while they're attached.
                Box(Modifier.hiddenWhileDictating(dictation)) {
                    SendButton(
                        (draft.isNotBlank() || files.isNotEmpty()) && !uploading, { send(steer = false) },
                        if (running && files.isEmpty()) ({ send(steer = true) }) else null,
                        queues = running,
                    )
                }
            }
        }
        DictationHoldLayer(dictation)
    }
}

/** The session composer's placeholder (identity §8): "Reply to Codex…", or "Reply to your agent…" for an agent the app has no name for. */
fun replyPlaceholder(harness: Harness): String = if (harness == Harness.Other) "Reply to your agent…" else "Reply to ${harness.displayName}…"

@Composable
fun ComposerField(
    value: String,
    onChange: (String) -> Unit,
    placeholder: String,
    minLines: Int,
    maxLines: Int,
    modifier: Modifier = Modifier,
    focusRequester: FocusRequester? = null,
    /** Ctrl+Enter on a hardware keyboard (tablets, Chromebooks); Enter stays a new line. */
    onSubmit: (() -> Unit)? = null,
) {
    // Text set from outside (a picked command, dictation) puts the caret at its end.
    var field by remember { mutableStateOf(TextFieldValue(value, TextRange(value.length))) }
    val shown = if (field.text == value) field else TextFieldValue(value, TextRange(value.length))
    Box(modifier.fillMaxWidth()) {
        if (value.isEmpty()) Text(placeholder, style = ui(16f), color = Palette.faint)
        BasicTextField(
            shown, { next -> field = next; if (next.text != value) onChange(next.text) },
            textStyle = ui(16f).copy(color = Palette.text), cursorBrush = SolidColor(Palette.accent),
            minLines = minLines, maxLines = maxLines,
            modifier = Modifier.fillMaxWidth().then(if (focusRequester != null) Modifier.focusRequester(focusRequester) else Modifier)
                .then(if (onSubmit != null) Modifier.onPreviewKeyEvent { event -> submitsOnCtrlEnter(event, onSubmit) } else Modifier),
        )
    }
}

private fun submitsOnCtrlEnter(event: KeyEvent, onSubmit: () -> Unit): Boolean {
    if (!event.isCtrlPressed || (event.key != Key.Enter && event.key != Key.NumPadEnter)) return false
    if (event.type == KeyEventType.KeyDown) onSubmit()
    return true
}

/** While a turn runs, a long press sends now instead of queueing. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SendButton(enabled: Boolean, action: () -> Unit, steer: (() -> Unit)? = null, queues: Boolean = steer != null) {
    Box(
        Modifier.size(Metrics.minTarget).clip(CircleShape)
            .combinedClickable(
                enabled = enabled,
                role = Role.Button,
                onLongClick = steer,
                onClick = action,
            )
            .semantics {
                role = Role.Button
                contentDescription = if (queues) "Queue" else "Send"
                if (steer != null) customActions = listOf(CustomAccessibilityAction("Steer now") { if (enabled) steer(); enabled })
            },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(34.dp).alpha(if (enabled) 1f else 0.35f).background(Palette.plate, CircleShape), contentAlignment = Alignment.Center) {
            Icon(Icons.Rounded.ArrowUpward, null, tint = Palette.onPlate, modifier = Modifier.size(18.dp))
        }
    }
}

@Composable
fun AccessMenu(access: AccessMode, enforcesSandbox: Boolean, compact: Boolean = false, onChange: (AccessMode) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Box(
            Modifier.heightIn(min = Metrics.touchTarget).clip(CircleShape)
                .clickable(role = Role.Button, onClickLabel = "Access: ${access.label}") { open = true },
            contentAlignment = Alignment.Center,
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
                modifier = Modifier.heightIn(min = if (compact) 30.dp else 34.dp)
                    .then(
                        if (compact) Modifier.background(Color.White.copy(alpha = 0.06f), CircleShape)
                        else Modifier.matteGlass(GlassTint.OverArt, CircleShape),
                    )
                    .padding(horizontal = if (compact) 10.dp else 12.dp, vertical = 3.dp),
            ) {
                val full = access == AccessMode.FullAccess
                Icon(if (full) Icons.Rounded.GppMaybe else Icons.Rounded.Shield, null, tint = if (full) Palette.warning else Palette.muted, modifier = Modifier.size(13.dp))
                Text(if (compact) access.short else access.label, style = ui(if (compact) 12.5f else 14f, FontWeight.Medium), color = Palette.text)
                if (!compact) Chevron()
            }
        }
        HalterioMenu(open, { open = false }) {
            for (mode in AccessMode.offered(enforcesSandbox, access)) {
                MenuItem(mode.label, checked = mode == access) { open = false; onChange(mode) }
            }
        }
    }
}
