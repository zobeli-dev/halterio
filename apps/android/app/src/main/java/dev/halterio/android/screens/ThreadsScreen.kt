package dev.halterio.android.screens

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Sort
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Restore
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.WbSunny
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.material3.rememberSwipeToDismissBoxState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.halterio.android.R
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Chevron
import dev.halterio.android.design.GlassIconButton
import dev.halterio.android.design.GlassPill
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ScreenTitle
import dev.halterio.android.design.SectionHeader
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.ui
import dev.halterio.android.model.AttentionGroup
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.EmptySessions
import dev.halterio.android.model.Organization
import dev.halterio.android.model.Snooze
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.emptySessions
import dev.halterio.android.wallpaper.HeroScrim
import dev.halterio.android.wallpaper.WallpaperHero
import java.time.Instant

@Composable
fun ThreadsScreen() {
    val app = LocalApp.current
    val workspace = app.workspace
    var selectedHostId by rememberSaveable { mutableStateOf<String?>(null) }
    // A forgotten computer leaves the menu and the filter together. An offline one can still have saved sessions.
    val hostFilter = selectedHostId?.let { workspace.host(it)?.id }
    LaunchedEffect(selectedHostId, hostFilter) {
        if (hostFilter == null) selectedHostId = null
    }
    var organization by rememberSaveable { mutableStateOf(Organization.Attention) }
    // `-screen snoozed`: a search that reaches the Snoozed shelf, open.
    val snoozedCapture = app.options.screen == "snoozed"
    var search by rememberSaveable { mutableStateOf(if (snoozedCapture) "review" else "") }
    var searching by rememberSaveable { mutableStateOf(snoozedCapture) }
    val hasQuery = search.isNotBlank()
    var showHive by rememberSaveable { mutableStateOf(true) }
    var showSettled by rememberSaveable { mutableStateOf(false) }
    var showSnoozed by rememberSaveable { mutableStateOf(false) }
    var settledLimit by rememberSaveable { mutableIntStateOf(50) }

    // Recomputed when what they read changes, not on every recomposition
    // (they cross into Rust: side chat families, the Hive, snoozes).
    val sections by remember(organization, hostFilter, search) { derivedStateOf { workspace.sections(organization, hostFilter, search) } }
    val settled by remember(hostFilter, search) { derivedStateOf { workspace.settled(hostFilter, search) } }
    val snoozed by remember(hostFilter, search) { derivedStateOf { workspace.snoozed(hostFilter, search) } }
    val hive by remember(hostFilter, search) { derivedStateOf { workspace.hiveSection(hostFilter, search) } }
    val showHost = workspace.hosts.size > 1 && hostFilter == null

    // Lazy: only the rows on screen are composed (each has a swipe box).
    TabRootList(heroHeight = 420.dp) {
        item(key = "header", contentType = "header") {
            Column {
                Header(hostFilter, { selectedHostId = it }, organization, { organization = it }, searching) {
                    searching = !searching
                    if (!searching) search = ""
                }
                AnimatedVisibility(searching) { SearchField(search) { search = it } }
                ScreenTitle("Sessions")
            }
        }
        if (hive.isNotEmpty()) hiveSection(hive, showHive, hasQuery) { showHive = !showHive }
        sections.forEachIndexed { offset, section ->
            item(key = "section:${section.id}", contentType = "section") {
                SectionHeader(section.title, section.threads.size, if (offset == 0 && hive.isEmpty()) Palette.text.copy(alpha = 0.92f) else Palette.muted)
            }
            items(section.threads, key = { "thread:${it.id}" }, contentType = { "thread" }) { thread ->
                Box(Modifier.padding(bottom = 6.dp)) {
                    SwipeRow(
                        thread,
                        trailingLabel = "Settle", trailingIcon = Icons.Rounded.CheckCircle,
                        onTrailing = { workspace.archive(thread.id) },
                        onLeading = if (thread.indicator == ChatIndicator.Completed) ({ workspace.markSeen(thread.id) }) else null,
                    ) {
                        ThreadRow(thread, showHost, card = section.group == AttentionGroup.NeedsYou)
                    }
                }
            }
        }
        if (snoozed.isNotEmpty()) {
            // Above Settled, closed by default; each row says when it comes back.
            item(key = "snoozed", contentType = "shelf") { ShelfHeader("Snoozed", snoozed.size, showSnoozed, hasQuery) { showSnoozed = !showSnoozed } }
            if (showSnoozed || hasQuery) {
                items(snoozed, key = { "snoozed:${it.id}" }, contentType = { "thread" }) { row ->
                    Box(Modifier.padding(bottom = 2.dp)) {
                        SwipeRow(row.thread, "Wake", Icons.Rounded.WbSunny, onTrailing = { workspace.wake(row.id) }) {
                            Box(Modifier.alpha(0.8f)) {
                                // Against the time of drawing: `clock` only moves when a snooze changes or ends.
                                ThreadRow(row.thread, showHost, card = false, corner = Snooze.wakeLabel(row.until, Instant.now()))
                            }
                        }
                    }
                }
            }
        }
        if (settled.isNotEmpty()) {
            item(key = "settled", contentType = "shelf") { ShelfHeader("Settled", settled.size, showSettled, hasQuery) { showSettled = !showSettled } }
            if (showSettled || hasQuery) {
                items(settled.take(settledLimit), key = { "settled:${it.id}" }, contentType = { "thread" }) { thread ->
                    Box(Modifier.padding(bottom = 2.dp)) {
                        SwipeRow(thread, "Restore", Icons.Rounded.Restore, onTrailing = { workspace.restore(thread.id) }) {
                            Box(Modifier.alpha(0.8f)) { ThreadRow(thread, showHost, card = false) }
                        }
                    }
                }
                if (settled.size > settledLimit) {
                    item(key = "settled-more") {
                        Box(Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
                            CapsuleButton("Show ${minOf(50, settled.size - settledLimit)} more", { settledLimit += 50 })
                        }
                    }
                }
            }
        }
        if (sections.isEmpty() && settled.isEmpty() && hive.isEmpty() && snoozed.isEmpty()) {
            item(key = "empty") {
                EmptyThreads(hasHost = hostFilter != null, hasQuery = hasQuery) {
                    selectedHostId = null
                    search = ""
                    searching = false
                }
            }
        }
    }
}

