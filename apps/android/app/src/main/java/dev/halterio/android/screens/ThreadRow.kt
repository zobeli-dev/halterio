package dev.halterio.android.screens

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.Restore
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.WbSunny
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.DiffCounts
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ProjectChip
import dev.halterio.android.design.ProviderBadge
import dev.halterio.android.design.StatusLabel
import dev.halterio.android.design.Type
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.Project
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.cloudPlaceName
import dev.halterio.android.model.placeName

/**
 * The desktop's three-line session row (sidebar spec §3.5): project and
 * status, title, then branch, PR, diff and harness, or the latest activity
 * while it runs. Needs you rows are frosted cards; the rest sit flat.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ThreadRow(
    thread: ThreadSummary,
    showHost: Boolean,
    card: Boolean,
    /** On the Snoozed shelf: when it comes back, in place of its status (a running session keeps its status, as on the desktop). */
    corner: String? = null,
) {
    val app = LocalApp.current
    val workspace = app.workspace
    val host = workspace.host(thread.hostId)
    var menu by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(Metrics.rowRadius)
    // Every session's change makes the families anew; the row only follows its own.
    val family = remember(workspace, thread.id) { derivedStateOf { workspace.family(thread.id) } }.value
    val blocked = family?.blocked?.takeIf { !thread.archived }?.let(workspace::thread)
    Box(
        Modifier.padding(horizontal = 12.dp).fillMaxWidth()
            .then(if (card) Modifier.matteGlass(GlassTint.Panel, shape) else Modifier)
            // Split view: the session open beside the list.
            .then(if (app.isSplit && app.tab == AppModel.Tab.Threads && app.openThreadId == thread.id) Modifier.background(Palette.selected, shape) else Modifier)
            .alpha(if (host?.link?.isOnline == false) 0.6f else 1f),
    ) {
        Column {
            Column(
                verticalArrangement = Arrangement.spacedBy(5.dp),
                modifier = Modifier.fillMaxWidth().clip(shape)
                    .combinedClickable(onClick = { app.selectThread(thread.id) }, onLongClick = { menu = true })
                    .padding(horizontal = 14.dp, vertical = 12.dp),
            ) {
                val cloud = workspace.cloudPlaceName(thread)
                // A relayed Cloud computer or WSL distro matters even when the list is filtered to one host.
                val place = cloud ?: thread.computerId?.let { workspace.placeName(thread) } ?: host?.name?.takeIf { showHost }
                ThreadHeading(thread.project, place, cloud != null) {
                    family?.let { SideChatRollup(it) }
                    if (corner != null && thread.indicator != ChatIndicator.Working) {
                        Text(corner, style = Type.rowMeta, color = Palette.faint)
                    } else {
                        StatusLabel(thread.indicator)
                    }
                }
                Text(thread.title, style = Type.rowTitle, color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                val activity = thread.activity
                if (thread.indicator == ChatIndicator.Working && activity != null) {
                    Text(activity, style = ui(13f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis)
                } else if (thread.indicator == ChatIndicator.Errored && activity != null) {
                    // Why a session couldn't start (a Cloud computer's refusal, MC1).
                    Text(activity, style = ui(13f), color = Palette.danger, maxLines = 2, overflow = TextOverflow.Ellipsis)
                } else {
                    Metadata(thread)
                }
            }
            val request = thread.pending
            if (request?.kind is PendingRequest.Kind.Permission) {
                PermissionStrip(thread.id, request, host?.link?.isOnline == true)
            }
            if (blocked != null) {
                SideChatNotice(blocked, { app.selectSideChat(blocked.id, thread.id) }, Modifier.padding(start = 14.dp, end = 14.dp, bottom = 12.dp))
            }
        }
        HalterioMenu(menu, { menu = false }) {
            if (thread.indicator == ChatIndicator.Completed) {
                MenuItem("Mark as seen", Icons.Rounded.Visibility) { menu = false; workspace.markSeen(thread.id) }
            }
            if (thread.archived) {
                MenuItem("Restore", Icons.Rounded.Restore) { menu = false; workspace.restore(thread.id) }
            } else {
                if (workspace.isSnoozed(thread)) {
                    MenuItem("Wake now", Icons.Rounded.WbSunny) { menu = false; workspace.wake(thread.id) }
                } else if (workspace.canSnooze(thread)) {
                    MenuItem("Snooze", Icons.Rounded.Schedule) { menu = false; app.snoozing = thread.id }
                }
                // A bug in the Hive never settles (docs/design/hive.md §2).
                if (workspace.bug(thread.id) == null) {
                    MenuItem("Settle", Icons.Rounded.CheckCircle) { menu = false; workspace.archive(thread.id) }
                }
            }
        }
    }
}

/** Keep the status in the top corner if possible. Measure each name against the whole row before sharing a line. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ThreadHeading(project: Project, place: String?, cloud: Boolean, status: @Composable () -> Unit) {
    Layout(modifier = Modifier.fillMaxWidth(), content = {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
            ProjectChip(project)
            Text(project.name, style = Type.rowMeta, color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (place != null) {
            Text("·", style = Type.rowMeta, color = Palette.faint, modifier = Modifier.clearAndSetSemantics {})
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(place, style = Type.rowMeta, color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                if (cloud) Icon(Icons.Rounded.Cloud, null, tint = Palette.faint, modifier = Modifier.size(12.dp))
            }
        }
        // A side-chat count and the session's own status may also need separate lines.
        FlowRow(horizontalArrangement = Arrangement.spacedBy(7.dp, Alignment.End), verticalArrangement = Arrangement.spacedBy(2.dp)) { status() }
    }) { children, constraints ->
        val width = constraints.maxWidth
        val gap = 7.dp.roundToPx()
        val lineGap = 2.dp.roundToPx()
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val cells = children.map { it.measure(loose) }
        val name = cells.first()
        val dot = if (place != null) cells[1] else null
        val computer = cells.getOrNull(2)
        val badge = cells.last()
        val badgeSpace = if (badge.width > 0) badge.width + gap else 0
        val badgeFits = name.width + badgeSpace <= width
        val computerX = name.width + gap * 2 + (dot?.width ?: 0)
        val wrapComputer = computer != null && computerX + computer.width + (if (badgeFits) badgeSpace else 0) > width
        val badgeLine = when {
            badgeFits -> 0
            wrapComputer && computer != null && computer.width + badgeSpace > width -> 2
            else -> 1
        }
        val heights = intArrayOf(name.height, 0, 0)
        val computerLine = if (wrapComputer) 1 else 0
        if (computer != null) heights[computerLine] = maxOf(heights[computerLine], computer.height)
        heights[badgeLine] = maxOf(heights[badgeLine], badge.height)
        val lastLine = maxOf(computerLine, badgeLine)
        layout(width, heights.sum() + lastLine * lineGap) {
            fun top(line: Int, height: Int) = (0 until line).sumOf { heights[it] + lineGap } + (heights[line] - height) / 2
            name.placeRelative(0, top(0, name.height))
            if (!wrapComputer && dot != null) dot.placeRelative(name.width + gap, top(0, dot.height))
            computer?.placeRelative(if (wrapComputer) 0 else computerX, top(computerLine, computer.height))
            badge.placeRelative(width - badge.width, top(badgeLine, badge.height))
        }
    }
}

@Composable
private fun Metadata(thread: ThreadSummary) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            thread.branch ?: "", style = Type.rowMono, color = Palette.muted, maxLines = 1,
            overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        thread.pullRequest?.let { pr ->
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                Icon(Icons.AutoMirrored.Rounded.CallSplit, null, tint = Palette.muted, modifier = Modifier.size(13.dp))
                Text("#$pr", style = uiMono(12f), color = Palette.muted)
            }
        }
        DiffCounts(thread.additions, thread.deletions)
        ProviderBadge(thread.model.harness)
    }
}

/** Only offer a quick approval when the entire request is on screen. */
@Composable
private fun PermissionStrip(threadId: String, request: PendingRequest, online: Boolean) {
    val app = LocalApp.current
    val workspace = app.workspace
    val haptics = rememberHaptics()
    val shape = RoundedCornerShape(12.dp)
    val prompt = request.displayPrompt
    var fits by remember(request.id, prompt) { mutableStateOf(false) }
    val submitting = workspace.isAnswering(threadId)
    val open = { app.selectThread(threadId) }
    Column(
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 12.dp).fillMaxWidth()
            .background(Color.Black.copy(alpha = 0.18f), shape).border(1.dp, Palette.requestEdge, shape)
            .padding(horizontal = 12.dp, vertical = 6.dp),
    ) {
        Text(
            prompt, style = ui(13f, FontWeight.Medium), color = Palette.text, maxLines = 2, overflow = TextOverflow.Ellipsis,
            onTextLayout = { layout ->
                fits = prompt.isNotBlank() && !layout.hasVisualOverflow && !layout.isLineEllipsized(layout.lineCount - 1)
            },
            modifier = Modifier.padding(top = 6.dp),
        )
        RequestStatus(online, submitting, workspace.responseError(threadId))
        if (fits) {
            PermissionActions(
                enabled = online && !submitting,
                onDeny = { haptics.warning(); workspace.respond(threadId, Workspace.Decision.Deny, requestId = request.id) },
                onOpen = open,
                onAllow = { haptics.success(); workspace.respond(threadId, Workspace.Decision.Allow, requestId = request.id) },
            )
        } else {
            CapsuleButton("Open to review", open, expand = true, multiline = true)
        }
    }
}
