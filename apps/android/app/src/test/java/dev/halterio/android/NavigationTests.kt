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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertHasNoClickAction
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.AppModel.Route
import dev.halterio.android.app.AppModel.Tab
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.LocalWallpaper
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.screens.RootView
import dev.halterio.android.wallpaper.WallpaperStore
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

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
    fun searchingAHiddenCrewMemberKeepsTheHiveDisclosure() {
        compose.onNodeWithText("HIVE").performClick()
        compose.onNodeWithText("Morning check").assertDoesNotExist()
        compose.onNodeWithContentDescription("Search").performClick()
        compose.onNode(hasSetTextAction()).performTextInput("benchmark view")
        compose.onNodeWithText("HIVE").assertHasNoClickAction()
        compose.onNodeWithText("Benchmark the list view").assertIsDisplayed()
        compose.onNodeWithContentDescription("Close search").performClick()
        compose.onNodeWithText("Morning check").assertDoesNotExist()
        compose.onNodeWithText("HIVE").performClick()
        compose.onNodeWithText("Morning check").assertIsDisplayed()
    }

    @Test
    fun searchShowsMatchingShelvesAndRestoresTheirExpansion() {
        // Keep both shelves in view before and after the search.
        act {
            app.workspace.threads = app.workspace.threads.filter { it.id == "review-214" || it.id == "docs-search" }
            app.workspace.archive("docs-search")
        }
        compose.onNodeWithContentDescription("Search").performClick()
        val field = compose.onNodeWithContentDescription("Search sessions")
        field.performTextInput("   ")
        compose.onNodeWithText("Snoozed (1)").performClick()
        compose.onNodeWithText("Search results page layout").assertDoesNotExist()
        field.performTextInput("main")
        compose.onNodeWithText("SNOOZED").assertHasNoClickAction()
        compose.onNodeWithText("SETTLED").assertHasNoClickAction()
        compose.onNodeWithText("Search results page layout").assertIsDisplayed()
        compose.onNodeWithContentDescription("Clear search").performClick()
        field.assertIsFocused()
        compose.onNodeWithText("Review PR #214").assertIsDisplayed()
        compose.onNodeWithText("Search results page layout").assertDoesNotExist()
    }

    @Test
    fun forgottenComputerStopsFilteringAndNoResultsCanBeReset() {
        compose.onNodeWithText("All computers").performClick()
        compose.onNodeWithText("Air").performClick()
        compose.onNodeWithContentDescription("Search").performClick()
        compose.onNodeWithContentDescription("Search sessions").performTextInput("orchid")
        compose.onNodeWithText("Clear filters").assertIsDisplayed()
        act { app.workspace.hosts = app.workspace.hosts.filterNot { it.id == "air" } }
        compose.onNodeWithText("All computers").assertIsDisplayed()
        compose.onNodeWithText("Show all sessions").performClick()
        compose.onNodeWithContentDescription("Search").assertIsDisplayed()
        compose.onNode(hasSetTextAction()).assertDoesNotExist()
    }

    @Test
    @Config(fontScale = 2f)
    fun aLongComputerNameLeavesRoomForSearchAndViewOptions() {
        compose.onNodeWithText("All computers").performClick()
        compose.onNodeWithText("Air").performClick()
        val name = "My laptop with a very long computer name"
        act {
            width = 320
            app.workspace.hosts = app.workspace.hosts.map { if (it.id == "air") it.copy(name = name) else it }
        }
        compose.onNodeWithText(name).assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        compose.onNodeWithContentDescription("View options").assertIsDisplayed().assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
        compose.onNodeWithContentDescription("Search").assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp).performClick()
        compose.onNodeWithContentDescription("Search sessions").performTextInput("orchid")
        compose.onNodeWithContentDescription("Clear search").assertIsDisplayed().assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
    }

    @Test
    @Config(fontScale = 2f)
    // The default Robolectric renderer treats every glyph as one pixel.
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun largeTextTabsFitBesideNewSession() {
        act { width = 320 }
        val isTab = SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Tab)
        for (tab in Tab.entries) {
            val layouts = mutableListOf<TextLayoutResult>()
            compose.onNode(hasText(tab.title) and hasAnyAncestor(isTab), useUnmergedTree = true)
                .assertIsDisplayed().performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
            val layout = layouts.single()
            assertFalse("${tab.title} exceeds ${layout.size}", layout.hasVisualOverflow)
            assertEquals(tab.title.length, layout.getLineEnd(0, visibleEnd = true))
            compose.onNode(isTab and hasText(tab.title)).assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp)
        }
        compose.onNodeWithContentDescription("Sessions, ${app.workspace.needsYouCount} need you").assertIsDisplayed()
        compose.onNodeWithContentDescription("New session").assertIsDisplayed()
        compose.onNode(isTab and hasText("Computers")).performClick()
        compose.waitForIdle()
        assertEquals(Tab.Computers, app.tab)
    }

    private fun assertFullButton(title: String, scroll: Boolean = false) {
        val isButton = SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button)
        val button = compose.onNode(isButton and hasText(title))
        if (scroll) button.performScrollTo()
        button.assertIsDisplayed().assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp)
        val layouts = mutableListOf<TextLayoutResult>()
        compose.onNode(hasText(title) and hasAnyAncestor(isButton), useUnmergedTree = true)
            .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        val layout = layouts.single()
        assertFalse("$title exceeds ${layout.size}", layout.didOverflowHeight)
        assertFalse(layout.isLineEllipsized(layout.lineCount - 1))
        assertEquals(title.length, layout.getLineEnd(layout.lineCount - 1, visibleEnd = true))
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun regularComposerKeepsOneRow() {
        act { app.push(Route.Thread("fix-auth")) }
        val model = compose.onNodeWithText("Opus 5.5 High").fetchSemanticsNode().boundsInRoot
        val mic = compose.onNodeWithContentDescription("Dictate").fetchSemanticsNode().boundsInRoot
        assertTrue(model.top < mic.bottom && model.bottom > mic.top)
    }

    @Test
    @Config(fontScale = 2f)
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun largeTextComposerKeepsSettingsAndActionsVisible() {
        fun action(title: String) = compose.onNodeWithContentDescription(title).assertIsDisplayed().fetchSemanticsNode().boundsInRoot
        act {
            width = 320
            app.push(Route.Thread("fix-auth"))
        }
        assertFullButton("Opus 5.5 High")
        assertFullButton("Edits")
        val access = compose.onNodeWithText("Edits").fetchSemanticsNode().boundsInRoot
        assertTrue(access.top < action("Add").top)
        assertTrue(action("Dictate").right <= action("Send").left)
        act {
            app.workspace.update("fix-auth") {
                it.copy(access = AccessMode.ReadOnly, indicator = ChatIndicator.Working, pending = null)
            }
        }
        assertFullButton("Read only")
        assertFullButton("Opus 5.5 High")
        assertTrue(action("Stop agent").right <= action("Dictate").left)
        assertTrue(action("Dictate").right <= action("Queue").left)

        androidBack()
        act {
            // New sessions inherit the computer's most recent model and access.
            app.workspace.threads = listOf(app.workspace.thread("fix-auth")!!)
            app.newThread = AppModel.NewThreadRequest("studio", "web-app")
        }
        assertFullButton("Opus 5.5 High")
        assertFullButton("Read only")
        assertTrue(action("Dictate").right <= action("Send").left)
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun regularNewSessionMenusShareRows() {
        act { app.newThread = AppModel.NewThreadRequest("studio", "web-app") }
        // The list behind the composer can also contain "web-app" and "main".
        fun bounds(action: String) = compose.onNode(SemanticsMatcher(action) { node ->
            node.config.contains(SemanticsActions.OnClick) && node.config[SemanticsActions.OnClick].label == action
        }).assertIsDisplayed().fetchSemanticsNode().boundsInRoot
        for ((first, second) in listOf("Project: web-app" to "Computer: Studio", "Branch: main" to "Run on: New worktree")) {
            val left = bounds(first)
            val right = bounds(second)
            assertTrue(left.left < right.left && left.right <= right.left)
            assertTrue(left.bottom > right.top && right.bottom > left.top)
        }
    }

    @Test
    @Config(fontScale = 2f)
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun largeNewSessionMenusKeepBothChoicesReachable() {
        val projectName = "release-dashboard"
        val branch = "release/dashboard"
        act {
            width = 320
            app.workspace.hosts = app.workspace.hosts.map { host ->
                if (host.id != "studio") host else host.copy(projects = host.projects.map { project ->
                    if (project.id == "web-app") project.copy(name = projectName, branches = listOf(branch, "main")) else project
                })
            }
            app.newThread = AppModel.NewThreadRequest("studio", "web-app")
        }
        fun bounds(title: String) = compose.onNodeWithText(title).fetchSemanticsNode().boundsInRoot
        for (title in listOf(projectName, "Studio", branch, "New worktree")) assertFullButton(title)
        assertTrue(bounds(projectName).bottom <= bounds("Studio").top)
        assertTrue(bounds(branch).bottom <= bounds("New worktree").top)
        compose.onNodeWithText("New worktree").performClick()
        compose.onNodeWithText("Current checkout").performClick()
        assertFullButton("Current checkout")
        compose.onNodeWithText(branch).performClick()
        compose.onNodeWithText("main").performClick()
        assertFullButton("main")
        compose.onNodeWithText("Studio").performClick()
        compose.onNodeWithText("Air").performClick()
        assertFullButton("Air")
        assertFullButton("design-tokens")
        compose.onNode(hasSetTextAction()).performClick()
        compose.onNodeWithText("Current checkout").assertDoesNotExist()
        compose.onNodeWithContentDescription("Send").assertIsDisplayed()
    }

    @Test
    @Config(fontScale = 2f)
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun largeTextPermissionScopesAndLongAnswersStayReadable() {
        act {
            width = 320
            app.workspace.hive = emptyList()
            app.workspace.threads = listOf(app.workspace.thread("fix-auth")!!)
        }
        for (title in listOf("Deny", "Open", "Allow")) assertFullButton(title, scroll = true)
        compose.onNodeWithText("Open").performClick()
        compose.waitForIdle()
        for (title in listOf("Deny", "Allow for session", "Allow")) assertFullButton(title, scroll = true)

        val answer = "Record snapshots for both phones and tablets, including large text"
        act {
            app.workspace.update("fix-auth") { thread ->
                val question = PendingRequest.Kind.Question("Review this change. ".repeat(24), listOf("Cancel", answer))
                thread.copy(pending = PendingRequest("long", thread.model.harness, question))
            }
        }
        assertFullButton(answer, scroll = true)
        compose.onNodeWithText(answer).performClick()
        compose.waitForIdle()
        assertEquals(null, app.workspace.thread("fix-auth")?.pending)
    }

    @Test
    @Config(fontScale = 2f)
    fun projectSearchHasRoomToTypeAndClear() {
        act {
            width = 320
            app.demoProjectPicker = true
            app.newThread = AppModel.NewThreadRequest("studio", "web-app")
        }
        val field = compose.onNodeWithContentDescription("Search projects")
        field.assertHeightIsAtLeast(48.dp).performTextInput("orchid")
        compose.onNodeWithContentDescription("Clear").assertHeightIsAtLeast(48.dp).assertWidthIsAtLeast(48.dp).performClick()
        field.assertIsFocused()
        compose.onNodeWithText("docs-site").assertIsDisplayed()
    }

    @Test
    fun anEmptyOfflineListLeadsToConnectionDetails() {
        act {
            app.workspace.threads = emptyList()
            app.workspace.hosts = listOf(app.workspace.host("build-box")!!)
        }
        compose.onNodeWithText("No computer is online").assertIsDisplayed()
        compose.onNodeWithText("No sessions yet").assertDoesNotExist()
        compose.onNodeWithText("View computers").performClick()
        compose.waitForIdle()
        assertEquals(Tab.Computers, app.tab)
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
