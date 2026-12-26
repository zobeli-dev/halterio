package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.AltRoute
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Forum
import androidx.compose.material.icons.rounded.Stop
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ProviderBadge
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.link.ffi.ChatFamily
import dev.halterio.android.link.ffi.ChatStatus
import dev.halterio.android.link.ffi.SideChatRow
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.ThreadSummary
import kotlinx.coroutines.launch

// Side chats that need the person reach them (Phase 7 O4): the parent row's
// rollup and strip, the parent session's chip, notice and sheet. The rules
// are mobile-link's (`model/SideChats.kt`); these only draw them, as on iOS.

/** `3 side · 1 needs you`, on line 1 of the parent's row before its status. */
@Composable
fun SideChatRollup(family: ChatFamily) {
    val side = family.rollup ?: return
    val needsYou = family.rollupNeedsYou
    val style = ui(12f, FontWeight.Medium)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
        modifier = Modifier.semantics { contentDescription = listOfNotNull(side, needsYou).joinToString(", ") },
    ) {
        Icon(Icons.Rounded.Forum, null, tint = if (needsYou != null) Palette.needsYou else Palette.faint, modifier = Modifier.size(10.dp))
        Text(side, style = style, color = Palette.muted, maxLines = 1)
        if (needsYou != null) {
            Text("·", style = style, color = Palette.faint)
            Text(needsYou, style = style, color = Palette.needsYou, maxLines = 1)
        }
    }
}

/** The Needs you mark: a warning 3/4 ring. */
@Composable
private fun NeedsYouRing() {
    Box(
        Modifier.size(12.dp).drawBehind {
            drawArc(Palette.needsYou, -90f, 270f, false, style = Stroke(1.6.dp.toPx(), cap = StrokeCap.Round))
        },
    )
}

/** What a waiting side chat asks: its question, or "Run <command>?". */
fun sideChatPreview(child: ThreadSummary): String? = when (val kind = child.pending?.kind) {
    is PendingRequest.Kind.Question -> kind.prompt
    is PendingRequest.Kind.Permission -> "Run ${kind.command}?"
    null -> null
}

/**
 * "Side chat needs you · <child>", its question, and Open: under the
 * parent's row and above its composer while a side chat blocks it.
 */
@Composable
fun SideChatNotice(child: ThreadSummary, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    val shape = RoundedCornerShape(12.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = modifier.fillMaxWidth().clip(shape)
            .background(Palette.requestFill, shape).border(1.dp, Palette.requestEdge, shape)
            .clickable(role = Role.Button, onClickLabel = "Open the side chat", onClick = onOpen)
            .padding(horizontal = 12.dp, vertical = 9.dp),
    ) {
        NeedsYouRing()
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                buildAnnotatedString {
                    append("Side chat needs you · ")
                    withStyle(SpanStyle(color = Palette.text)) { append(child.title) }
                },
                style = ui(13f, FontWeight.Medium), color = Palette.needsYou, maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
            sideChatPreview(child)?.let {
                Text(it, style = ui(12.5f), color = Palette.muted, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
        CapsuleButton("Open", onOpen, kind = ButtonKind.Primary, height = 30.dp)
    }
}

/** A side chat's status pill, in its status color on a 14% fill. */
@Composable
fun SideChatPill(row: SideChatRow) {
    val label = row.pill ?: return
    val color = when (row.status) {
        ChatStatus.WORKING -> Palette.running
        ChatStatus.AWAITING_INPUT -> Palette.needsYou
        ChatStatus.ERRORED -> Palette.danger
        ChatStatus.COMPLETED -> Palette.success
        ChatStatus.IDLE -> Palette.muted
    }
    Text(
        label, style = ui(11.5f, FontWeight.SemiBold), color = color, maxLines = 1,
        modifier = Modifier.background(color.copy(alpha = 0.14f), RoundedCornerShape(9.dp)).padding(horizontal = 7.dp, vertical = 2.dp),
    )
}

/** The parent session's Side chats: what each needs, with Stop all. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SideChatsSheet(parent: ThreadSummary, onDismiss: () -> Unit, onOpen: (String) -> Unit) {
    val workspace = LocalApp.current.workspace
    val family = workspace.family(parent.id)
    val rows = family?.sideChats.orEmpty()
    val online = workspace.host(parent.hostId)?.link?.isOnline ?: false
    val state = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = state,
        containerColor = Palette.panel,
        shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius),
    ) {
        Column(Modifier.navigationBarsPadding()) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.padding(start = 18.dp, end = 18.dp, top = 6.dp, bottom = 12.dp).heightIn(min = 34.dp),
            ) {
                Text("Side chats", style = ui(17f, FontWeight.SemiBold), color = Palette.text)
                family?.let { SideChatRollup(it) }
                Spacer(Modifier.weight(1f))
                if (family != null && family.stopAll.isNotEmpty()) {
                    CapsuleButton(
                        "Stop all", { workspace.stopSideChats(parent.id) },
                        kind = ButtonKind.Secondary, height = 32.dp, enabled = online, icon = Icons.Rounded.Stop,
                    )
                }
            }
            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(2.dp),
                contentPadding = PaddingValues(start = 8.dp, end = 8.dp, bottom = 16.dp),
                modifier = Modifier.weight(1f, fill = false),
            ) {
                items(rows, key = { it.id }) { row ->
                    val child = workspace.thread(row.id) ?: return@items
                    SideChatSheetRow(row, child) {
                        scope.launch { state.hide() }.invokeOnCompletion { onDismiss(); onOpen(row.id) }
                    }
                }
                if (rows.isEmpty()) {
                    item {
                        Text(
                            "No side chats right now.", style = ui(14f), color = Palette.muted,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 16.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun SideChatSheetRow(row: SideChatRow, child: ThreadSummary, onOpen: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp).clip(RoundedCornerShape(14.dp))
            .clickable(role = Role.Button, onClickLabel = "Open", onClick = onOpen)
            .padding(horizontal = 10.dp, vertical = 8.dp),
    ) {
        ProviderBadge(child.model.harness)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(child.title, style = ui(15.5f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            row.branch?.let { branch ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    Icon(Icons.AutoMirrored.Rounded.AltRoute, null, tint = Palette.faint, modifier = Modifier.size(12.dp))
                    Text(branch, style = uiMono(12f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        if (row.pill != null) {
            SideChatPill(row)
        } else {
            Text(Formatting.age(child.updatedAt), style = ui(12.5f), color = Palette.faint)
        }
        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(16.dp))
    }
}

/** The parent session's header chip: the side chat count, in amber while one needs you. */
@Composable
fun SideChatsChipContent(family: ChatFamily) {
    val color = if (family.rollupNeedsYou != null) Palette.needsYou else Palette.text
    // Read as "Side chats, 2, 1 needs you".
    Icon(Icons.Rounded.Forum, "Side chats", tint = color, modifier = Modifier.size(13.dp))
    Text("${family.sideChats.size}", style = uiMono(12.5f, FontWeight.Medium), color = color)
    family.rollupNeedsYou?.let { needsYou ->
        Box(Modifier.size(6.dp).background(Palette.needsYou, CircleShape).semantics { contentDescription = needsYou })
    }
}
