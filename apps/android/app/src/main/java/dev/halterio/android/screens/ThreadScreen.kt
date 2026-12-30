package dev.halterio.android.screens

import androidx.compose.material.icons.rounded.Dns
import dev.halterio.android.model.sandboxMatches
import dev.halterio.android.model.sandboxRecord
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.HelpOutline
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Devices
import androidx.compose.material.icons.rounded.Difference
import androidx.compose.material.icons.rounded.GridView
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.Forum
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.Adaptive
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.DiffCounts
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MarkdownBlocks
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.Type
import dev.halterio.android.design.centredMaxWidth
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.ToolLine
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.continuation
import dev.halterio.android.model.placeName

@Composable
fun ThreadScreen(threadId: String, showChangesOnAppear: Boolean = false, showSideChatsOnAppear: Boolean = false) {
    val app = LocalApp.current
    val workspace = app.workspace
    var showChanges by rememberSaveable { mutableStateOf(showChangesOnAppear) }
    var showSideChats by rememberSaveable { mutableStateOf(showSideChatsOnAppear) }
    var sandboxSheet by remember { mutableStateOf<SandboxSheetRequest?>(null) }
    // A demo link's sheet, also when this session is already open.
    LaunchedEffect(threadId, app.demoSandboxSheet) {
        app.demoSandboxSheet?.takeIf { it.threadId == threadId }?.let {
            sandboxSheet = it
            app.demoSandboxSheet = null
        }
    }
    // Kept by the app per session, so Back and opening it again keep it.
    val draft = app.drafts[threadId].orEmpty()
    val setDraft: (String) -> Unit = { app.setDraft(threadId, it) }
    // A demo screen's draft ("/" for the command list).
    LaunchedEffect(threadId) { app.draftSeeds.remove(threadId)?.let(setDraft) }
    DisposableEffect(threadId) {
        workspace.open(threadId)
        onDispose { workspace.close(threadId) }
    }

    val thread = workspace.thread(threadId)
    if (thread == null) {
        Column(Modifier.fillMaxSize().background(Palette.canvas)) {
            ScreenHeader("", onBack = { app.pop() })
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                val connected = workspace.isDemo || (workspace.hosts.isNotEmpty() && workspace.hosts.all { it.link.isOnline })
                if (connected) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(Icons.AutoMirrored.Rounded.HelpOutline, null, tint = Palette.muted, modifier = Modifier.size(40.dp))
                        Text("Session not found", style = ui(18f, FontWeight.SemiBold), color = Palette.text)
                        Text("It may have been archived on its computer.", style = ui(14f), color = Palette.muted)
                    }
                } else {
                    Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(22.dp))
                        Text("Connecting…", style = ui(14f), color = Palette.muted)
                    }
                }
            }
        }
        return
    }
    val host = workspace.host(thread.hostId)
    val entries = workspace.transcripts[threadId].orEmpty()
    // Which run each `sandbox_run` line is (§10.6).
    val matches = if (workspace.sandboxRecord(threadId) != null) workspace.sandboxMatches(threadId) else emptyMap()
    val context = LocalContext.current
    val family = workspace.family(threadId)
    val parent = thread.parentId?.let(workspace::thread)
    val continuation = workspace.continuation(threadId)
    val blocked = family?.blocked?.let(workspace::thread)
    // The Hive (H5): in the Hive (not settled), its crew is in its Overview.
    val bug = workspace.bug(threadId)
    val hiveRow = workspace.hiveRow(threadId)
    val greeting = workspace.hiveGreeting(threadId)
    // Its parent, or the other end of a continuation: Back when that is the screen below this one.
    fun openOther(id: String) {
        val path = app.path(app.tab)
        if ((path.getOrNull(path.size - 2) as? AppModel.Route.Thread)?.id == id) app.pop() else app.openThread(id)
    }

    androidx.compose.runtime.CompositionLocalProvider(LocalOpenSandbox provides { sandboxSheet = it }) {
    Column(Modifier.fillMaxSize().background(Palette.canvas).imePadding()) {
        ScreenHeader(
            title = thread.title,
            subtitle = if (parent != null) {
                listOfNotNull("Side chat of ${parent.title}", thread.branch).joinToString(" · ")
            } else {
                // On a Cloud computer, its name before the (long, generated) branch, so it isn't cut off.
                val place = workspace.placeName(thread)
                val parts = if (thread.onCloudComputer) listOf(thread.project.name, place, thread.branch) else listOf(thread.project.name, thread.branch, place)
                (listOf(continuation?.from) + parts).filterNotNull().joinToString(" · ")
            },
            onBack = { app.pop() },
        ) {
            if (hiveRow != null) {
                Box(
                    Modifier.size(Metrics.minTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = "Overview") { app.hiveOverview = threadId },
                    contentAlignment = Alignment.Center,
                ) { HiveFaceView(hiveRow.species, 30.dp, dev.halterio.android.model.Hive.faceStatus(hiveRow.status)) }
            } else if (family != null && family.sideChats.isNotEmpty()) {
                HeaderChip("Side chats", { showSideChats = true }) { SideChatsChipContent(family) }
            }
            val number = thread.pullRequest
            val url = thread.pullRequestUrl
            if (number != null && url != null) {
                HeaderChip("Pull request $number", { app.push(AppModel.Route.PullRequest(url, thread.hostId)) }) {
                    Icon(Icons.AutoMirrored.Rounded.CallSplit, null, tint = Palette.text, modifier = Modifier.size(13.dp))
                    Text("#$number", style = uiMono(12.5f, FontWeight.Medium), color = Palette.text)
                }
            }
            if (thread.additions + thread.deletions > 0) {
                HeaderChip("Changes", { showChanges = true }) {
                    DiffCounts(thread.additions, thread.deletions, uiMono(12.5f, FontWeight.Medium))
                }
            }
            var menu by remember { mutableStateOf(false) }
            Box {
                Box(
                    Modifier.size(Metrics.minTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = "More") { menu = true },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Rounded.MoreHoriz, "More", tint = Palette.text) }
                HalterioMenu(menu, { menu = false }) {
                    if (hiveRow != null) {
                        MenuItem("Overview", Icons.Rounded.GridView) { menu = false; app.hiveOverview = threadId }
                    }
                    MenuItem("Changes", Icons.Rounded.Difference) { menu = false; showChanges = true }
                    if (workspace.sandboxRecord(threadId) != null) {
                        MenuItem("Sandbox", Icons.Rounded.Dns) { menu = false; sandboxSheet = SandboxSheetRequest(threadId) }
                    }
                    if (family != null && family.sideChats.isNotEmpty()) {
                        MenuItem("Side chats", Icons.Rounded.Forum) { menu = false; showSideChats = true }
                    }
                    if (parent != null) {
                        MenuItem("Open ${parent.title}", Icons.Rounded.Forum) { menu = false; openOther(parent.id) }
                    }
                    continuation?.open?.forEach { other ->
                        MenuItem(other.label, Icons.Rounded.Devices) { menu = false; openOther(other.chatId) }
                    }
                    if (number != null && url != null) {
                        MenuItem("Pull request #$number", Icons.AutoMirrored.Rounded.CallSplit) {
                            menu = false; app.push(AppModel.Route.PullRequest(url, thread.hostId))
                        }
                    }
                    MenuItem("Copy link", Icons.Rounded.Link) {
                        menu = false
                        copy(context, "halterio://thread/${thread.hostId}/${thread.id}")
                    }
                    // A bug in the Hive never settles (docs/design/hive.md §2).
                    if (workspace.bug(thread.id) == null) {
                        MenuItem("Settle", Icons.Rounded.CheckCircle) { menu = false; workspace.archive(thread.id) }
                    }
                }
            }
        }

        val working = thread.indicator == ChatIndicator.Working
        val showThinking = working && (entries.lastOrNull()?.let { it is TranscriptEntry.User || it is TranscriptEntry.Kickoff } ?: true)
        // On a wide pane (tablets, unfolded phones) the text keeps a readable width,
        // centred, while the list still scrolls from edge to edge.
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            val side = Adaptive.inset(maxWidth.value, 18f).dp
            // A bug with nothing to read yet: its face, its name, and "Setting up"
            // while it answers the kickoff (H3).
            if (bug != null && greeting != null) {
                HiveGreetingView(bug.species, hiveRow?.name ?: thread.title, greeting, Modifier.fillMaxSize())
            } else
            // Reversed, so the list rests on its newest entry like a chat.
            LazyColumn(
                reverseLayout = true,
                contentPadding = PaddingValues(start = side, end = side, top = 14.dp, bottom = 12.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.Bottom),
                modifier = Modifier.fillMaxSize(),
            ) {
                if (showThinking) item(key = "thinking") { ThinkingRow(thread.activity) }
                // Why it couldn't start (a Cloud computer's refusal, MC1).
                val failure = thread.activity?.takeIf { thread.indicator == ChatIndicator.Errored }
                if (failure != null) item(key = "failure") { Text(failure, style = ui(14f), color = Palette.danger) }
                items(entries.asReversed(), key = { it.id }) { entry ->
                    TranscriptRow(entry, streaming = working && entry.id == entries.lastOrNull()?.id, sessionId = threadId, sandboxMatches = matches)
                }
            }
        }
        // The dock's 10 dp padding lines the composer up with the text above.
        Column(Modifier.centredMaxWidth((Adaptive.READABLE_DP + 20f).dp)) {
            if (blocked != null) {
                SideChatNotice(blocked, { app.openSideChat(blocked.id, thread.id) }, Modifier.padding(horizontal = 10.dp, vertical = 4.dp))
            }
            Box(Modifier.navigationBarsPadding()) { ThreadDock(thread, host, draft, setDraft) }
        }
    }
    }

    if (app.hiveOverview == threadId) {
        // Closing the Overview takes an error it showed with it, so the Hive row doesn't raise it again as an alert.
        HiveOverviewSheet(
            threadId,
            onDismiss = {
                workspace.hiveErrors = workspace.hiveErrors - threadId
                if (app.hiveOverview == threadId) app.hiveOverview = null
            },
            onOpenConversation = { conversation -> app.openThread(conversation) },
        ) { child ->
            app.openSideChat(child, threadId)
        }
    }

    if (showSideChats) {
        SideChatsSheet(thread, onDismiss = { showSideChats = false }, onOpen = { app.openSideChat(it, thread.id) })
    }

    sandboxSheet?.let { request -> SandboxSheet(request) { sandboxSheet = null } }

    if (showChanges) {
        ChangesSheet(
            threadId = threadId,
            onDismiss = { showChanges = false },
            onAsk = setDraft,
            openPullRequest = thread.pullRequestUrl?.let { url ->
                {
                    showChanges = false
                    app.push(AppModel.Route.PullRequest(url, thread.hostId))
                }
            },
        )
    }
}

