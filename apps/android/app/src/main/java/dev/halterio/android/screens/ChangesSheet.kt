package dev.halterio.android.screens

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.rounded.CheckCircleOutline
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.DiffCounts
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DiffEmphasis
import dev.halterio.android.model.DiffFile
import dev.halterio.android.model.DiffLine
import dev.halterio.android.model.code
import dev.halterio.android.model.hunkParts
import dev.halterio.android.model.Workspace
import kotlinx.coroutines.launch

/**
 * Read-only diff of the session's checkout. Its two actions only message the
 * agent; the phone never writes to the checkout.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChangesSheet(threadId: String, onDismiss: () -> Unit, onAsk: (String) -> Unit, openPullRequest: (() -> Unit)?) {
    val workspace = LocalApp.current.workspace
    val thread = workspace.thread(threadId)
    val files = workspace.diffs[threadId].orEmpty()
    val state = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    fun close() = scope.launch { state.hide() }.invokeOnCompletion { onDismiss() }
    var collapsed by remember { mutableStateOf<Set<String>?>(null) }
    LaunchedEffect(threadId) { workspace.loadDiff(threadId) }
    // The first file opens; lockfiles and, past three files, the rest start folded.
    LaunchedEffect(files.isNotEmpty()) {
        if (collapsed == null && files.isNotEmpty()) {
            val rest = files.drop(1)
            collapsed = rest.filter { it.startsCollapsed }.map { it.id }.toSet() + if (files.size > 3) rest.map { it.id } else emptyList()
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = state,
        containerColor = Palette.panel,
        shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius),
    ) {
        Column(Modifier.navigationBarsPadding()) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(start = 18.dp, end = 18.dp, top = 6.dp, bottom = 12.dp),
            ) {
                Text("Changes", style = ui(17f, FontWeight.SemiBold), color = Palette.text)
                Spacer(Modifier.weight(1f))
                Text("${files.size} ${if (files.size == 1) "file" else "files"}", style = uiMono(13f), color = Palette.muted)
                DiffStatBar(files.sumOf { it.additions }, files.sumOf { it.deletions })
                DiffCounts(files.sumOf { it.additions }, files.sumOf { it.deletions }, uiMono(13f))
            }
            val pr = thread?.pullRequest
            if (pr != null && openPullRequest != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.padding(horizontal = 12.dp).fillMaxWidth().heightIn(min = 48.dp)
                        .clip(RoundedCornerShape(14.dp)).background(Palette.canvas).clickable(onClick = openPullRequest)
                        .padding(horizontal = 14.dp),
                ) {
                    Icon(Icons.AutoMirrored.Rounded.CallSplit, null, tint = Palette.success, modifier = Modifier.size(18.dp))
                    Text("Pull request #$pr", style = ui(15f, FontWeight.Medium), color = Palette.text)
                    Spacer(Modifier.weight(1f))
                    Text("Checks, reviews, merge", style = ui(13f), color = Palette.faint)
                    Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(16.dp))
                }
            }
            LazyColumn(
                verticalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.weight(1f, fill = false).padding(horizontal = 12.dp),
                contentPadding = androidx.compose.foundation.layout.PaddingValues(top = 8.dp, bottom = 16.dp),
            ) {
                items(files, key = { it.id }) { file ->
                    val isCollapsed = collapsed?.contains(file.id) ?: file.startsCollapsed
                    DiffFileCard(file, isCollapsed, toggle = {
                        val set = collapsed ?: emptySet()
                        collapsed = if (file.id in set) set - file.id else set + file.id
                    }) { line ->
                        onAsk("In ${file.path}${line?.let { " line $it" } ?: ""}: ")
                        close()
                    }
                }
                when (val shown = workspace.changesState(threadId)) {
                    Workspace.ChangesState.Files -> Unit
                    Workspace.ChangesState.Loading -> item(key = "loading") {
                        Box(Modifier.fillMaxWidth().padding(top = 40.dp).semantics { contentDescription = "Loading changes" }, contentAlignment = Alignment.Center) {
                            CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(24.dp))
                        }
                    }
                    is Workspace.ChangesState.Failed -> item(key = "failed") {
                        Text(
                            shown.message,
                            style = ui(15f), color = Palette.muted, textAlign = TextAlign.Center,
                            modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 40.dp),
                        )
                    }
                    else -> item(key = "empty") { ChangesEmpty() }
                }
            }
            Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 10.dp, bottom = 8.dp)) {
                CapsuleButton("Ask for changes", { close() }, Modifier.weight(1f), height = 46.dp, expand = true)
                CapsuleButton(
                    "Commit & open PR",
                    {
                        workspace.send("Commit these changes and open a pull request.", threadId)
                        close()
                    },
                    Modifier.weight(1f), kind = ButtonKind.Primary, height = 46.dp, expand = true,
                    enabled = files.isNotEmpty() && thread?.indicator != ChatIndicator.Working,
                )
            }
        }
    }
}

@Composable
private fun DiffFileCard(file: DiffFile, collapsed: Boolean, toggle: () -> Unit, ask: (Int?) -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    Column(Modifier.fillMaxWidth().clip(shape).background(Palette.canvas).border(1.dp, Palette.hairline, shape)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxWidth().heightIn(min = 44.dp).clickable(onClick = toggle).padding(horizontal = 12.dp),
        ) {
            Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(14.dp).rotate(if (collapsed) 0f else 90f))
            // A long path gives way in its folder, never in its name.
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.weight(1f)) {
                Text(
                    file.directory, style = uiMono(13f, FontWeight.Medium), color = Palette.faint,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                Text(
                    file.fileName, style = uiMono(13f, FontWeight.Medium), color = Palette.text,
                    maxLines = 1, softWrap = false, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                DiffStatusTag(file.status)
            }
            DiffCounts(file.additions, file.deletions, uiMono(13f))
        }
        if (!collapsed) {
            // A long file draws its first DiffFile.LINE_CAP lines until asked.
            var showAll by remember(file.id) { mutableStateOf(false) }
            Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
            val shown = if (showAll) file.lines else file.lines.take(DiffFile.LINE_CAP)
            val marks = remember(shown) { DiffEmphasis.ranges(shown) }
            shown.forEachIndexed { index, line -> DiffLineRow(line, marks[index].orEmpty(), ask) }
            if (shown.size < file.lines.size) {
                Box(
                    Modifier.fillMaxWidth().heightIn(min = Metrics.touchTarget).clickable(role = Role.Button) { showAll = true },
                    contentAlignment = Alignment.Center,
                ) { Text("Show all ${file.lines.size} lines", style = ui(13.5f, FontWeight.Medium), color = Palette.accent) }
            }
        }
    }
}

/**
 * One row of a diff: a hunk header, or a line with its number, its `+` or `−`, and its code.
 * Unchanged lines carry no mark, so the changes stand out. [marks] are the changed words of
 * an edited line ([DiffEmphasis]), as ranges of its code.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun DiffLineRow(line: DiffLine, marks: List<IntRange>, ask: (Int?) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val hunk = line.kind == DiffLine.Kind.Hunk
    val added = line.kind == DiffLine.Kind.Added
    val changed = added || line.kind == DiffLine.Kind.Removed
    val foreground = if (added) Palette.diffAddText else if (changed) Palette.diffDelText else Palette.text
    val background = if (added) Palette.diffAddFill else if (changed) Palette.diffDelFill else Color.Transparent
    val bar = if (added) Palette.diffAddBar else if (changed) Palette.diffDelBar else Color.Transparent
    val code = line.code
    Box {
        if (hunk) {
            val (range, named) = line.hunkParts
            // What git names for the hunk (a function, a heading) reads clearer than its range.
            Text(
                buildAnnotatedString {
                    withStyle(SpanStyle(color = Palette.faint)) { append(range) }
                    if (named.isNotEmpty()) withStyle(SpanStyle(color = Palette.diffHunkText)) { append("  $named") }
                },
                style = uiMono(11f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.fillMaxWidth().background(Palette.diffHunkFill)
                    .combinedClickable(onClick = {}, onLongClick = { menu = true })
                    .padding(horizontal = 12.dp, vertical = 4.dp),
            )
        } else Row(
            Modifier.fillMaxWidth().background(background)
                .drawBehind { drawRect(bar, size = Size(2.dp.toPx(), size.height)) }
                .combinedClickable(onClick = {}, onLongClick = { menu = true })
                .padding(top = 1.5.dp, bottom = 1.5.dp, end = 8.dp)
                .clearAndSetSemantics { contentDescription = (if (added) "Added: " else if (changed) "Removed: " else "") + code },
        ) {
            Text(
                line.number?.toString() ?: "", style = uiMono(11.5f), color = Palette.faint, textAlign = TextAlign.End,
                modifier = Modifier.width(32.dp),
            )
            Text(
                if (added) "+" else if (changed) "−" else "", style = uiMono(11.5f),
                color = if (added) Palette.success else Palette.danger, textAlign = TextAlign.Center, modifier = Modifier.width(16.dp),
            )
            Text(
                buildAnnotatedString {
                    append(code)
                    val tint = SpanStyle(background = if (added) Palette.diffAddWord else Palette.diffDelWord)
                    for (mark in marks) if (mark.last < code.length) addStyle(tint, mark.first, mark.last + 1)
                },
                style = uiMono(11.5f), color = foreground, modifier = Modifier.weight(1f),
            )
        }
        HalterioMenu(menu, { menu = false }) {
            MenuItem("Ask about this line", Icons.Rounded.ChatBubbleOutline) { menu = false; ask(line.number) }
            MenuItem("Copy", Icons.Rounded.ContentCopy) { menu = false; copy(context, code) }
        }
    }
}

/** New, Deleted or Renamed after a file's name; nothing for a plain edit. */
@Composable
private fun DiffStatusTag(status: DiffFile.Status) {
    val word = status.word ?: return
    val tone = when (status) {
        DiffFile.Status.Added -> Palette.success
        DiffFile.Status.Deleted -> Palette.danger
        else -> Palette.muted
    }
    Text(
        word, style = ui(11f, FontWeight.Medium), color = tone, maxLines = 1, softWrap = false,
        modifier = Modifier.padding(start = 8.dp).clip(RoundedCornerShape(5.dp)).background(tone.copy(alpha = 0.13f))
            .padding(horizontal = 6.dp, vertical = 2.dp),
    )
}

