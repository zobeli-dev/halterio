package dev.halterio.android

import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.AttentionGroup
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.EmptySessions
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.Harness
import dev.halterio.android.model.LinkState
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Organization
import dev.halterio.android.model.Project
import dev.halterio.android.model.ThreadSections
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.emptySessions
import dev.halterio.android.design.ProjectPalette
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.time.Instant

/** Mirrors `halterio_proto::view` tests: urgency order and the held open row. */
class AttentionGroupTests {
    @Test fun indicatorsMapToTheDesktopGroups() {
        assertEquals(AttentionGroup.NeedsYou, AttentionGroup.of(ChatIndicator.AwaitingInput))
        assertEquals(AttentionGroup.NeedsYou, AttentionGroup.of(ChatIndicator.Errored))
        assertEquals(AttentionGroup.NeedsYou, AttentionGroup.of(ChatIndicator.Completed))
        assertEquals(AttentionGroup.Running, AttentionGroup.of(ChatIndicator.Working))
        assertEquals(AttentionGroup.Recent, AttentionGroup.of(ChatIndicator.Idle))
    }

    @Test fun anOpenRowMovesUpButNeverDown() {
        // Opening a finished session (completed → seen → idle) keeps it in place.
        assertEquals(AttentionGroup.NeedsYou, AttentionGroup.of(ChatIndicator.Idle, AttentionGroup.NeedsYou))
        assertEquals(AttentionGroup.NeedsYou, AttentionGroup.of(ChatIndicator.Working, AttentionGroup.NeedsYou))
        // A more urgent state still wins.
        assertEquals(AttentionGroup.NeedsYou, AttentionGroup.of(ChatIndicator.AwaitingInput, AttentionGroup.Recent))
        assertEquals(AttentionGroup.Recent, AttentionGroup.of(ChatIndicator.Idle, null))
    }

    @Test fun sectionsAreUrgencyOrderedAndRecencySortedWithIdTiebreak() {
        val now = Instant.ofEpochSecond(1_800_000_000)
        val project = Project("p", "web-app", listOf("main"))
        fun thread(id: String, indicator: ChatIndicator, age: Long, archived: Boolean = false) = ThreadSummary(
            id, "h", project, id, "main", 0, 0, ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high"),
            AccessMode.AcceptEdits, indicator, null, now.minusSeconds(age), archived = archived,
        )
        val sections = ThreadSections.make(
            listOf(
                thread("b", ChatIndicator.Idle, 10), thread("a", ChatIndicator.Idle, 10), thread("run", ChatIndicator.Working, 5),
                thread("ask", ChatIndicator.AwaitingInput, 50), thread("old", ChatIndicator.Errored, 500),
                thread("gone", ChatIndicator.AwaitingInput, 1, archived = true),
            ),
            Organization.Attention, emptyList(),
        )
        assertEquals(listOf(AttentionGroup.NeedsYou, AttentionGroup.Running, AttentionGroup.Recent), sections.map { it.group })
        assertEquals(listOf("ask", "old"), sections[0].threads.map { it.id })
        assertEquals(listOf("a", "b"), sections[2].threads.map { it.id })
    }
}

class FormattingTests {
    @Test fun compactCountsMatchTheSidebar() {
        assertEquals("999", Formatting.compactCount(999))
        assertEquals("1k", Formatting.compactCount(1000))
        assertEquals("1.2k", Formatting.compactCount(1234))
        assertEquals("1.2k", Formatting.compactCount(1299))
        assertEquals("25.6k", Formatting.compactCount(25_600))
        assertEquals("250k", Formatting.compactCount(250_000))
    }

    @Test fun ages() {
        val now = Instant.ofEpochSecond(1_800_000_000)
        assertEquals("now", Formatting.age(now.minusSeconds(30), now))
        assertEquals("4m", Formatting.age(now.minusSeconds(4 * 60), now))
        assertEquals("3h", Formatting.age(now.minusSeconds(3 * 3600), now))
        assertEquals("2d", Formatting.age(now.minusSeconds(2 * 86400), now))
        assertEquals("seen 2 h ago", Formatting.lastSeen(now.minusSeconds(7200), now))
    }

    @Test fun projectMonograms() {
        assertEquals("WA", Project("1", "web-app", emptyList()).monogram)
        assertEquals("AP", Project("2", "api", emptyList()).monogram)
        assertEquals("DT", Project("3", "design_tokens", emptyList()).monogram)
    }