@Composable
private fun HeaderChip(label: String, onClick: () -> Unit, content: @Composable () -> Unit) {
    Box(
        Modifier.heightIn(min = Metrics.minTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = label, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
            modifier = Modifier.heightIn(min = 30.dp).background(Palette.panel, CircleShape).border(1.dp, Palette.edge, CircleShape)
                .padding(horizontal = 10.dp, vertical = 5.dp),
        ) { content() }
    }
}

fun copy(context: Context, text: String) {
    (context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager).setPrimaryClip(ClipData.newPlainText("Halterio", text))
}

@Composable
fun TranscriptRow(
    entry: TranscriptEntry,
    streaming: Boolean,
    /** The session it is in: a bug's proposal names the bug (§7). */
    sessionId: String = "",
    /** Which run each `sandbox_run` line is, by the line's key. */
    sandboxMatches: Map<String, dev.halterio.android.link.ffi.SandboxRunInfo> = emptyMap(),
) {
    when (entry) {
        is TranscriptEntry.User -> Column(
            Modifier.fillMaxWidth().padding(start = 48.dp), horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (entry.attachments.isNotEmpty()) MessageAttachments(sessionId, entry.attachments)
            SelectionContainer {
                Text(
                    entry.text, style = Type.chatBody, color = Palette.text,
                    modifier = Modifier.background(Palette.selected, RoundedCornerShape(22.dp)).padding(horizontal = 15.dp, vertical = 10.dp),
                )
            }
        }
        is TranscriptEntry.Assistant -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            MarkdownBlocks(entry.text, bodySize = 16f)
            if (streaming) Box(Modifier.width(2.dp).height(17.dp).background(Palette.running))
        }
        is TranscriptEntry.Tools -> if (entry.lines.any { it.sandbox?.tool == dev.halterio.android.link.ffi.SandboxToolKind.RUN }) {
            ToolSteps(entry.lines, sessionId, sandboxMatches)
        } else {
            ToolRail(entry.lines)
        }
        is TranscriptEntry.Kickoff -> Unit
        is TranscriptEntry.HiveProposal -> HiveProposalCard(entry.proposal, sessionId)
    }
}

