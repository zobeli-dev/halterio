package dev.halterio.android.screens

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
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
import androidx.compose.foundation.layout.offset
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
import androidx.compose.runtime.movableContentOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.SaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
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
    val holder = rememberSaveableStateHolder()
    // Each tab's root (its list) can move: on a phone it's the pane's first screen, in split view
    // the sidebar. Movable, so a fold or a resize across the line keeps its scroll and search.
    val roots = remember(holder) {
        AppModel.Tab.entries.associateWith { tab ->
            movableContentOf { holder.SaveableStateProvider("$tab/root") { TabRoot(tab) } }
        }
    }
    BoxWithConstraints(Modifier.fillMaxSize().background(Palette.canvas)) {
        val layout = Adaptive.layout(maxWidth.value)
        val split = layout is Adaptive.Layout.Split
        SideEffect { app.isSplit = split }
        Row(Modifier.fillMaxSize()) {
            // Split view (tablets, unfolded phones): the tab's root and its tab bar as a sidebar.
            if (layout is Adaptive.Layout.Split) {
                Box(Modifier.width(layout.sidebarDp.dp).fillMaxHeight()) {
                    Crossfade(app.tab, animationSpec = tween(160), label = "sidebar") { tab -> roots.getValue(tab)() }
                    Box(Modifier.align(Alignment.BottomCenter)) { FloatingTabBar() }
                }
                Box(Modifier.width(1.dp).fillMaxHeight().background(Palette.hairline))
            }
            Box(Modifier.weight(1f).fillMaxHeight()) { Pane(split, holder, roots) }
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
private fun BoxScope.Pane(
    split: Boolean,
    holder: SaveableStateHolder,
    roots: Map<AppModel.Tab, @Composable () -> Unit>,
) {
    val app = LocalApp.current
    val stack = app.path(app.tab)
    val key = app.tab to stack.size
    // A screen popped off a stack drops its saved state (scroll, sheets): the
    // provider key below names a place in a stack, which another route may
    // take next. Drafts live in AppModel, by session.
    val live = AppModel.Tab.entries.flatMap { tab -> app.path(tab).mapIndexed { index, route -> "$tab/${index + 1}/$route" } }.toSet()
    val saved = remember(holder) { mutableSetOf<String>() }
    SideEffect {
        for (gone in saved - live) holder.removeState(gone)
        saved.clear()
        saved += live
    }
    AnimatedContent(
        targetState = key,
        transitionSpec = {
            val (fromTab, fromDepth) = initialState
            val (toTab, toDepth) = targetState
            when {
                fromTab != toTab -> fadeIn(tween(160)) togetherWith fadeOut(tween(160))
                toDepth > fromDepth -> slideInHorizontally(tween(260)) { it } togetherWith slideOutHorizontally(tween(260)) { -it / 4 }
                else -> slideInHorizontally(tween(260)) { -it / 4 } togetherWith slideOutHorizontally(tween(260)) { it }
            }
        },
        label = "navigation",
    ) { (tab, depth) ->
        val route = app.path(tab).getOrNull(depth - 1)
        when {
            // Every tab keeps its stack's state, so switching back restores it.
            route != null -> holder.SaveableStateProvider("$tab/$depth/$route") {
                CompositionLocalProvider(LocalPaneRoot provides (split && depth == 1)) { Destination(route) }
            }
            split -> EmptyDetail(tab)
            else -> roots.getValue(tab)()
        }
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
        Row(
            Modifier.weight(1f).height(62.dp).shadow(15.dp, CircleShape, ambientColor = Color.Black, spotColor = Color.Black)
                .matteGlass(GlassTint.Panel, CircleShape).padding(horizontal = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            for (tab in AppModel.Tab.entries) {
                val selected = app.tab == tab
                val needsYou = badgeCount(tab)
                Box(
                    Modifier.weight(1f).clip(CircleShape)
                        .background(if (selected) Palette.selected else Color.Transparent)
                        .clickable(role = Role.Tab) {
                            if (app.tab == tab) app.paths[tab] = emptyList() else app.tab = tab
                        }
                        .semantics {
                            this.selected = selected
                            if (needsYou > 0) contentDescription = "${tab.title}, $needsYou need you"
                        }
                        .padding(vertical = 6.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Icon(tab.icon, null, tint = if (selected) Palette.text else Palette.muted, modifier = Modifier.size(22.dp))
                        Text(tab.title, style = ui(10.5f, FontWeight.Medium), color = if (selected) Palette.text else Palette.muted)
                    }
                    if (needsYou > 0) {
                        Text(
                            "$needsYou", style = ui(10f, FontWeight.Bold), color = Palette.onAccent,
                            modifier = Modifier.align(Alignment.TopEnd).offset(x = (-14).dp)
                                .defaultMinSize(16.dp, 16.dp).background(Palette.needsYou, CircleShape).padding(horizontal = 4.dp),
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
