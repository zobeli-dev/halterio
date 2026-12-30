package dev.halterio.android.screens

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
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
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.DiffCounts
import dev.halterio.android.design.Fonts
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
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                    ProjectChip(thread.project)
                    Text(thread.project.name, style = Type.rowMeta, color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    val place = workspace.cloudPlaceName(thread)
                    val relayedPlace = if (place == null && thread.computerId != null) workspace.placeName(thread) else null
                    if (place != null) {
                        // A session on a Cloud computer says so (MC1).
                        Row(
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
                            // Twice the project's share: the computer's name is the point of the row.
                            modifier = Modifier.weight(2f, fill = false),
                        ) {
                            Text("· $place", style = Type.rowMeta, color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                            Icon(Icons.Rounded.Cloud, null, tint = Palette.faint, modifier = Modifier.size(12.dp))
                        }
                    } else if (relayedPlace != null) {
                        // A WSL distro the computer relays: its name.
                        Text("· $relayedPlace", style = Type.rowMeta, color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    } else if (showHost && host != null) {
                        Text("· ${host.name}", style = Type.rowMeta, color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    }
                    Spacer(Modifier.weight(1f).size(8.dp))
                    family?.let { SideChatRollup(it) }
                    if (corner != null && thread.indicator != ChatIndicator.Working) {
                        Text(corner, style = Type.rowMeta, color = Palette.faint, maxLines = 1)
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
            val permission = thread.pending?.kind as? PendingRequest.Kind.Permission
            if (permission != null) {
                PermissionStrip(thread.id, permission.command, host?.link?.isOnline ?: false)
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

/** "Run `pnpm add -D msw@2`?" with Deny / Open / Allow, answered from the list. */
@Composable
private fun PermissionStrip(threadId: String, command: String, online: Boolean) {
    val app = LocalApp.current
    val haptics = rememberHaptics()
    val shape = RoundedCornerShape(12.dp)
    Column(
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 12.dp).fillMaxWidth()
            .background(Color.Black.copy(alpha = 0.18f), shape).border(1.dp, Palette.requestEdge, shape)
            .padding(horizontal = 12.dp, vertical = 6.dp),
    ) {
        Text(
            buildAnnotatedString {
                append("Run ")
                withStyle(SpanStyle(fontFamily = Fonts.mono, fontWeight = FontWeight.Medium)) { append(command) }
                append("?")
            },
            style = ui(13f, FontWeight.Medium), color = Palette.text, maxLines = 2, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(top = 6.dp),
        )
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            CapsuleButton("Deny", { haptics.warning(); app.workspace.respond(threadId, Workspace.Decision.Deny) }, kind = ButtonKind.Ghost, enabled = online)
            Spacer(Modifier.weight(1f))
            CapsuleButton("Open", { app.selectThread(threadId) }, kind = ButtonKind.Secondary)
            CapsuleButton("Allow", { haptics.success(); app.workspace.respond(threadId, Workspace.Decision.Allow) }, kind = ButtonKind.Primary, enabled = online)
        }
    }
}