/**
 * The desktop's activity rail, collapsed on the phone: one quiet summary
 * line per group ("Read 3 files · Ran 2 steps"). Tap to list the steps, tap
 * a step for its output.
 */
@Composable
fun ToolRail(lines: List<ToolLine>) {
    var open by rememberSaveable { mutableStateOf(false) }
    var expanded by remember { mutableStateOf(setOf<String>()) }
    val failed = lines.count { it.failed }
    val rotation by animateFloatAsState(if (open) 90f else 0f, label = "rail")
    Row(Modifier.padding(start = 2.dp).height(IntrinsicSize.Min)) {
        Box(Modifier.width(2.dp).fillMaxHeight().background(Palette.selected))
        Column(Modifier.padding(start = 12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.fillMaxWidth().heightIn(min = 32.dp)
                    .clickable(role = Role.Button, onClickLabel = if (open) "Hide the steps" else "Show the steps") { open = !open },
            ) {
                Icon(
                    if (failed > 0) Icons.Rounded.WarningAmber else Icons.Rounded.Layers, null,
                    tint = if (failed > 0) Palette.danger else Palette.faint, modifier = Modifier.size(14.dp),
                )
                // The summary takes all the room the counts leave (a second weight would halve it).
                Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(summary(lines), style = ui(13.5f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    if (failed > 0) Text("· $failed failed", style = ui(13.5f), color = Palette.danger, maxLines = 1, softWrap = false)
                }
                DiffCounts(lines.sumOf { it.additions }, lines.sumOf { it.deletions }, uiMono(12f))
                Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(14.dp).rotate(rotation))
            }
            AnimatedVisibility(open) {
                Column {
                    for (line in lines) {
                        Step(line, line.id in expanded) {
                            if (line.detail != null) expanded = if (line.id in expanded) expanded - line.id else expanded + line.id
                        }
                    }
                }
            }
        }
    }
}

