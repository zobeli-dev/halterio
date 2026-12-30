package dev.halterio.android.screens

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.movableContentOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.SaveableStateHolder
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import dev.halterio.android.app.AppModel

/**
 * The tabs' screens with their saved state (scroll, search), in one [holder]. A saved-state
 * name may be on screen once: the root of a tab is either the sidebar's or the pane's, and
 * every other screen is named by its place in the stack and its route.
 */
class TabPanes(
    private val holder: SaveableStateHolder,
    private val root: @Composable (AppModel.Tab) -> Unit,
) {
    // Movable, so a fold or a resize across the split line keeps a root's scroll and search:
    // on a phone it's the pane's first screen, in split view the sidebar.
    private val roots = AppModel.Tab.entries.associateWith { tab ->
        movableContentOf { holder.SaveableStateProvider("$tab/root") { root(tab) } }
    }

    /** Split view's sidebar: the tab's root. */
    @Composable
    fun Sidebar(tab: AppModel.Tab) {
        Crossfade(tab, animationSpec = tween(160), label = "sidebar") { shown -> roots.getValue(shown)() }
    }

    /**
     * The open tab's top screen; [destination] draws a route at a depth of its tab's stack.
     * Without one it's the tab's root, or in split view [empty].
     */
    @Composable
    fun Pane(
        app: AppModel,
        split: Boolean,
        empty: @Composable (AppModel.Tab) -> Unit,
        destination: @Composable (route: AppModel.Route, depth: Int) -> Unit,
    ) {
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
            targetState = app.tab to app.path(app.tab).size,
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
            if (depth == 0) {
                if (split) empty(tab) else roots.getValue(tab)()
                return@AnimatedContent
            }
            // Only the open screen follows the stack. One sliding out keeps the route it
            // showed: its place in the stack is gone, or another screen's.
            val slot = remember { Slot() }
            if (app.tab == tab && app.path(tab).size == depth) slot.route = app.path(tab)[depth - 1]
            val route = slot.route ?: return@AnimatedContent
            // Every tab keeps its stack's state, so switching back restores it.
            holder.SaveableStateProvider("$tab/$depth/$route") { destination(route, depth) }
        }
    }

    private class Slot {
        var route: AppModel.Route? = null
    }
}

@Composable
fun rememberTabPanes(root: @Composable (AppModel.Tab) -> Unit): TabPanes {
    val holder = rememberSaveableStateHolder()
    return remember(holder) { TabPanes(holder, root) }
}