@Composable
private fun Header(
    hostFilter: String?,
    setHostFilter: (String?) -> Unit,
    organization: Organization,
    setOrganization: (Organization) -> Unit,
    searching: Boolean,
    toggleSearch: () -> Unit,
) {
    val workspace = LocalApp.current.workspace
    var filterMenu by remember { mutableStateOf(false) }
    var organizeMenu by remember { mutableStateOf(false) }
    val online = if (hostFilter == null) workspace.hosts.any { it.link.isOnline } else workspace.host(hostFilter)?.link?.isOnline ?: false
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f)) {
            GlassPill(Modifier.clip(CircleShape).clickable(role = Role.Button, onClickLabel = "Computer filter") { filterMenu = true }) {
                Box(Modifier.size(6.dp).background(if (online) Palette.success else Palette.faint, CircleShape))
                Text(
                    hostFilter?.let { workspace.host(it)?.name } ?: "All computers", style = ui(14f, FontWeight.Medium), color = Palette.text,
                    maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                if (workspace.isUpdating(hostFilter)) Text("Updating…", style = ui(14f, FontWeight.Medium), color = Palette.muted, maxLines = 1)
                Chevron()
            }
            HalterioMenu(filterMenu, { filterMenu = false }) {
                MenuItem("All computers", checked = hostFilter == null) { filterMenu = false; setHostFilter(null) }
                for (host in workspace.hosts) {
                    MenuItem(host.name, checked = hostFilter == host.id) { filterMenu = false; setHostFilter(host.id) }
                }
            }
        }
        GlassIconButton(
            if (searching) Icons.Rounded.Close else Icons.Rounded.Search,
            if (searching) "Close search" else "Search", modifier = Modifier.size(Metrics.touchTarget), onClick = toggleSearch,
        )
        Box {
            GlassIconButton(Icons.AutoMirrored.Rounded.Sort, "View options", modifier = Modifier.size(Metrics.touchTarget)) { organizeMenu = true }
            HalterioMenu(organizeMenu, { organizeMenu = false }) {
                for (option in Organization.entries) {
                    MenuItem(option.label, checked = option == organization) { organizeMenu = false; setOrganization(option) }
                }
            }
        }
    }
}