    @Test fun monogramColorsHashLikeIos() {
        // FNV-1a of "web-app" is 0xCCB053A7; mod 8 = 7, the same slot as on iOS.
        assertEquals(7, ProjectPalette.index("web-app"))
        assertEquals(ProjectPalette.index("api"), ProjectPalette.index("api"))
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class WorkspaceTests {
    private val dispatcher = StandardTestDispatcher()

    private fun demo(): Workspace = DemoBackend.makeWorkspace(
        speed = 0.0,
        resource = { File("../../ios/Halterio/Resources/Demo/$it").takeIf(File::exists)?.readText() },
        scope = CoroutineScope(dispatcher),
    )

    private fun settle() = dispatcher.scheduler.advanceUntilIdle()

    private fun users(workspace: Workspace, id: String) =
        workspace.transcripts[id].orEmpty().filterIsInstance<TranscriptEntry.User>().map { it.text }

    @Test fun anEmptyListDistinguishesPairingConnectingAndOfflineFromNoSessions() {
        val workspace = demo()
        val online = workspace.host("studio")!!
        val offline = workspace.host("build-box")!!
        val saved = workspace.thread("rate-limit")!!.copy(saved = true)
        workspace.threads = emptyList()
        workspace.hosts = emptyList()
        assertEquals(EmptySessions.NoComputers, workspace.emptySessions(filtered = true))
        workspace.hosts = listOf(offline)
        assertEquals(EmptySessions.Offline, workspace.emptySessions(filtered = false))
        workspace.hosts = listOf(offline, online.copy(link = LinkState.Connecting))
        assertEquals(EmptySessions.Connecting, workspace.emptySessions(filtered = false))
        workspace.hosts = listOf(offline, online)
        assertEquals(EmptySessions.NoSessions, workspace.emptySessions(filtered = false))

        // A no-match search over saved rows must still offer a way back while offline.
        workspace.hosts = listOf(offline)
        workspace.threads = listOf(saved)
        assertEquals(EmptySessions.Filtered, workspace.emptySessions(filtered = true))
        assertTrue(workspace.sections(Organization.Attention, null, "#219").single().threads.single().saved)
    }

    @Test fun sessionSearchMatchesEveryWordWithinOneRowAcrossGroupsAndShelves() {
        val workspace = demo()
        fun listed(query: String, host: String? = null) =
            workspace.sections(Organization.Attention, host, query).flatMap { it.threads }.map { it.id }

        assertEquals(listed(""), listed(" \n\t "))
        assertEquals(listOf("ios-app"), listed("  #54\tHALTERIO  feat/ios-app "))
        assertTrue(listed("feat/ios-app #54", "air").isEmpty())
        assertTrue(listed("fix/token-refresh #54").isEmpty())
        assertEquals(listOf("rate-limit"), listed("rate-limit #219", "build-box")) // offline
        assertEquals(listOf("hive-quill"), workspace.hiveSection(null, "Quill docs-site").map { it.id })
        assertEquals(listOf("review-214"), workspace.snoozed(null, "main web-app #214").map { it.id })
        workspace.archive("docs-search")
        assertEquals(listOf("docs-search"), workspace.settled("studio", "main layout docs-site").map { it.id })
    }

    @Test fun allowClearsTheRequestAndRunsTheTurn() {
        val workspace = demo()
        assertNotNull(workspace.thread("fix-auth")?.pending)
        workspace.respond("fix-auth", Workspace.Decision.Allow)
        assertNull(workspace.thread("fix-auth")?.pending)
        assertEquals(ChatIndicator.Working, workspace.thread("fix-auth")?.indicator)
        settle()
        // Not open on screen, so the finished turn is unseen.
        assertEquals(ChatIndicator.Completed, workspace.thread("fix-auth")?.indicator)
    }

    @Test fun sendingWhileRunningQueuesUnlessSteering() {
        val workspace = demo()
        workspace.send("also update the docs", "dark-mode")
        assertEquals(listOf("also update the docs"), workspace.queued["dark-mode"])
        workspace.send("use the system setting instead", "dark-mode", steer = true)
        assertEquals(listOf("also update the docs"), workspace.queued["dark-mode"])
        assertEquals("use the system setting instead", users(workspace, "dark-mode").last())
    }

    @Test fun aFinishedTurnOnScreenIsSeenAndTheQueueDrains() {
        val workspace = demo()
        workspace.open("docs-search")
        workspace.send("first", "docs-search")
        workspace.send("second", "docs-search")
        assertEquals(listOf("second"), workspace.queued["docs-search"])
        settle()
        assertTrue(workspace.queued["docs-search"].orEmpty().isEmpty())
        assertEquals(ChatIndicator.Idle, workspace.thread("docs-search")?.indicator)
        assertEquals(listOf("first", "second"), users(workspace, "docs-search").takeLast(2))
    }

    @Test fun settledSessionsListApartAndComeBackWhenContinued() {
        val workspace = demo()
        workspace.archive("docs-search")
        assertEquals(listOf("docs-search"), workspace.settled(null, "").map { it.id })
        assertFalse(workspace.sections(Organization.Attention, null, "").flatMap { it.threads }.any { it.id == "docs-search" })
        assertEquals(1, workspace.settled(null, "layout").size)
        workspace.send("one more thing", "docs-search")
        assertTrue(workspace.settled(null, "").isEmpty())
    }

    @Test fun newSessionsGetAWorktreeBranchAndStartRunning() {
        val workspace = demo()
        val project = workspace.host("studio")!!.projects[0]
        val id = workspace.createThread(
            "studio", project, "main", newWorktree = true,
            model = ModelChoice(Harness.Codex, "GPT-5.5", "low"), access = AccessMode.AcceptEdits,
            prompt = "Write an e2e test for the sign-out flow on Safari\nand run it",
        )
        val thread = workspace.thread(id)
        assertEquals("Write an e2e test for the sign-out flow on Safari", thread?.title)
        assertEquals("halterio/write-an-e2e-test", thread?.branch)
        assertEquals(ChatIndicator.Working, thread?.indicator)
    }

    @Test fun demoPullRequestsLoadThroughTheirComputer() {
        val workspace = demo()
        // build-box is offline, but what it fetched before is still there.
        assertEquals(219, workspace.changeRequests[dev.halterio.android.model.DemoData.PR219]?.detail?.number)
    }
}
