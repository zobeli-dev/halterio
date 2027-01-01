package dev.halterio.android

import android.app.Application
import android.graphics.Insets
import android.view.WindowInsets
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.requiredWidth
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertHasNoClickAction
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.click
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.isDisplayed
import androidx.compose.ui.test.isDialog
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextReplacement
import androidx.compose.ui.test.performTouchInput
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
import dev.halterio.android.model.DemoData
import dev.halterio.android.model.Harness
import dev.halterio.android.model.LinkState
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.RequestAnswer
import dev.halterio.android.model.RequestOptionDetail
import dev.halterio.android.model.RequestQuestion
import dev.halterio.android.model.ScopeSource
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.WorkspaceBackend
import dev.halterio.android.screens.RootView
import dev.halterio.android.screens.sideChatPreview
import dev.halterio.android.wallpaper.WallpaperStore
import kotlinx.coroutines.Job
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
import org.robolectric.shadows.ShadowDialog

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
    @Config(fontScale = 2f)
    fun phoneAccessDistinguishesAccountDefaultsFromAReportedEmptyGrant() {
        act {
            width = 320
            DemoData.signIn(app.workspace, { null }, reachesCloud = false)
            app.tab = Tab.Computers
            app.push(Route.Computer("mini"))
        }
        compose.onNodeWithText("Computer details").assertIsDisplayed()
        compose.onNodeWithText("Access for this phone").performScrollTo().assertIsDisplayed()
        compose.onNode(hasText("Admin") and hasText("Off by default")).performScrollTo().assertIsDisplayed()
        compose.onNode(hasText("Mac mini") and SemanticsMatcher.keyIsDefined(SemanticsProperties.Heading)).assertIsDisplayed()
        compose.onNode(hasText("Cloud") and hasText("Allowed by default")).performScrollTo().assertIsDisplayed()
        act { app.workspace.projectAccess = mapOf("mini" to true) }
        compose.onNode(hasText("Workspace") and hasText("Allowed")).performScrollTo().assertIsDisplayed()
        act {
            app.workspace.hosts = app.workspace.hosts.map {
                if (it.id == "mini") it.copy(scopeSource = ScopeSource.Host, scopes = emptyList()) else it
            }
        }
        compose.onNode(hasText("Drive") and hasText("Not allowed")).performScrollTo().assertIsDisplayed()
        compose.onNode(hasText("Workspace") and hasText("Not allowed")).performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("Last reported by this computer.").performScrollTo().assertIsDisplayed()
    }

    @Test
    fun offlinePairingShowsOnlySavedPermissionsAndNoCloudWhenSignedOut() {
        act {
            app.tab = Tab.Computers
            app.push(Route.Computer("build-box"))
        }
        compose.onNodeWithText("Offline. Saved at pairing. Access may have changed.").performScrollTo().assertIsDisplayed()
        compose.onNode(hasText("Drive") and hasText("Was allowed")).performScrollTo().assertIsDisplayed()
        compose.onNode(hasText("Admin") and hasText("Wasn’t allowed")).performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("Cloud").assertDoesNotExist()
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

    private class Responses(backend: WorkspaceBackend) : WorkspaceBackend by backend {
        val calls = mutableListOf<Pair<String, Workspace.Decision>>()
        var hold = false
        var reply: ((Boolean) -> Unit)? = null

        override fun respond(
            threadId: String, decision: Workspace.Decision, requestId: String, workspace: Workspace, complete: (Boolean) -> Unit,
        ): Job? {
            calls += requestId to decision
            if (hold) reply = complete else complete(true)
            return null
        }
    }

    private fun pending(request: PendingRequest, open: Boolean = true): Responses {
        val workspace = app.workspace
        val responses = Responses(checkNotNull(workspace.backend))
        act {
            workspace.backend = responses
            workspace.hive = emptyList()
            workspace.threads = listOf(workspace.thread("fix-auth")!!.copy(pending = request))
            if (open) app.push(Route.Thread("fix-auth"))
        }
        return responses
    }

    private fun question(vararg questions: RequestQuestion): PendingRequest {
        val first = questions.first()
        return PendingRequest(
            "request", Harness.ClaudeCode, PendingRequest.Kind.Question(first.prompt, first.options),
            first.id, first.options, questions.toList(),
        )
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun threadRowKeepsShortNamesAndStatusOnOneLine() {
        act {
            app.workspace.hive = emptyList()
            app.workspace.threads = listOf(app.workspace.thread("fix-auth")!!)
        }
        val project = fullLabel("web-app")
        val computer = fullLabel("Studio")
        val status = fullLabel("Needs you")
        assertTrue(project.right < computer.left && computer.right < status.left)
        assertTrue(status.center.y in project.top..project.bottom && computer.center.y in project.top..project.bottom)
    }

    @Test
    @Config(fontScale = 2f, qualifiers = "w800dp-h960dp")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun tabletRowKeepsTheApprovalTargetVisibleWhenTextDoubles() {
        act {
            width = 800
            app.workspace.hive = emptyList()
            app.workspace.threads = listOf(app.workspace.thread("fix-auth")!!)
        }
        fullLabel("WA")
        val project = fullLabel("web-app")
        val computer = fullLabel("Studio")
        val status = fullLabel("Needs you")
        assertFalse(project.overlaps(computer) || computer.overlaps(status) || project.overlaps(status))
        act {
            app.workspace.threads = listOf(app.workspace.thread("fix-auth")!!.copy(
                computerId = "distro", computerName = "Ubuntu on Windows",
            ))
        }
        fullLabel("Ubuntu on Windows")
        compose.onNodeWithText("Studio", useUnmergedTree = true).assertDoesNotExist()
        compose.onNodeWithText("Open").performScrollTo().performClick()
        compose.waitForIdle()
        assertEquals("fix-auth", app.openThreadId)
    }

    private fun fullLabel(text: String): Rect {
        val node = compose.onNodeWithText(text, useUnmergedTree = true).assertIsDisplayed()
        val layouts = mutableListOf<TextLayoutResult>()
        node.performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        val layout = layouts.single()
        val bounds = node.fetchSemanticsNode().boundsInRoot
        val last = layout.lineCount - 1
        assertFalse("$text was truncated", layout.didOverflowHeight || layout.isLineEllipsized(last))
        assertEquals(text.length, layout.getLineEnd(last, visibleEnd = true))
        assertTrue("$text overflows $bounds", (0..last).all { layout.getLineRight(it) <= bounds.width + 0.5f })
        return bounds
    }

    @Test
    @Config(fontScale = 2f, qualifiers = "w800dp-h960dp")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun tabletListAndThreadShareOneApprovalAtLargeTextSizes() {
        act { width = 800 }
        val request = PendingRequest(
            "folder", Harness.ClaudeCode, PendingRequest.Kind.Permission("Run tests?"),
            "run", listOf("Allow once", "Deny", "Allow for this session"),
        )
        val responses = pending(request, open = false)
        responses.hold = true
        assertFullButton("Open", scroll = true)
        compose.onNodeWithText("Open").performClick()
        compose.waitForIdle()
        // The narrow sidebar remains beside the open session.
        assertFullButton("Open", scroll = true)
        assertFullButton("Allow for session", scroll = true)
        compose.onNodeWithText("Allow for session").performClick()
        compose.onNodeWithText("Allow for session").assertIsNotEnabled()
        val once = compose.onAllNodes(hasText("Allow"))
        assertEquals(2, once.fetchSemanticsNodes().size)
        once[0].assertIsNotEnabled()
        once[1].assertIsNotEnabled()
        assertEquals(listOf("folder" to Workspace.Decision.AllowForThread), responses.calls)
        act { checkNotNull(responses.reply).invoke(true) }
        compose.onNodeWithText("Allow").assertDoesNotExist()
    }

    @Test
    fun lateApprovalCannotClearTheNextRequestOrSubmitTwice() {
        val first = PendingRequest("first", Harness.Codex, PendingRequest.Kind.Permission("Run the tests?"), "run", listOf("Yes", "No"))
        val responses = pending(first)
        responses.hold = true
        compose.onNodeWithText("Allow").performClick()
        compose.onNodeWithText("Allow").assertIsNotEnabled()
        act { app.workspace.respond("fix-auth", Workspace.Decision.Allow, requestId = first.id) }
        assertEquals(listOf("first" to Workspace.Decision.Allow), responses.calls)

        val next = first.copy(id = "next", kind = PendingRequest.Kind.Permission("Run the build?"))
        act { app.workspace.update("fix-auth") { it.copy(pending = next) } }
        compose.onNodeWithText("Run the build?").assertIsDisplayed()
        compose.onNodeWithText("Allow").assertIsEnabled()
        act { checkNotNull(responses.reply).invoke(true) }
        assertEquals(next, app.workspace.thread("fix-auth")?.pending)
        compose.onNodeWithText("Run the build?").assertIsDisplayed()
    }

    @Test
    fun binaryApprovalShowsTheRealPromptAndOpenStillWorksOffline() {
        val prompt = "Allow access to this folder?"
        val responses = pending(
            PendingRequest("folder", Harness.ClaudeCode, PendingRequest.Kind.Permission(prompt), "permission", listOf("Yes", "No")),
            open = false,
        )
        val hosts = app.workspace.hosts
        act { app.workspace.hosts = hosts.map { it.copy(link = LinkState.Connecting) } }
        assertEquals(prompt, sideChatPreview(app.workspace.thread("fix-auth")!!))
        compose.onNodeWithText(prompt).assertIsDisplayed()
        compose.onNodeWithText("Deny").assertIsNotEnabled()
        compose.onNodeWithText("Allow").assertIsNotEnabled()
        compose.onNodeWithText("Open").assertIsEnabled().performClick()
        compose.onNodeWithText("Claude Code requests approval").assertIsDisplayed()
        compose.onNodeWithText(prompt).assertIsDisplayed()
        compose.onNodeWithText("Allow for session").assertDoesNotExist()
        compose.onNodeWithText("Allow").assertIsNotEnabled()
        assertTrue(responses.calls.isEmpty())
        act { app.workspace.hosts = hosts }
        compose.onNodeWithText("Allow").assertIsEnabled().performClick()
        compose.waitForIdle()
        assertEquals(listOf("folder" to Workspace.Decision.Allow), responses.calls)
    }

    @Test
    @Config(fontScale = 2f)
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun longPermissionRequiresOpeningTheWholeCommandBeforeAllowing() {
        val prompt = "Run ./check " + "--project web ".repeat(20) + "--include-all?"
        act { width = 320 }
        val responses = pending(
            PendingRequest("checks", Harness.ClaudeCode, PendingRequest.Kind.Permission(prompt), "check", listOf("Deny", "Allow")),
            open = false,
        )
        compose.onNodeWithText("Allow").assertDoesNotExist()
        compose.onNodeWithText("Open to review").performScrollTo().performClick()
        val layouts = mutableListOf<TextLayoutResult>()
        compose.onNodeWithText(prompt).performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
        val layout = layouts.single()
        assertFalse(layout.hasVisualOverflow)
        assertEquals(prompt.length, layout.getLineEnd(layout.lineCount - 1, visibleEnd = true))
        compose.onNodeWithText("Allow for session").assertDoesNotExist()
        assertFullButton("Allow", scroll = true)
        compose.onNodeWithText("Allow").performClick()
        compose.waitForIdle()
        assertEquals(listOf("checks" to Workspace.Decision.Allow), responses.calls)
    }

    @Test
    fun planReviewSubmitsAllQuestionsAndKeepsSelectionsAcrossPages() {
        val preview = "1. Run tests\n2. Release a small batch\n3. Check results"
        val responses = pending(question(
            RequestQuestion(
                "rollout", "Review the rollout", listOf("Start the rollout", "Change the plan"),
                listOf(RequestOptionDetail("Release to a small group first", preview), RequestOptionDetail(preview = "Edit the rollout")),
            ),
            RequestQuestion("checks", "Which checks?", listOf("Unit tests", "UI tests"), multiSelect = true),
        ))
        compose.onNodeWithText("Start the rollout").assertDoesNotExist()
        compose.onNodeWithText("Review and answer").performClick()
        compose.onNodeWithText("Next").assertIsNotEnabled()
        compose.onNodeWithText("Change the plan").performClick()
        compose.onNodeWithText("Edit the rollout").assertIsDisplayed()
        compose.onNodeWithText("Start the rollout").performClick()
        compose.onNodeWithText("Release to a small group first").assertIsDisplayed()
        compose.onNodeWithText(preview).assertIsDisplayed()
        compose.onNodeWithText("Next").performClick()
        compose.onNodeWithText("Submit").assertIsNotEnabled()
        compose.onNodeWithText("Unit tests").performClick()
        compose.onNodeWithText("UI tests").performClick()
        compose.onNodeWithText("Back").performClick()
        compose.onNodeWithText("Start the rollout").assertIsSelected()
        compose.onNodeWithText("Next").performClick()
        compose.onNodeWithText("Unit tests").assertIsOn()
        compose.onNodeWithText("UI tests").assertIsOn()
        assertTrue(responses.calls.isEmpty())
        compose.onNodeWithText("Submit").performClick()
        compose.waitForIdle()
        assertEquals(listOf("request" to Workspace.Decision.Answers(listOf(
            RequestAnswer("rollout", listOf("Start the rollout")), RequestAnswer("checks", listOf("Unit tests", "UI tests")),
        ))), responses.calls)
        compose.onNodeWithText("Submit").assertDoesNotExist()
    }

    @Test
    fun writtenAnswerRetriesWithoutChangingTheChatDraft() {
        act { app.setDraft("fix-auth", "A separate follow-up") }
        val responses = pending(question(RequestQuestion("review", "Which tests?", listOf("Smoke tests", "All tests"))))
        responses.hold = true
        compose.onNodeWithText("Write an answer").performClick()
        val field = compose.onNodeWithContentDescription("Your answer")
        val option = compose.onNode(hasText("Smoke tests") and SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.RadioButton))
        field.performTextReplacement("   ")
        compose.onNodeWithText("Submit").assertIsNotEnabled()
        option.performClick()
        compose.onNodeWithText("Your text replaces the selected option.").assertDoesNotExist()
        field.performTextReplacement("  Run just the changed tests  ")
        compose.onNodeWithText("Your text replaces the selected option.").assertExists()
        compose.onNodeWithText("Submit").performClick()
        compose.onNodeWithText("Submit").assertIsNotEnabled()
        act { checkNotNull(responses.reply).invoke(false) }
        compose.waitForIdle()
        val failure = checkNotNull(app.workspace.responseError("fix-auth"))
        compose.onNodeWithText(failure).assertIsDisplayed()
        field.assertTextContains("  Run just the changed tests  ")
        option.assertIsSelected()
        val expected = "request" to Workspace.Decision.Answers(listOf(RequestAnswer("review", listOf("Run just the changed tests"))))
        assertEquals(listOf(expected), responses.calls)
        responses.hold = false
        compose.onNodeWithText("Submit").performClick()
        compose.waitForIdle()
        assertEquals(listOf(expected, expected), responses.calls)
        assertEquals("A separate follow-up", app.drafts["fix-auth"])
    }

    @Test
    @Config(fontScale = 2f, qualifiers = "w320dp-h360dp")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun writtenOverrideAndRetryStayReachableInAShortWindow() {
        checkWrittenOverride()
    }

    @Test
    @Config(fontScale = 2f, qualifiers = "w320dp-h640dp")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun writtenOverrideAndRetryStayReachableAboveTheKeyboard() {
        checkWrittenOverride(keyboardHeightDp = 280)
    }

    @Test
    @Config(fontScale = 2f, qualifiers = "w800dp-h960dp")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun writtenOverrideAndRetryStayReachableInTheTabletDialog() {
        checkWrittenOverride(keyboardHeightDp = 400)
    }

    @Test
    @Config(qualifiers = "w800dp-h960dp")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun tappingTabletQuestionTextKeepsItOpenButTheBackdropClosesIt() {
        act { width = 800 }
        val replies = pending(question(RequestQuestion("checks", "Review checks", emptyList())))
        compose.onNodeWithText("Review and answer").performClick()
        val dialog = compose.onNode(isDialog())
        compose.onNode(hasText("Review checks") and hasAnyAncestor(isDialog()))
            .assertHasNoClickAction().performTouchInput { click() }
        dialog.assertExists()
        dialog.performTouchInput { click(Offset(10f, 10f)) }
        compose.waitForIdle()
        dialog.assertDoesNotExist()
        compose.onNodeWithText("Review and answer").assertIsDisplayed()
        assertTrue(replies.calls.isEmpty())
    }

    private fun checkWrittenOverride(keyboardHeightDp: Int = 0) {
        act { width = compose.activity.resources.configuration.screenWidthDp }
        val responses = pending(question(
            RequestQuestion("checks", "Which checks?", listOf("Unit tests", "UI tests"), multiSelect = true),
        ))
        responses.hold = true
        compose.onNodeWithText("Review and answer").performScrollTo().performClick()
        for (choice in listOf("Unit tests", "UI tests")) {
            compose.onNodeWithText(choice).performScrollTo().performClick().assertIsOn()
        }
        val field = compose.onNodeWithContentDescription("Your answer")
        val submit = compose.onNodeWithText("Submit")
        field.performScrollTo().performClick()
        if (keyboardHeightDp > 0) {
            // A picker has its own window. Deliver the inset to that window,
            // then check the action actually moved before using it.
            val original = submit.fetchSemanticsNode().boundsInWindow
            val keyboard = with(compose.density) { keyboardHeightDp.dp.roundToPx() }
            val keyboardTop = compose.runOnIdle {
                val dialog = checkNotNull(ShadowDialog.getLatestDialog())
                val window = checkNotNull(dialog.window).decorView
                val insets = WindowInsets.Builder()
                    .setInsets(WindowInsets.Type.ime(), Insets.of(0, 0, 0, keyboard))
                    .setVisible(WindowInsets.Type.ime(), true)
                    .build()
                window.dispatchApplyWindowInsets(insets)
                window.height - keyboard
            }
            compose.waitForIdle()
            val moved = submit.fetchSemanticsNode().boundsInWindow
            assertTrue("The keyboard must cover the old position", original.bottom > keyboardTop)
            assertTrue("Submit at $moved overlaps the keyboard at $keyboardTop", moved.bottom <= keyboardTop)
            field.assertIsFocused().assertIsDisplayed()
        }
        field.performTextInput("Unit first")
        field.assertIsFocused().assertIsDisplayed().assertTextContains("Unit first")
        val note = compose.onNodeWithText("Your text replaces the selected options.")
        if (!note.isDisplayed()) note.performScrollTo()
        note.assertIsDisplayed().assertHasNoClickAction()
        assertFullButton("Submit")
        submit.performClick()
        act { checkNotNull(responses.reply).invoke(false) }
        val error = compose.onNodeWithText(checkNotNull(app.workspace.responseError("fix-auth")))
        error.assertIsDisplayed().assertHasNoClickAction()
        val buttonBounds = submit.fetchSemanticsNode().boundsInRoot
        field.assertIsDisplayed().assertTextContains("Unit first").assertHeightIsAtLeast(32.dp)
        val answerRect = field.fetchSemanticsNode().boundsInWindow
        val errorRect = error.fetchSemanticsNode().boundsInWindow
        val actionRect = submit.fetchSemanticsNode().boundsInWindow
        assertTrue("Answer $answerRect, warning $errorRect, action $actionRect", answerRect.bottom <= errorRect.top && errorRect.bottom <= actionRect.top)
        assertEquals(field.fetchSemanticsNode().size.height.toFloat(), answerRect.height, 1f)
        assertEquals(buttonBounds, submit.fetchSemanticsNode().boundsInRoot)
        responses.hold = false
        submit.assertIsEnabled().performClick()
        compose.waitForIdle()
        val expected = "request" to Workspace.Decision.Answers(listOf(RequestAnswer("checks", listOf("Unit first"))))
        assertEquals(listOf(expected, expected), responses.calls)
    }

    @Test
    @Config(fontScale = 2f, qualifiers = "w320dp-h640dp")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun largeTextReviewLetsAnOfflineReaderReachTheLastQuestion() {
        val preview = "Build the app\n".repeat(12) + "Review both phones"
        act { width = 320 }
        val responses = pending(question(
            RequestQuestion("plan", "Review the rollout", listOf("Use this plan"), listOf(RequestOptionDetail(preview = preview))),
            RequestQuestion("note", "Add a note", emptyList()),
        ))
        act { app.workspace.hosts = app.workspace.hosts.map { it.copy(link = LinkState.Connecting) } }
        compose.onNodeWithText("Review and answer").performScrollTo().performClick()
        compose.onNodeWithText("Reconnect to submit your answer.").assertIsDisplayed()
        val next = compose.onNodeWithText("Next").assertIsEnabled().fetchSemanticsNode().boundsInRoot
        compose.onNodeWithContentDescription("Your answer").performScrollTo().assertIsDisplayed()
        assertEquals(next, compose.onNodeWithText("Next").fetchSemanticsNode().boundsInRoot)
        compose.onNodeWithText("Next").performClick()
        compose.onNodeWithText("Add a note").assertIsDisplayed()
        compose.onNodeWithContentDescription("Your answer").performTextReplacement("Check the tablet too")
        compose.onNodeWithText("Submit").assertIsNotEnabled()
        compose.onNodeWithText("Back").assertIsEnabled().performClick()
        compose.onNodeWithText("Use this plan").assertIsDisplayed()
        assertTrue(responses.calls.isEmpty())
    }

    @Test
    fun multilineQuestionKeepsPrefillAndAllowsAnIntentionalEmptyDocument() {
        val initial = "  Keep indentation\n"
        val responses = pending(question(RequestQuestion("edit", "Edit the note", emptyList(), multiline = true, prefill = initial)))
        compose.onNodeWithText("Review and answer").performClick()
        compose.onNodeWithContentDescription("Your answer").assertTextContains(initial).performTextReplacement("")
        compose.onNodeWithText("Submit").assertIsEnabled().performClick()
        compose.waitForIdle()
        assertEquals(listOf("request" to Workspace.Decision.Answers(listOf(RequestAnswer("edit", listOf(""))))), responses.calls)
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
