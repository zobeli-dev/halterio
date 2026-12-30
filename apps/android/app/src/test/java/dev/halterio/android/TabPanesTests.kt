package dev.halterio.android

import android.app.Application
import androidx.compose.foundation.layout.Row
import androidx.compose.material3.Text
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.AppModel.Route
import dev.halterio.android.app.AppModel.Tab
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.screens.rememberTabPanes
import dev.halterio.android.wallpaper.WallpaperStore
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** What each place on screen holds while screens slide (`TabPanes`), with a line of text for each screen. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class TabPanesTests {
    @get:Rule
    val compose = createAndroidComposeRule<androidx.activity.ComponentActivity>()

    private lateinit var app: AppModel
    private var split by mutableStateOf(false)

    @Before
    fun open() {
        app = AppModel(DemoBackend.makeWorkspace(speed = 0.0, resource = { null }), WallpaperStore(compose.activity, null))
        app.tab = Tab.Settings
        compose.setContent {
            val panes = rememberTabPanes { tab ->
                Text("root $tab")
                DisposableEffect(tab) {
                    active[tab] = active.getOrDefault(tab, 0) + 1
                    most = maxOf(most, active.getValue(tab))
                    onDispose { active[tab] = active.getValue(tab) - 1 }
                }
            }
            Row {
                if (split) panes.Sidebar(app.tab)
                panes.Pane(app, split, empty = { Text("empty $it") }) { route, depth -> Text("$route at $depth") }
            }
        }
        compose.waitForIdle()
        compose.mainClock.autoAdvance = false
    }

    private val active = mutableMapOf<Tab, Int>()
    private var most = 0

    private fun step(change: () -> Unit) {
        compose.runOnUiThread {
            change()
            Snapshot.sendApplyNotifications()
        }
        repeat(3) { compose.mainClock.advanceTimeByFrame() }
    }

    private fun shows(text: String, count: Int = 1) = compose.onAllNodesWithText(text).assertCountEquals(count)

    private fun settle() = compose.mainClock.advanceTimeBy(1_000)

    @Test
    fun theScreenSlidingOutKeepsItsRoute() {
        step { app.push(Route.Appearance) }
        settle()
        step { app.pop() }
        shows("Appearance at 1")
        shows("root Settings")
        settle()
        shows("Appearance at 1", 0)

        // The bar's own tab takes the whole stack away at once.
        step { app.paths[Tab.Settings] = listOf(Route.Account, Route.Voice) }
        settle()
        step { app.paths[Tab.Settings] = emptyList() }
        shows("Voice at 2")
        shows("root Settings")
        settle()
        assertEquals(1, most)
    }

    @Test
    fun anotherRouteTakesThePlaceOfOneSlidingOut() {
        step { app.push(Route.Appearance) }
        settle()
        step { app.pop() }
        step { app.push(Route.Voice) }
        shows("Voice at 1")
        shows("Appearance at 1", 0)
        settle()
        shows("Voice at 1")
        assertEquals(1, most)
    }

    @Test
    fun oneRootThroughTabsAndTheSplit() {
        step { app.push(Route.Appearance) }
        step { app.pop() }
        step { app.tab = Tab.Threads }
        step { app.tab = Tab.Settings }
        step { split = true }
        shows("root Settings")
        step { app.push(Route.Voice) }
        step { split = false }
        step { app.pop() }
        step { split = true }
        shows("root Settings")
        settle()
        shows("empty Settings")
        shows("root Settings")
        step { split = false }
        settle()
        shows("empty Settings", 0)
        shows("root Settings")
        assertEquals(1, most)
        assertEquals(1, active.values.sum())
    }
}
