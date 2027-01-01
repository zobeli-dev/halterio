package dev.halterio.android.screens

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.CheckCircleOutline
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.GridView
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Pause
import androidx.compose.material.icons.rounded.PlayArrow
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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MarkdownBlocks
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ProviderBadge
import dev.halterio.android.design.SectionHeader
import dev.halterio.android.design.Type
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.link.ffi.HiveBugRow
import dev.halterio.android.link.ffi.HiveCrewRow
import dev.halterio.android.link.ffi.HiveDoneRow
import dev.halterio.android.link.ffi.HiveDot
import dev.halterio.android.link.ffi.HiveHomeFile
import dev.halterio.android.link.ffi.HiveNeed
import dev.halterio.android.link.ffi.HiveTimer
import dev.halterio.android.link.ffi.hiveCardNote
import dev.halterio.android.link.ffi.hiveDoneShown
import dev.halterio.android.link.ffi.hiveInConversation
import dev.halterio.android.link.ffi.hivePausedLine
import dev.halterio.android.link.ffi.hiveReachText
import dev.halterio.android.link.ffi.hiveTidyLine
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.Hive
import dev.halterio.android.link.ffi.HiveAnswer
import dev.halterio.android.model.HiveGreeting
import dev.halterio.android.model.HiveScheduleState
import dev.halterio.android.model.SideChats
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.answer
import dev.halterio.android.model.canSwitchTimers
import dev.halterio.android.model.hiveAnswer
import dev.halterio.android.model.hiveAway
import dev.halterio.android.model.hiveDone
import dev.halterio.android.model.hiveHostLine
import dev.halterio.android.model.hiveLine
import dev.halterio.android.model.hiveScheduleLine
import dev.halterio.android.model.loadHiveSchedule
import dev.halterio.android.model.setHivePaused
import dev.halterio.android.model.setHiveTimer
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.time.Instant

/** `0xAARRGGBB`, as `hiveFace` gives its tones. */
private fun argb(value: UInt) = Color(value.toLong().toInt())

fun hiveStatusColor(indicator: ChatIndicator): Color = when (indicator) {
    ChatIndicator.Working -> Palette.running
    ChatIndicator.AwaitingInput -> Palette.needsYou
    ChatIndicator.Errored -> Palette.danger
    ChatIndicator.Completed -> Palette.success
    ChatIndicator.Idle -> Palette.faint
}

/**
 * A bug's face (docs/design/hive.md §3): a 9 × 9 dot matrix seen from above,
 * in the species' own hue, on a tile of that hue. The dots and tones come
 * from `crates/mobile-link`'s `hiveFace`, the desktop's own table. The app
 * is dark only, so it wears the dark tones; `dark = false` gives the light
 * ones. Still: it never moves.
 */
@Composable
fun HiveFaceView(species: String, side: Dp, status: ChatIndicator? = null, dark: Boolean = true) {
    val face = Hive.face(species)
    val tones = if (dark) face.dark else face.light
    Box(Modifier.size(side).semantics { contentDescription = face.label }) {
        Box(
            Modifier.fillMaxSize().background(argb(tones.plate), RoundedCornerShape(side * 0.25f)),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(Modifier.size(side * 0.75f)) {
                val cells = face.cells.toInt()
                val pitch = size.minDimension / cells
                val radius = pitch * 0.75f / 2
                face.dots.forEachIndexed { index, dot ->
                    val color = when (dot) {
                        HiveDot.OFF -> return@forEachIndexed
                        HiveDot.BODY -> tones.body
                        HiveDot.DEEP -> tones.deep
                        HiveDot.LIMB -> tones.limb
                        HiveDot.GLOW -> tones.glow
                    }
                    val center = Offset((index % cells + 0.5f) * pitch, (index / cells + 0.5f) * pitch)
                    drawCircle(argb(color), radius, center)
                }
            }
        }
        if (status != null && status != ChatIndicator.Idle) {
            val dot = maxOf(7.dp, side * 0.2f)
            Box(
                Modifier.align(Alignment.BottomEnd).offset(2.dp, 2.dp).size(dot)
                    .background(hiveStatusColor(status), CircleShape).border(1.5.dp, Palette.canvas, CircleShape),
            )
        }
    }
}

/**
 * The Hive at the top of the Sessions list (docs/design/hive.md §4): each bug
 * with its face, name, age and one line, then its other conversations (H13)
 * and up to four of its crew under it, the ones that need the person first,
 * then "N more". A bug opens its session; a conversation opens as its own
 * session; a crew row opens that session on top of its bug. A long press on a
 * bug offers its Overview and Pause or Resume (H11).
 */