@Composable
private fun SearchField(search: String, onChange: (String) -> Unit) {
    val focus = remember { FocusRequester() }
    val focusManager = LocalFocusManager.current
    LaunchedEffect(Unit) { focus.requestFocus() }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp).fillMaxWidth()
            .matteGlass(GlassTint.OverArt, RoundedCornerShape(14.dp)).padding(start = 14.dp, end = if (search.isEmpty()) 14.dp else 0.dp),
    ) {
        Icon(Icons.Rounded.Search, null, tint = Palette.muted, modifier = Modifier.size(18.dp))
        BasicTextField(
            search, onChange, singleLine = true, textStyle = ui(16f).copy(color = Palette.text),
            cursorBrush = SolidColor(Palette.accent),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
            keyboardActions = androidx.compose.foundation.text.KeyboardActions(onSearch = { focusManager.clearFocus() }),
            modifier = Modifier.weight(1f).focusRequester(focus).semantics { contentDescription = "Search sessions" },
            decorationBox = { field ->
                Box(Modifier.heightIn(min = Metrics.touchTarget), contentAlignment = Alignment.CenterStart) {
                    if (search.isEmpty()) Text(
                        "Search sessions", style = ui(16f), color = Palette.muted, maxLines = 1,
                        overflow = TextOverflow.Ellipsis, modifier = Modifier.clearAndSetSemantics {},
                    )
                    field()
                }
            },
        )
        if (search.isNotEmpty()) {
            Box(
                Modifier.size(Metrics.touchTarget).clip(CircleShape).clickable(role = Role.Button) {
                    onChange("")
                    focus.requestFocus()
                },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Rounded.Cancel, "Clear search", tint = Palette.muted, modifier = Modifier.size(18.dp))
            }
        }
    }
}

/** Swipe left to settle (or restore); swipe right to mark a finished session seen. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SwipeRow(
    thread: ThreadSummary,
    trailingLabel: String,
    trailingIcon: androidx.compose.ui.graphics.vector.ImageVector,
    onTrailing: () -> Unit,
    onLeading: (() -> Unit)? = null,
    content: @Composable () -> Unit,
) {
    val state = rememberSwipeToDismissBoxState(
        confirmValueChange = { value ->
            when (value) {
                SwipeToDismissBoxValue.EndToStart -> onTrailing()
                SwipeToDismissBoxValue.StartToEnd -> onLeading?.invoke()
                SwipeToDismissBoxValue.Settled -> Unit
            }
            false
        },
        positionalThreshold = { it * 0.35f },
    )
    SwipeToDismissBox(
        state = state,
        enableDismissFromStartToEnd = onLeading != null,
        backgroundContent = {
            // Rows are see-through (flat, or frosted cards): show the action only mid-swipe.
            if (state.dismissDirection == SwipeToDismissBoxValue.Settled) return@SwipeToDismissBox
            val leading = state.dismissDirection == SwipeToDismissBoxValue.StartToEnd
            Row(
                Modifier.fillMaxSize().padding(horizontal = 12.dp).clip(RoundedCornerShape(16.dp))
                    .background(if (leading) Palette.success else Palette.selected).padding(horizontal = 20.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = if (leading) Arrangement.Start else Arrangement.End,
            ) {
                Icon(if (leading) Icons.Rounded.Visibility else trailingIcon, null, tint = Palette.text)
                Spacer(Modifier.width(8.dp))
                Text(if (leading) "Seen" else trailingLabel, style = ui(14f, FontWeight.SemiBold), color = Palette.text)
            }
        },
    ) { content() }
}

/**
 * [TabRootScroll] for a long list: the same wallpaper header and scrims over
 * a [LazyColumn], which composes only the rows on screen. The header sits
 * behind the list and moves with it: by the first row's offset, plus the
 * heights of the rows above it once that has scrolled away.
 */
@Composable
fun TabRootList(heroHeight: Dp, content: LazyListScope.() -> Unit) {
    val top = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val bottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    val state = rememberLazyListState()
    // Item heights seen so far, by index; read while drawing, not state.
    val heights = remember { HashMap<Int, Int>() }
    Box(Modifier.fillMaxSize().background(Palette.canvas)) {
        WallpaperHero(
            heroHeight + top,
            Modifier.graphicsLayer {
                val visible = state.layoutInfo.visibleItemsInfo
                for (item in visible) heights[item.index] = item.size
                val first = visible.firstOrNull()
                var above = 0
                if (first != null) {
                    for (index in 0 until first.index) above += heights[index] ?: size.height.toInt()
                }
                translationY = if (first == null) 0f else (first.offset - above).toFloat().coerceAtLeast(-size.height)
            },
            tabHeader = true,
        )
        LazyColumn(
            Modifier.fillMaxSize(),
            state = state,
            contentPadding = PaddingValues(top = top, bottom = 120.dp + bottom),
            content = content,
        )
        HeroScrim(top + 70.dp, Modifier.align(Alignment.TopCenter))
        Box(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(110.dp + bottom)
                .background(Brush.verticalGradient(listOf(Palette.canvas.copy(alpha = 0f), Palette.canvas))),
        )
    }
}

/**
 * A tab root: the wallpaper header scrolls with the content and reaches under
 * the status bar, with a fixed scrim keeping the bar legible.
 */
