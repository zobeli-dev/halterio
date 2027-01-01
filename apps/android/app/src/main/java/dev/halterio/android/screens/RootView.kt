package dev.halterio.android.screens

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.halterio.android.account.AccountModel
import dev.halterio.android.app.Adaptive
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.LocalPaneRoot
import dev.halterio.android.design.LocalPaneWidth
import dev.halterio.android.design.centredMaxWidth
import dev.halterio.android.design.Palette
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.ui

@Composable
fun RootView() {
    val app = LocalApp.current
    val panes = rememberTabPanes { tab -> TabRoot(tab) }
    BoxWithConstraints(Modifier.fillMaxSize().background(Palette.canvas)) {
        val layout = Adaptive.layout(maxWidth.value)
        val split = layout is Adaptive.Layout.Split
        SideEffect { app.isSplit = split }
        Row(Modifier.fillMaxSize()) {
            // Split view (tablets, unfolded phones): the tab's root and its tab bar as a sidebar.
            if (layout is Adaptive.Layout.Split) {
                Box(Modifier.width(layout.sidebarDp.dp).fillMaxHeight()) {
                    panes.Sidebar(app.tab)
                    Box(Modifier.align(Alignment.BottomCenter)) { FloatingTabBar() }
                }
                Box(Modifier.width(1.dp).fillMaxHeight().background(Palette.hairline))
            }
            Box(Modifier.weight(1f).fillMaxHeight()) { Pane(split, panes) }
        }
    }
    // Snooze (T21): the presets for the session asked about, and the one
    // timer that brings a snoozed session back when it ends.
    app.snoozing?.let { id -> SnoozeSheet(id, onDismiss = { app.snoozing = null }) }
    SnoozeClock()
    // A sign-in that needs a workspace picked, or a first one made.
    if (app.account.phase == AccountModel.Phase.ChoosingWorkspace) {
        WorkspaceSheet(onDismiss = { app.account.cancelSignIn() })
    }
    BackHandler(enabled = app.newThread == null && app.pairing == null && !app.showsTabBar) { app.pop() }
}

/**
 * The pane: the whole screen on a phone. It stays at the same place in the tree in both
 * layouts, so the open session keeps its draft and scroll when the layout changes.
 */
@Composable
private fun BoxScope.Pane(split: Boolean, panes: TabPanes) {
    val app = LocalApp.current
    panes.Pane(app, split, empty = { tab -> EmptyDetail(tab) }) { route, depth ->
        CompositionLocalProvider(LocalPaneRoot provides (split && depth == 1)) { Destination(route) }
    }

    AnimatedVisibility(
        visible = !split && app.showsTabBar,
        enter = slideInVertically { it } + fadeIn(),
        exit = slideOutVertically { it } + fadeOut(),
        modifier = Modifier.align(Alignment.BottomCenter),
    ) { FloatingTabBar() }

    // New session and pairing cover the pane (the whole screen on a phone).
    val newThread = app.newThread
    AnimatedVisibility(newThread != null, enter = slideInVertically { it }, exit = slideOutVertically { it }) {
        newThread?.let { request ->
            BackHandler { app.newThread = null }
            NewThreadScreen(request)
        }
    }
    val pairing = app.pairing
    AnimatedVisibility(pairing != null, enter = slideInVertically { it }, exit = slideOutVertically { it }) {
        pairing?.let { request ->
            BackHandler { app.pairing = null }
            PairFlow(request)
        }
    }
}

@Composable
private fun TabRoot(tab: AppModel.Tab) {
    when (tab) {
        AppModel.Tab.Threads -> ThreadsScreen()
        AppModel.Tab.Computers -> ComputersScreen()
        AppModel.Tab.Settings -> SettingsScreen()
    }
}