internal fun LazyListScope.hiveSection(rows: List<HiveBugRow>, expanded: Boolean, hasQuery: Boolean, toggle: () -> Unit) {
    item(key = "hive", contentType = "section") {
        val color = Palette.text.copy(alpha = 0.92f)
        if (hasQuery) {
            SectionHeader("Hive", rows.size, color)
        } else {
            Box(
                Modifier.fillMaxWidth().heightIn(min = Metrics.touchTarget)
                    .clickable(role = Role.Button, onClickLabel = if (expanded) "Collapse Hive" else "Expand Hive", onClick = toggle)
                    .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" },
                contentAlignment = Alignment.CenterEnd,
            ) {
                SectionHeader("Hive", rows.size, color)
                Icon(
                    Icons.Rounded.KeyboardArrowDown, null, tint = Palette.faint,
                    modifier = Modifier.padding(end = 20.dp, top = 8.dp).size(18.dp).rotate(if (expanded) 180f else 0f),
                )
            }
        }
    }
    if (expanded || hasQuery) {
        items(rows, key = { "hive:${it.id}" }, contentType = { "hive" }) { row ->
            BugRowView(row, hasQuery)
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun BugRowView(row: HiveBugRow, hasQuery: Boolean) {
    val app = LocalApp.current
    val workspace = app.workspace
    val online = workspace.thread(row.id)?.let { workspace.host(it.hostId) }?.link?.isOnline ?: true
    val line = workspace.hiveLine(row)
    var menu by remember { mutableStateOf(false) }
    Column(Modifier.padding(horizontal = 12.dp, vertical = 2.dp).alpha(if (online) 1f else 0.6f)) {
        Box {
            HalterioMenu(menu, { menu = false }) {
                MenuItem("Overview", Icons.Rounded.GridView) { menu = false; app.selectThread(row.id, showOverview = true) }
                MenuItem(
                    Hive.pauseLabel(row.paused), if (row.paused) Icons.Rounded.PlayArrow else Icons.Rounded.Pause,
                    enabled = row.id !in workspace.hivePausing,
                ) {
                    menu = false
                    workspace.hiveScope.launch { workspace.setHivePaused(row.id, !row.paused) }
                }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(Metrics.rowRadius))
                    .combinedClickable(
                        role = Role.Button, onClickLabel = "Open ${row.name}", onLongClickLabel = "More",
                        onLongClick = { menu = true }, onClick = { app.selectThread(row.id) },
                    )
                    .padding(horizontal = 14.dp, vertical = 10.dp),
            ) {
                HiveFaceView(row.species, 44.dp, Hive.faceStatus(row.status))
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(row.name, style = Type.rowTitle, color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                        Spacer(Modifier.size(6.dp))
                        Text(row.age, style = ui(12f), color = Palette.faint)
                    }
                    BugLine(line.attention, line.quiet)
                }
            }
        }
        for (conversation in row.threads) {
            androidx.compose.runtime.key("t-${conversation.id}") {
                HiveChildRow(conversation, hasQuery, row.name) { app.selectThread(conversation.id) }
            }
        }
        for (crew in row.crew) {
            androidx.compose.runtime.key(crew.id) { HiveChildRow(crew, hasQuery) { app.selectSideChat(crew.id, row.id) } }
        }
        if (row.more > 0u) {
            Text(
                "${row.more} more", style = ui(13f), color = Palette.faint,
                modifier = Modifier.fillMaxWidth().heightIn(min = Metrics.touchTarget).clip(RoundedCornerShape(10.dp))
                    .clickable(role = Role.Button, onClickLabel = "Open ${row.name}’s overview") { app.selectThread(row.id, showOverview = true) }
                    .padding(start = 70.dp, top = 8.dp),
            )
        }
        if (row.crew.isNotEmpty() || row.threads.isNotEmpty()) Spacer(Modifier.size(6.dp))
    }
    // A Pause or Resume from the row that failed (in the Overview, it shows there).
    val error = workspace.hiveErrors[row.id]
    if (error != null && app.hiveOverview != row.id) {
        AlertDialog(
            onDismissRequest = { workspace.hiveErrors = workspace.hiveErrors - row.id },
            title = { Text(error, style = ui(16f, FontWeight.SemiBold)) },
            confirmButton = { TextButton({ workspace.hiveErrors = workspace.hiveErrors - row.id }) { Text("OK", color = Palette.text) } },
            containerColor = Palette.panel,
        )
    }
}

/** "1 needs you · 3 running": what needs the person in its colour, the rest muted. */
@Composable
fun BugLine(attention: String?, quiet: String?) {
    if (LocalDensity.current.fontScale > 1.3f) {
        Column {
            attention?.let { Text(it, style = ui(13.5f), color = Palette.needsYou) }
            quiet?.let { Text(it, style = ui(13.5f), color = Palette.muted, maxLines = 2, overflow = TextOverflow.Ellipsis) }
        }
    } else {
        Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            attention?.let { Text(it, style = ui(13.5f), color = Palette.needsYou, maxLines = 1) }
            if (attention != null && quiet != null) Text("·", style = ui(13.5f), color = Palette.faint)
            quiet?.let { Text(it, style = ui(13.5f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
    }
}

/** At large font sizes the status gets its own line, including on a tablet's narrow sidebar. */
@Composable
private fun HiveChildRow(row: HiveCrewRow, hasQuery: Boolean, conversationWith: String? = null, onOpen: () -> Unit) {
    val stack = LocalDensity.current.fontScale > 1.3f
    val color = hiveStatusColor(SideChats.indicator(row.status))
    val titleColor = Palette.text.copy(alpha = if (conversationWith != null) 0.86f else 0.78f)
    val statusColor = if (row.word == null) Palette.faint else color
    val indent = if (stack) 24.dp else if (conversationWith != null) 67.dp else 70.dp
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(9.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = Metrics.touchTarget).clip(RoundedCornerShape(10.dp))
            .clickable(role = Role.Button, onClickLabel = "Open ${row.title}", onClick = onOpen)
            .semantics { if (conversationWith != null) stateDescription = "A conversation with $conversationWith" }
            .padding(start = indent, end = 14.dp),
    ) {
        if (conversationWith != null) {
            Icon(Icons.Rounded.ChatBubbleOutline, null, tint = color, modifier = Modifier.size(12.dp))
        } else {
            Box(Modifier.size(6.dp).background(color, CircleShape))
        }
        if (stack) {
            Column(Modifier.weight(1f).padding(vertical = 6.dp)) {
                Text(row.title, style = ui(14f), color = titleColor, maxLines = 3, overflow = TextOverflow.Ellipsis)
                Text(row.word ?: row.age, style = ui(12.5f), color = statusColor)
            }
        } else {
            Text(
                row.title, style = ui(14f), color = titleColor, maxLines = if (hasQuery) 2 else 1,
                overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            Text(row.word ?: row.age, style = ui(12.5f), color = statusColor)
        }
    }
}

/**
 * A bug's face and name over its session while there is nothing in it to
 * read (desktop `render_hive_greeting`): "Setting up <name>…" while its first
 * turn answers the kickoff Halterio sent it, else a line on what to do.
 */
@Composable
fun HiveGreetingView(species: String, name: String, greeting: HiveGreeting, modifier: Modifier = Modifier) {
    Column(
        modifier.fillMaxSize().background(Palette.canvas).padding(horizontal = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterVertically),
    ) {
        HiveFaceView(species, 112.dp)
        Text(name, style = ui(22f, FontWeight.SemiBold), color = Palette.text, textAlign = TextAlign.Center)
        when (greeting) {
            HiveGreeting.SettingUp -> Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(14.dp))
                Text("Setting up $name…", style = ui(15f), color = Palette.muted)
            }
            HiveGreeting.Untouched -> Text(
                "Tell it what it’s for. The sessions it starts become its crew.",
                style = ui(15f), color = Palette.muted, textAlign = TextAlign.Center,
            )
        }
    }
}

/**
 * A bug's Overview (docs/design/hive.md §6), as a sheet over its session: who
 * it is and where it lives, whether it is paused, what needs the person (with
 * answers to tap, H10), its other conversations (H13), its crew, what its crew
 * finished (H9), its timers (H8), and the files in its home on its computer
 * (`HiveFiles`). A crew row opens that session on top of the bug; a
 * conversation opens as its own session; a file opens whole, with the way
 * back. The phone shows and answers; it makes and edits nothing of the bug.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HiveOverviewSheet(
    bugId: String,
    onDismiss: () -> Unit,
    onOpenConversation: (String) -> Unit = {},
    onOpenCrew: (String) -> Unit,
) {
    val workspace = LocalApp.current.workspace
    val state = rememberModalBottomSheetState()
    val scope = rememberCoroutineScope()
    var file by remember { mutableStateOf<HiveHomeFile?>(null) }
    LaunchedEffect(bugId) {
        // Read again while it is on screen, like the desktop pane: the home every 8 s, the timers every 32 s.
        var round = 0
        while (true) {
            workspace.loadHiveHome(bugId)
            if (round % 4 == 0) workspace.loadHiveSchedule(bugId)
            round += 1
            delay(8_000)
        }
    }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = state,
        containerColor = Palette.panel,
        shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius),
    ) {
        val open = file
        val row = workspace.hiveRow(bugId)
        Box(Modifier.navigationBarsPadding()) {
            when {
                open != null -> HiveFileView(bugId, open) { file = null }
                row == null -> Text(
                    "This session isn’t a bug any more.", style = ui(15f), color = Palette.muted,
                    modifier = Modifier.padding(24.dp),
                )
                else -> OverviewContent(
                    row,
                    onOpenFile = { file = it },
                    onOpenConversation = { conversation ->
                        scope.launch { state.hide() }.invokeOnCompletion { onDismiss(); onOpenConversation(conversation) }
                    },
                ) { child ->
                    scope.launch { state.hide() }.invokeOnCompletion { onDismiss(); onOpenCrew(child) }
                }
            }
        }
    }
}

@Composable
private fun OverviewContent(
    row: HiveBugRow,
    onOpenFile: (HiveHomeFile) -> Unit,
    onOpenConversation: (String) -> Unit,
    onOpenCrew: (String) -> Unit,
) {
    val workspace = LocalApp.current.workspace
    val needsYou = row.needsYouIds.mapNotNull(workspace::thread)
    val crew = row.crewIds.mapNotNull(workspace::thread)
    val conversations = row.threadIds.mapNotNull(workspace::thread)
    val bugWaits = workspace.thread(row.id)?.indicator == ChatIndicator.AwaitingInput
    val home = workspace.hiveHomes[row.id]
    val error = workspace.hiveHomeErrors[row.id]
    val actionError = workspace.hiveErrors[row.id]
    val done = workspace.hiveDone(row.id)
    var doneOpen by remember(row.id) { mutableStateOf(false) }
    val schedule = workspace.hiveSchedules[row.id] ?: HiveScheduleState.Reading
    /** "· in “Morning check”" for a crew session one of the bug's other conversations started. */
    fun conversationTitle(child: ThreadSummary): String? {
        val parent = child.parentId?.takeIf { it != row.id } ?: return null
        return workspace.thread(parent)?.let { hiveInConversation(it.title) }
    }
    LazyColumn(
        contentPadding = PaddingValues(start = 18.dp, end = 18.dp, bottom = 24.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        item(key = "who") { OverviewHeader(row, crew.size) }
        if (actionError != null) {
            item(key = "error") { Text(actionError, style = ui(14f), color = Palette.danger, modifier = Modifier.fillMaxWidth()) }
        }
        if (row.paused) item(key = "paused") { PausedCard(row) }
        if (row.needs.isNotEmpty() || needsYou.isNotEmpty()) {
            item(key = "needs-you") { GroupTitle("Needs you") }
            // The digest's lines first (H3b); one that names a crew session stands for it and opens it;
            // one another conversation listed opens that conversation.
            items(row.needs.withIndex().toList(), key = { "d-${it.index}" }) { (_, need) ->
                NeedRow(row.id, need, bugWaits, onOpenConversation, onOpenCrew)
            }
            items(needsYou, key = { "n-${it.id}" }) { child ->
                OverviewCrewRow(child, urgent = true, conversation = conversationTitle(child)) { onOpenCrew(child.id) }
            }
        }
        if (conversations.isNotEmpty()) {
            item(key = "conversations") { GroupTitle("Conversations", conversations.size) }
            items(conversations, key = { "t-${it.id}" }) { conversation ->
                OverviewConversationRow(conversation) { onOpenConversation(conversation.id) }
            }
        }
        item(key = "crew") { GroupTitle("Crew") }
        if (crew.isEmpty()) {
            item(key = "no-crew") { Text("No crew yet. The sessions it starts join it here.", style = ui(14f), color = Palette.muted) }
        }
        items(crew, key = { "c-${it.id}" }) { child ->
            OverviewCrewRow(child, urgent = false, conversation = conversationTitle(child)) { onOpenCrew(child.id) }
        }
        // Done (H9): settled crew, newest first; five, then "Show N more".
        if (done.isNotEmpty()) {
            val limit = hiveDoneShown().toInt()
            val shown = if (doneOpen) done.size else minOf(done.size, limit)
            item(key = "done") { GroupTitle("Done", done.size) }
            items(done.take(shown), key = { "x-${it.id}" }) { doneRow -> DoneRowView(doneRow) { onOpenCrew(doneRow.id) } }
            if (done.size > limit) {
                item(key = "done-more") {
                    Text(
                        if (doneOpen) "Show fewer" else "Show ${done.size - shown} more",
                        style = ui(13.5f, FontWeight.Medium), color = Palette.muted,
                        modifier = Modifier.heightIn(min = Metrics.minTarget).clip(RoundedCornerShape(10.dp))
                            .clickable(role = Role.Button) { doneOpen = !doneOpen }.padding(vertical = 12.dp),
                    )
                }
            }
        }
        // Schedule (H8): the timers that message the bug, read from its computer. The switch only where the pairing allows it (`admin`).
        item(key = "schedule") { GroupTitle("Schedule", (schedule as? HiveScheduleState.Loaded)?.schedule?.timers?.size ?: 0) }
        if (schedule is HiveScheduleState.Loaded) {
            val canSwitch = workspace.canSwitchTimers(row.id)
            items(schedule.schedule.timers, key = { "s-${it.id}" }) { timer ->
                TimerRowView(timer, canSwitch, workspace.hiveTimerFlips[timer.id] ?: timer.on) { on ->
                    workspace.hiveScope.launch { workspace.setHiveTimer(row.id, timer, on) }
                }
            }
            items(schedule.schedule.waiting.withIndex().toList(), key = { "w-${it.index}" }) { (_, name) -> WaitingTimerRow(name) }
        }
        workspace.hiveScheduleLine(row.id)?.let { line ->
            item(key = "schedule-line") { Text(line, style = ui(14f), color = Palette.muted) }
        }
        item(key = "files") { GroupTitle("Hive’s mind") }
        when {
            home != null && home.files.isEmpty() -> item(key = "no-files") {
                Text("Nothing yet. Its rules, crew rules, notes and the crew’s reports land here.", style = ui(14f), color = Palette.muted)
            }
            home != null -> items(home.files, key = { "f-${it.name}" }) { file -> FileCard(file) { onOpenFile(file) } }
            error != null -> item(key = "files-error") { Text(error, style = ui(14f), color = Palette.danger) }
            else -> item(key = "files-loading") {
                Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                    CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
                }
            }
        }
    }
}

/** Who it is: its face, name, what it is for (H6), its kind and crew, and where it lives; Pause or Resume behind the menu. */
@Composable
private fun OverviewHeader(row: HiveBugRow, crewCount: Int) {
    val workspace = LocalApp.current.workspace
    val face = Hive.face(row.species)
    val away = workspace.hiveAway(row.id)
    var menu by remember { mutableStateOf(false) }
    Row(
        verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(14.dp),
        modifier = Modifier.padding(top = 8.dp, bottom = 10.dp),
    ) {
        HiveFaceView(row.species, 56.dp, Hive.faceStatus(row.status))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(row.name, style = ui(19f, FontWeight.SemiBold), color = Palette.text, maxLines = 2)
            row.purpose?.let { purpose ->
                Text(
                    purpose, style = ui(14f), color = Palette.text.copy(alpha = 0.86f), maxLines = 2, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { contentDescription = "For: $purpose" },
                )
            }
            Text("${face.label} · ${Hive.crewSize(crewCount)}", style = ui(14f), color = Palette.muted)
            workspace.hiveHostLine(row)?.let { Text(it, style = ui(13f), color = Palette.faint, maxLines = 2) }
            away?.let { Text(hiveReachText(it.reach), style = ui(13f), color = Palette.faint) }
        }
        Box {
            Box(
                Modifier.size(Metrics.minTarget).clip(CircleShape)
                    .clickable(role = Role.Button, onClickLabel = "Actions for ${row.name}") { menu = true },
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Rounded.MoreHoriz, "Actions for ${row.name}", tint = Palette.muted, modifier = Modifier.size(20.dp)) }
            HalterioMenu(menu, { menu = false }) {
                MenuItem(
                    Hive.pauseLabel(row.paused), if (row.paused) Icons.Rounded.PlayArrow else Icons.Rounded.Pause,
                    enabled = row.id !in workspace.hivePausing,
                ) {
                    menu = false
                    workspace.hiveScope.launch { workspace.setHivePaused(row.id, !row.paused) }
                }
            }
        }
    }
}