/** "Read 3 files · Edited 2 files · Ran 4 steps"; a lone step reads as itself. */
fun summary(lines: List<ToolLine>): String {
    if (lines.size == 1) {
        return if (lines[0].verb == ToolLine.Verb.Sandbox) "Sandbox · ${lines[0].subject}" else "${lines[0].verb.label} ${lines[0].subject}"
    }
    val counts = linkedMapOf<ToolLine.Verb, Int>()
    for (line in lines) counts[line.verb] = (counts[line.verb] ?: 0) + 1
    return counts.entries.joinToString(" · ") { (verb, count) ->
        when (verb) {
            ToolLine.Verb.Read -> "Read $count ${if (count == 1) "file" else "files"}"
            ToolLine.Verb.Edited -> "Edited $count ${if (count == 1) "file" else "files"}"
            ToolLine.Verb.Ran -> "Ran $count ${if (count == 1) "step" else "steps"}"
            ToolLine.Verb.Searched -> "Searched $count ${if (count == 1) "time" else "times"}"
            ToolLine.Verb.Sandbox -> "Used the sandbox $count ${if (count == 1) "time" else "times"}"
        }
    }
}

@Composable
private fun Step(line: ToolLine, expanded: Boolean, toggle: () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxWidth().heightIn(min = 28.dp).clickable(enabled = line.detail != null, onClick = toggle),
        ) {
            val icon = when (line.verb) {
                ToolLine.Verb.Read -> Icons.Rounded.Description
                ToolLine.Verb.Edited -> Icons.Rounded.Edit
                ToolLine.Verb.Ran -> Icons.Rounded.Terminal
                ToolLine.Verb.Searched -> Icons.Rounded.Search
                ToolLine.Verb.Sandbox -> Icons.Rounded.Dns
            }
            Icon(icon, null, tint = if (line.failed) Palette.danger else Palette.faint, modifier = Modifier.size(14.dp))
            Text(line.verb.label, style = ui(13.5f), color = if (line.failed) Palette.danger else Palette.muted)
            Text(line.subject, style = uiMono(12.5f), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            DiffCounts(line.additions, line.deletions, uiMono(12f))
        }
        val detail = line.detail
        if (expanded && detail != null) {
            SelectionContainer {
                Text(
                    detail, style = uiMono(12f), color = Palette.muted,
                    modifier = Modifier.fillMaxWidth().background(Palette.toolOutput, RoundedCornerShape(10.dp)).padding(10.dp),
                )
            }
        }
    }
}

@Composable
private fun ThinkingRow(activity: String?) {
    val transition = rememberInfiniteTransition(label = "thinking")
    val phase by transition.animateFloat(1f, 0.3f, infiniteRepeatable(tween(800), RepeatMode.Reverse), label = "thinking")
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(Modifier.size(6.dp).alpha(phase).background(Palette.running, CircleShape))
        Text(activity ?: "Thinking…", style = ui(14f), color = Palette.faint)
    }
}