/** The share of additions and deletions, as one slim bar beside the counts. */
@Composable
private fun DiffStatBar(additions: Int, deletions: Int) {
    val total = additions + deletions
    if (total == 0) return
    Row(
        horizontalArrangement = Arrangement.spacedBy(1.dp),
        modifier = Modifier.width(36.dp).height(4.dp).clip(RoundedCornerShape(2.dp)),
    ) {
        if (additions > 0) Box(Modifier.weight(additions.toFloat()).height(4.dp).background(Palette.success))
        if (deletions > 0) Box(Modifier.weight(deletions.toFloat()).height(4.dp).background(Palette.danger))
    }
}

/** Nothing to show: says so, and what will show up here. */
@Composable
private fun ChangesEmpty() {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier.fillMaxWidth().padding(start = 24.dp, end = 24.dp, top = 40.dp),
    ) {
        Icon(Icons.Rounded.CheckCircleOutline, null, tint = Palette.faint, modifier = Modifier.size(28.dp))
        Text("No uncommitted changes", style = ui(15f, FontWeight.Medium), color = Palette.muted, modifier = Modifier.padding(top = 4.dp))
        Text("Edits the agent makes in this checkout show up here.", style = ui(13.5f), color = Palette.faint, textAlign = TextAlign.Center)
    }
}