/** While it is paused (H11): its line, what that means, and Resume. */
@Composable
private fun PausedCard(row: HiveBugRow) {
    val workspace = LocalApp.current.workspace
    val shape = RoundedCornerShape(14.dp)
    val pausing = row.id in workspace.hivePausing
    Column(
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth().background(Palette.selected, shape).padding(12.dp),
    ) {
        Text(hivePausedLine(row.held), style = ui(15f, FontWeight.SemiBold), color = Palette.text)
        Text(Hive.PAUSED_EXPLANATION, style = ui(13.5f), color = Palette.muted)
        val button = RoundedCornerShape(10.dp)
        Text(
            "Resume", style = ui(14f, FontWeight.SemiBold), color = Palette.accent,
            modifier = Modifier.alpha(if (pausing) 0.45f else 1f).heightIn(min = 36.dp).clip(button)
                .border(1.dp, Palette.accent.copy(alpha = 0.5f), button)
                .clickable(enabled = !pausing, role = Role.Button) { workspace.hiveScope.launch { workspace.setHivePaused(row.id, false) } }
                .padding(horizontal = 14.dp, vertical = 9.dp),
        )
    }
}

/** A "Needs you" line of the digest, with its answers when it offers some (H10). */
@Composable
private fun NeedRow(
    bugId: String,
    need: HiveNeed,
    bugWaits: Boolean,
    onOpenConversation: (String) -> Unit,
    onOpenCrew: (String) -> Unit,
) {
    val workspace = LocalApp.current.workspace
    val thread = need.threadId
    if (thread != null) {
        // Another conversation's question opens it; its answers stay in its words.
        val title = workspace.thread(thread)?.title ?: Hive.NEW_CONVERSATION
        DigestNeedRow(need.text, hiveInConversation(title)) { onOpenConversation(thread) }
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        DigestNeedRow(need.text, null, need.crewId?.let { crew -> { onOpenCrew(crew) } })
        if (need.choices.isNotEmpty()) {
            AnswerButtons(need.choices, workspace.hiveAnswer(bugId, need), bugWaits) { choice ->
                workspace.hiveScope.launch { workspace.answer(bugId, need, choice) }
            }
        }
    }
}

