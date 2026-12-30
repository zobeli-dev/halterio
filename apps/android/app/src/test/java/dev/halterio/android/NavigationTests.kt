package dev.halterio.android

import android.app.Application
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.requiredWidth
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.AppModel.Route
import dev.halterio.android.app.AppModel.Tab
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.LocalWallpaper
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.screens.RootView
import dev.halterio.android.wallpaper.WallpaperStore
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** Moving between screens on the scripted demo, with the app's own `RootView`. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class, qualifiers = "w1200dp-h900dp")
class NavigationTests {
    @get:Rule
    val compose = createAndroidComposeRule<androidx.activity.ComponentActivity>()

    private lateinit var app: AppModel
    private var width by mutableStateOf(400)

    /** A screen one level into each tab. */
    private val detail = mapOf(
        Tab.Threads to { Route.Thread(app.workspace.threads.first().id) },
        Tab.Computers to { Route.Computer(app.workspace.hosts.first().id) },
        Tab.Settings to { Route.Appearance },
    )

    @Before
    fun open() {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, resource = { null })
        app = AppModel(workspace, WallpaperStore(compose.activity, null))
        compose.setContent {
            CompositionLocalProvider(LocalApp provides app, LocalWallpaper provides app.wallpaper) {
                Box(Modifier.requiredWidth(width.dp)) { RootView() }
            }
        }
        compose.waitForIdle()
    }

    private fun act(change: () -> Unit) = compose.runOnIdle(change)

    private fun androidBack() = act { compose.activity.onBackPressedDispatcher.onBackPressed() }

    /** Changes what is shown with the screens' animations stopped partway. */
    private fun midway(vararg changes: () -> Unit) {
        compose.mainClock.autoAdvance = false
        for (change in changes) {
            compose.runOnUiThread {
                change()
                Snapshot.sendApplyNotifications()
            }
            repeat(3) { compose.mainClock.advanceTimeByFrame() }
        }
        compose.mainClock.autoAdvance = true
        compose.waitForIdle()
    }

    @Test
    fun backFromAnyTabsFirstScreen() {
        for (tab in Tab.entries) {
            act { app.tab = tab }
            act { app.push(detail.getValue(tab)()) }
            androidBack()
            assertEquals(emptyList<Route>(), app.path(tab))
        }
        // The arrow, and a second time around: the root took its place back.
        act { app.push(Route.Appearance) }
        compose.onNodeWithContentDescription("Back").performClick()
        compose.waitForIdle()
        assertEquals(emptyList<Route>(), app.path(Tab.Settings))
        compose.onNodeWithText("Appearance").assertIsDisplayed()
    }

    @Test
    fun theListKeepsItsSearchBehindAScreen() {
        compose.onNodeWithContentDescription("Search").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("review")
        act { app.push(detail.getValue(Tab.Threads)()) }
        androidBack()
        compose.onNodeWithText("review").assertIsDisplayed()
    }

    @Test
    fun quickBackAndForward() {
        val open = { app.push(detail.getValue(app.tab)()) }
        val back: () -> Unit = { app.pop() }
        for (tab in Tab.entries) {
            act { app.tab = tab }
            midway(open, back, open, back, back, open)
            midway(back, open, open, back, back)
            assertEquals(emptyList<Route>(), app.path(tab))
        }
    }

    @Test
    fun anotherTabWhileAScreenSlides() {
        for (tab in Tab.entries) {
            val other = Tab.entries[(tab.ordinal + 1) % Tab.entries.size]
            act { app.tab = tab }
            midway({ app.push(detail.getValue(tab)()) }, { app.tab = other }, { app.tab = tab }, { app.pop() }, { app.tab = other }, { app.tab = tab })
            midway({ app.push(detail.getValue(tab)()) }, { app.pop() }, { app.tab = other }, { app.push(detail.getValue(other)()) })
            act { app.pop() }
        }
    }

    @Test
    fun splitViewAndCrossingIntoIt() {
        for (tab in Tab.entries) {
            act { app.tab = tab }
            act { width = 1000 }
            act { app.select(detail.getValue(tab)()) }
            androidBack()
            // Folding and unfolding with a screen open, closed, and still sliding.
            act { app.select(detail.getValue(tab)()) }
            act { width = 400 }
            midway({ app.pop() }, { width = 1000 }, { width = 400 })
            midway({ app.push(detail.getValue(tab)()) }, { width = 1000 }, { app.pop() }, { width = 400 })
            midway({ width = 1000 }, { app.tab = Tab.Settings }, { width = 400 }, { app.tab = tab }, { width = 1000 })
            act { width = 400 }
            assertEquals(emptyList<Route>(), app.path(tab))
        }
    }

    /** The start of the app: the list is up and the computers' sessions keep coming. */
    @Test
    fun theListTakesEachChangeFromTheLink() {
        repeat(20) { turn ->
            act { app.workspace.threads = app.workspace.threads.map { it.copy(title = "Session $turn") } }
            act { app.workspace.hive = app.workspace.hive.map { it.copy(paused = !it.paused) } }
        }
        compose.waitForIdle()
    }
}