@Composable
fun TabRootScroll(heroHeight: Dp, content: @Composable ColumnScope.() -> Unit) {
    val top = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
    val bottom = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
    Box(Modifier.fillMaxSize().background(Palette.canvas)) {
        Box(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
            WallpaperHero(heroHeight + top, tabHeader = true)
            Column(Modifier.fillMaxWidth().padding(top = top)) {
                content()
                Spacer(Modifier.height(120.dp + bottom))
            }
        }
        HeroScrim(top + 70.dp, Modifier.align(Alignment.TopCenter))
        Box(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(110.dp + bottom)
                .background(Brush.verticalGradient(listOf(Palette.canvas.copy(alpha = 0f), Palette.canvas))),
        )
    }
}

@Composable
private fun EmptyThreads(hasHost: Boolean, hasQuery: Boolean, reset: () -> Unit) {
    val app = LocalApp.current
    val state = app.workspace.emptySessions(filtered = hasHost || hasQuery)
    if (state == EmptySessions.Filtered) {
        // This sits over the bright part of the wallpaper to leave room above the keyboard.
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 8.dp)
                .matteGlass(GlassTint.Panel, RoundedCornerShape(Metrics.rowRadius)).padding(horizontal = 16.dp, vertical = 14.dp),
        ) {
            Text(
                if (hasQuery) "No sessions match" else "No sessions on this computer",
                style = ui(17f, FontWeight.SemiBold), color = Palette.text, textAlign = TextAlign.Center,
            )
            if (hasQuery) {
                Text("Try a title, project, branch or PR number.", style = ui(14f), color = Palette.muted, textAlign = TextAlign.Center)
            }
            val label = when {
                !hasHost -> "Show all sessions"
                hasQuery -> "Clear filters"
                else -> "Show all computers"
            }
            CapsuleButton(label, reset, height = Metrics.touchTarget)
        }
        return
    }
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().padding(top = 80.dp),
    ) {
        Image(
            painterResource(R.drawable.halterio_logo), null,
            colorFilter = ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(0f) }),
            modifier = Modifier.width(56.dp).alpha(0.35f),
        )
        if (state == EmptySessions.NoComputers) {
            Text("Pair a computer", style = ui(17f, FontWeight.SemiBold), color = Palette.text)
            Text(
                "Sessions run on your computers. On one, open Settings → Remote access → Start pairing. " +
                    "Or sign in to the Halterio account your computers use.",
                style = ui(14f), color = Palette.muted, textAlign = TextAlign.Center, modifier = Modifier.padding(horizontal = 40.dp),
            )
            CapsuleButton("Pair a computer", { app.pairing = AppModel.PairingRequest() }, kind = ButtonKind.Primary, height = 46.dp, modifier = Modifier.padding(top = 8.dp))
            SignInButton()
        } else if (state == EmptySessions.NoSessions) {
            Text("No sessions yet", style = ui(17f, FontWeight.SemiBold), color = Palette.text)
            CapsuleButton("New session", { app.newThread = AppModel.NewThreadRequest() }, height = Metrics.touchTarget)
        } else {
            Text(
                if (state == EmptySessions.Connecting) "Connecting to your computers…" else "No computer is online",
                style = ui(17f, FontWeight.SemiBold), color = Palette.text, textAlign = TextAlign.Center,
            )
            Text(
                "Sessions will appear when a computer connects.", style = ui(14f), color = Palette.muted,
                textAlign = TextAlign.Center, modifier = Modifier.padding(horizontal = 24.dp),
            )
            CapsuleButton("View computers", { app.tab = AppModel.Tab.Computers }, height = Metrics.touchTarget)
        }
    }
}

/** "Settled (188) ———— ⌄": a shelf under the list (the desktop's Snoozed and Settled), collapsed by default. */
@Composable
private fun ShelfHeader(title: String, count: Int, open: Boolean, hasQuery: Boolean, toggle: () -> Unit) {
    // Search results are always shown. Leave the shelf preference alone.
    if (hasQuery) {
        SectionHeader(title, count)
        return
    }
    val rotation by animateFloatAsState(if (open) 180f else 0f, label = "chevron")
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.padding(top = 12.dp).fillMaxWidth().heightIn(min = 48.dp)
            .clickable(role = Role.Button, onClickLabel = if (open) "Hide ${title.lowercase()} sessions" else "Show ${title.lowercase()} sessions", onClick = toggle)
            .padding(horizontal = 20.dp),
    ) {
        Text("$title ($count)", style = ui(15f, FontWeight.Medium), color = Palette.muted)
        Box(Modifier.weight(1f).height(1.dp).background(Palette.hairline))
        Icon(Icons.Rounded.KeyboardArrowDown, null, tint = Palette.faint, modifier = Modifier.size(18.dp).rotate(rotation))
    }
}