@Composable
private fun Destination(route: AppModel.Route) {
    // A session centres its own text and composer; every other page is a column no wider
    // than a form (or a pull request's text), centred on a wide pane. Phones are narrower.
    if (route is AppModel.Route.Thread) {
        ThreadScreen(route.id, route.showChanges, route.showSideChats)
        return
    }
    val width = if (route is AppModel.Route.PullRequest) Adaptive.READABLE_DP + 36f else Adaptive.FORM_DP
    BoxWithConstraints(Modifier.fillMaxSize().background(Palette.canvas)) {
        val pane = maxWidth
        Box(Modifier.centredMaxWidth(width.dp).fillMaxHeight()) {
            CompositionLocalProvider(LocalPaneWidth provides pane) {
                when (route) {
                    is AppModel.Route.Thread -> Unit
                    is AppModel.Route.Computer -> ComputerDetailScreen(route.id)
                    is AppModel.Route.PullRequest -> PullRequestScreen(route.url, route.hostId)
                    AppModel.Route.Account -> AccountScreen()
                    AppModel.Route.Appearance -> AppearanceScreen()
                    AppModel.Route.Notifications -> NotificationsScreen()
                    AppModel.Route.Voice -> dev.halterio.android.voice.VoiceSettingsScreen()
                    AppModel.Route.CloudUse -> CloudUseScreen()
                }
            }
        }
    }
}

/** Matte glass capsule with the three tabs, and the light **+** beside it. */
@Composable
private fun FloatingTabBar() {
    val app = LocalApp.current
    /** Sessions that need you; on Settings, what account lock needs. */
    fun badgeCount(tab: AppModel.Tab): Int = when (tab) {
        AppModel.Tab.Threads -> app.workspace.needsYouCount
        AppModel.Tab.Settings -> if (app.account.isSignedIn) app.account.lock?.attentionCount ?: 0 else 0
        AppModel.Tab.Computers -> 0
    }
    Row(
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().navigationBarsPadding().padding(start = 16.dp, end = 16.dp, bottom = 8.dp),
    ) {
        BoxWithConstraints(
            Modifier.weight(1f).height(62.dp).shadow(15.dp, CircleShape, ambientColor = Color.Black, spotColor = Color.Black)
                .matteGlass(GlassTint.Panel, CircleShape).padding(horizontal = 6.dp),
            contentAlignment = Alignment.Center,
        ) {
            val label = tabLabelStyle(maxWidth / AppModel.Tab.entries.size)
            Row(Modifier.fillMaxWidth()) {
                for (tab in AppModel.Tab.entries) {
                    val selected = app.tab == tab
                    val needsYou = badgeCount(tab)
                    val foreground = if (selected) Palette.text else Palette.muted
                    Column(
                        Modifier.weight(1f).height(52.dp).clip(CircleShape)
                            .background(if (selected) Palette.selected else Color.Transparent)
                            .clickable(role = Role.Tab) {
                                if (app.tab == tab) app.paths[tab] = emptyList() else app.tab = tab
                            }
                            .semantics {
                                this.selected = selected
                                if (needsYou > 0) contentDescription = "${tab.title}, $needsYou need you"
                            },
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.Center,
                    ) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            Icon(tab.icon, null, tint = foreground, modifier = Modifier.size(22.dp))
                            if (needsYou > 0) {
                                Text(
                                    "$needsYou", style = label.copy(fontWeight = FontWeight.Bold), color = Palette.onAccent, maxLines = 1,
                                    modifier = Modifier.defaultMinSize(16.dp, 16.dp).background(Palette.needsYou, CircleShape).padding(horizontal = 4.dp),
                                )
                            }
                        }
                        Text(
                            tab.title, style = label, color = foreground, maxLines = 1, textAlign = TextAlign.Center,
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                        )
                    }
                }
            }
        }
        Box(
            Modifier.size(62.dp).shadow(15.dp, CircleShape).clip(CircleShape).background(Palette.plate)
                .clickable(role = Role.Button, onClickLabel = "New session") { app.newThread = AppModel.NewThreadRequest() },
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Rounded.Add, "New session", tint = Palette.onPlate, modifier = Modifier.size(28.dp))
        }
    }
}

/** Increase all three labels together until the longest would meet the next tab. */
@Composable
private fun tabLabelStyle(slot: Dp): TextStyle {
    val style = ui(10.5f, FontWeight.Medium)
    val measurer = rememberTextMeasurer()
    val widest = AppModel.Tab.entries.maxOf { measurer.measure(it.title, style, maxLines = 1).size.width }
    return with(LocalDensity.current) {
        val available = (slot - 10.dp).roundToPx().coerceAtLeast(1)
        if (widest <= available) style else style.copy(fontSize = (style.fontSize.toDp() * (available.toFloat() / widest)).toSp())
    }
}