/** A "Needs you" line of the bug's digest. */
@Composable
private fun DigestNeedRow(
    text: String,
    /** "· in “Morning check”" for a line another conversation listed. */
    suffix: String?,
    onOpen: (() -> Unit)?,
) {
    val shape = RoundedCornerShape(14.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(shape)
            .background(Palette.requestFill, shape).border(1.dp, Palette.requestEdge, shape)
            .then(if (onOpen != null) Modifier.clickable(role = Role.Button, onClickLabel = "Open", onClick = onOpen) else Modifier)
            .padding(12.dp),
    ) {
        Box(Modifier.size(7.dp).background(Palette.needsYou, CircleShape))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(text, style = ui(14.5f), color = Palette.text)
            suffix?.let { Text(it, style = ui(12.5f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        if (onOpen != null) Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(16.dp))
    }
}

/**
 * The answers a "Needs you" line offers (H10), as buttons under it. A tap
 * sends the bug the line and the answer, once; the chosen one stays filled,
 * the others go quiet. While the bug itself waits on an answer, they take no
 * tap.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AnswerButtons(choices: List<String>, answered: HiveAnswer?, bugWaits: Boolean, onSend: (String) -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.padding(start = 17.dp, bottom = 4.dp)) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            for (choice in choices) {
                val chosen = answered?.choice == choice
                val enabled = answered == null && !bugWaits
                val quiet = (answered != null && !chosen) || (answered == null && bugWaits)
                Text(
                    choice, style = ui(14f, FontWeight.Medium), color = if (chosen) Palette.onPlate else Palette.text, maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.alpha(if (quiet) 0.45f else 1f).heightIn(min = 34.dp).clip(CircleShape)
                        .background(if (chosen) Palette.plate else Palette.selected, CircleShape)
                        .border(1.dp, Palette.edge, CircleShape)
                        .clickable(enabled = enabled, role = Role.Button) { onSend(choice) }
                        .semantics { selected = chosen }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }
        if (answered != null) {
            Text("Sent: ${answered.choice}", style = ui(12.5f), color = Palette.faint)
        } else if (bugWaits) {
            Text("Answer its question first", style = ui(12.5f), color = Palette.faint)
        }
    }
}

@Composable
private fun GroupTitle(title: String, count: Int = 0) {
    Row(
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier.padding(top = 12.dp).semantics(mergeDescendants = true) { heading() },
    ) {
        Text(title.uppercase(), style = Type.sectionLabel, color = Palette.muted)
        if (count > 0) Text("$count", style = Type.sectionLabel, color = Palette.faint)
    }
}

/** The pill a crew or conversation row wears for its status, or its age. */
@Composable
private fun StatusWord(child: ThreadSummary) {
    val word = Hive.word(child.indicator)
    if (word != null) {
        val color = hiveStatusColor(child.indicator)
        Text(
            word, style = ui(11.5f, FontWeight.SemiBold), color = color, maxLines = 1,
            modifier = Modifier.background(color.copy(alpha = 0.14f), RoundedCornerShape(9.dp)).padding(horizontal = 7.dp, vertical = 2.dp),
        )
    } else {
        Text(Formatting.age(child.updatedAt), style = uiMono(12f), color = Palette.faint)
    }
}

/** One of the bug's other conversations (H13): it opens as its own session. */
@Composable
private fun OverviewConversationRow(conversation: ThreadSummary, onOpen: () -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp).clip(shape).background(Palette.canvas, shape)
            .clickable(role = Role.Button, onClickLabel = "Open", onClick = onOpen)
            .padding(horizontal = 12.dp),
    ) {
        Box(Modifier.width(22.dp), contentAlignment = Alignment.Center) {
            Icon(Icons.Rounded.ChatBubbleOutline, null, tint = hiveStatusColor(conversation.indicator), modifier = Modifier.size(15.dp))
        }
        Text(
            conversation.title.ifEmpty { Hive.NEW_CONVERSATION }, style = ui(15f, FontWeight.Medium), color = Palette.text,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        StatusWord(conversation)
        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(16.dp))
    }
}

/** A settled crew session (H9): its title, the first line of its report (or "No report kept"), its pull request and when it finished. */
@Composable
private fun DoneRowView(row: HiveDoneRow, onOpen: () -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    Column(
        verticalArrangement = Arrangement.spacedBy(4.dp),
        modifier = Modifier.fillMaxWidth().clip(shape).background(Palette.canvas, shape)
            .clickable(role = Role.Button, onClickLabel = "Open ${row.title}", onClick = onOpen)
            .padding(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Icon(Icons.Rounded.CheckCircleOutline, null, tint = Palette.success, modifier = Modifier.size(14.dp))
            Text(row.title, style = ui(15f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Text(row.age, style = uiMono(12f), color = Palette.faint)
        }
        Text(
            row.line ?: "No report kept", style = ui(13.5f), color = if (row.line == null) Palette.faint else Palette.muted,
            maxLines = 2, overflow = TextOverflow.Ellipsis,
        )
        row.pullRequestLabel?.let { label ->
            // Shown, not linked: it came from a report an agent wrote.
            Row(
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.background(Palette.selected, CircleShape).padding(horizontal = 8.dp, vertical = 3.dp),
            ) {
                Icon(Icons.AutoMirrored.Rounded.CallSplit, null, tint = Palette.muted, modifier = Modifier.size(12.dp))
                Text(label, style = uiMono(12f), color = Palette.muted)
            }
        }
    }
}

/** One timer (H8): its name, when it fires, what it does next, and its switch, or "On" where the phone may not switch it. */
@Composable
private fun TimerRowView(timer: HiveTimer, canSwitch: Boolean, on: Boolean, onFlip: (Boolean) -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().background(Palette.canvas, shape).padding(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(timer.name, style = ui(15f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(timer.`when`, style = ui(13f), color = Palette.muted, maxLines = 2)
            Text(timer.line, style = ui(13f), color = if (timer.problem) Palette.danger else Palette.faint, maxLines = 2)
        }
        if (canSwitch) {
            Switch(
                on, onFlip,
                colors = SwitchDefaults.colors(checkedTrackColor = Palette.accent, checkedThumbColor = Color.White),
                modifier = Modifier.semantics { contentDescription = if (on) "Turn off ${timer.name}" else "Turn on ${timer.name}" },
            )
        } else if (on) {
            // Off, paused or stopped: its line already says so.
            Text("On", style = ui(13f, FontWeight.Medium), color = Palette.text)
        }
    }
}

/** A timer the bug proposed, waiting for the person on the desktop. */
@Composable
private fun WaitingTimerRow(name: String) {
    val shape = RoundedCornerShape(14.dp)
    Column(
        verticalArrangement = Arrangement.spacedBy(3.dp),
        modifier = Modifier.fillMaxWidth().background(Palette.canvas, shape).padding(12.dp),
    ) {
        Text(name, style = ui(15f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Text("Waiting for your approval", style = ui(13f), color = Palette.needsYou)
    }
}

/**
 * A crew row; a long press offers what the desktop's crew menu does that a
 * phone can (H3b): open it, stop it while it runs, settle it.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun OverviewCrewRow(
    child: ThreadSummary,
    urgent: Boolean,
    /** "· in “Morning check”" when one of the bug's other conversations started it (H13). */
    conversation: String? = null,
    onOpen: () -> Unit,
) {
    val workspace = LocalApp.current.workspace
    val shape = RoundedCornerShape(14.dp)
    var menu by remember { mutableStateOf(false) }
    Box {
        HalterioMenu(menu, { menu = false }) {
            MenuItem("Open") { menu = false; onOpen() }
            if (child.indicator == ChatIndicator.Working) MenuItem("Stop") { menu = false; workspace.stop(child.id) }
            MenuItem("Settle") { menu = false; workspace.archive(child.id) }
        }
        CrewRowBody(child, urgent, conversation, shape, onOpen = onOpen, onMenu = { menu = true })
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CrewRowBody(child: ThreadSummary, urgent: Boolean, conversation: String?, shape: RoundedCornerShape, onOpen: () -> Unit, onMenu: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 54.dp).clip(shape)
            .background(if (urgent) Palette.requestFill else Palette.canvas, shape)
            .then(if (urgent) Modifier.border(1.dp, Palette.requestEdge, shape) else Modifier)
            .combinedClickable(role = Role.Button, onClickLabel = "Open", onLongClickLabel = "More", onLongClick = onMenu, onClick = onOpen)
            .padding(horizontal = 12.dp, vertical = 8.dp),
    ) {
        ProviderBadge(child.model.harness)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Text(child.title, style = ui(15f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            conversation?.let { Text(it, style = ui(12.5f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            if (urgent) sideChatPreview(child)?.let { Text(it, style = ui(13f), color = Palette.muted, maxLines = 2, overflow = TextOverflow.Ellipsis) }
        }
        StatusWord(child)
        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(16.dp))
    }
}

/** A file of the bug's home: its name, kind and age ("playbook · 2d"), and how it starts; a tidied `NOTES.md` says so first (H14). */
@Composable
private fun FileCard(file: HiveHomeFile, onOpen: () -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    val now = Instant.now().toEpochMilli()
    val note = hiveCardNote(file, now, Hive.utcOffsetMinutes)
    val tidied = hiveTidyLine(file, now, Hive.utcOffsetMinutes)
    Column(
        verticalArrangement = Arrangement.spacedBy(5.dp),
        modifier = Modifier.fillMaxWidth().clip(shape).background(Palette.canvas, shape)
            .clickable(role = Role.Button, onClickLabel = "Open ${file.title}", onClick = onOpen)
            .padding(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(file.title, style = ui(15f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            if (note.isNotEmpty()) Text(note, style = uiMono(12f), color = Palette.faint, maxLines = 1)
        }
        tidied?.let { Text(it, style = ui(13.5f, FontWeight.Medium), color = Palette.muted) }
        if (file.preview.isNotEmpty()) {
            Text(file.preview, style = ui(13.5f), color = Palette.muted, maxLines = if (file.tidied == null) 3 else 2, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** One file of a bug's home, whole, drawn as Markdown like the desktop's. */
@Composable
private fun HiveFileView(bugId: String, file: HiveHomeFile, onBack: () -> Unit) {
    val workspace = LocalApp.current.workspace
    var content by remember(file.name) { mutableStateOf<String?>(null) }
    var error by remember(file.name) { mutableStateOf<String?>(null) }
    LaunchedEffect(file.name) {
        try {
            content = workspace.hiveFile(bugId, file.name).content
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (failure: Exception) {
            error = failure.message ?: "Couldn’t read ${file.title}."
        }
    }
    Column(Modifier.fillMaxWidth()) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(horizontal = 6.dp).heightIn(min = Metrics.minTarget),
        ) {
            Box(
                Modifier.size(Metrics.minTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = "Back", onClick = onBack),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.AutoMirrored.Rounded.ArrowBack, "Back", tint = Palette.text) }
            Text(file.title, style = ui(17f, FontWeight.SemiBold), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Box(Modifier.fillMaxWidth().heightIn(max = 560.dp).verticalScroll(rememberScrollState()).padding(18.dp)) {
            val text = content
            when {
                // Drawn as the transcript draws Markdown (H3b).
                text != null -> MarkdownBlocks(text, bodySize = 15f)
                error != null -> Text(error ?: "", style = ui(14f), color = Palette.danger)
                else -> CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
            }
        }
    }
}
