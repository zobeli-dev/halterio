package dev.halterio.android

import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.AttentionGroup
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Harness
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Organization
import dev.halterio.android.model.Project
import dev.halterio.android.model.SideChats
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.Workspace
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant

/**
 * Side chats (Phase 7 O4) through mobile-link's shared rules, loaded from a
 * host build (`buildHostLink`), so these run the Rust the phones ship.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class SideChatTests {
    private val dispatcher = StandardTestDispatcher()
    private fun demo(): Workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(dispatcher))

    private val now = Instant.ofEpochSecond(1_800_000_000)
    private fun thread(id: String, indicator: ChatIndicator, age: Long, parent: String? = null, branch: String = "main") = ThreadSummary(
        id, "h", Project("p", "web-app", listOf("main")), id, branch, 0, 0,
        ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high"), AccessMode.AcceptEdits, indicator, null,
        now.minusSeconds(age), parentId = parent,
    )

    @Test fun theRustRulesSeeKotlinThreads() {
        val families = SideChats.families(
            listOf(
                thread("lead", ChatIndicator.Working, 0),
                thread("ask", ChatIndicator.AwaitingInput, 30, "lead"),
                thread("run", ChatIndicator.Working, 5, "lead", branch = "halterio/run"),
                thread("done", ChatIndicator.Completed, 10, "lead"),
            ),
        )
        val lead = families.getValue("lead")
        assertTrue(lead.topLevel)
        assertFalse(families.getValue("ask").topLevel)
        assertEquals(ChatIndicator.AwaitingInput, SideChats.indicator(lead.attention))
        assertEquals("3 side", lead.rollup)
        assertEquals("1 needs you", lead.rollupNeedsYou)
        assertEquals("ask", lead.blocked)
        assertEquals(listOf("ask", "run", "done"), lead.sideChats.map { it.id })
        assertEquals(listOf("Needs you", "Running", "Done"), lead.sideChats.map { it.pill })
        assertEquals(listOf(null, "halterio/run", null), lead.sideChats.map { it.branch })
        assertEquals(listOf("ask", "run"), lead.stopAll)
    }

    @Test fun sideChatsLeaveTheListAndLiftTheirParentIntoNeedsYou() {
        val workspace = demo()
        val sections = workspace.sections(Organization.Attention, null, "")
        val listed = sections.flatMap { it.threads }.map { it.id }
        assertFalse(listed.any { it in setOf("ios-snapshots", "ios-icons", "ios-readme") })
        // The idle parent sits in Needs you; its own row status stays idle.
        val needsYou = sections.first { it.group == AttentionGroup.NeedsYou }.threads.map { it.id }
        assertTrue("ios-app" in needsYou)
        assertEquals(ChatIndicator.Idle, workspace.thread("ios-app")?.indicator)
        // fix-auth, ios-tokens, ios-app and the bug Scout (whose crew waits
        // on an answer); the side chats themselves don't count.
        assertEquals(4, workspace.needsYouCount)
        assertEquals("ios-snapshots", workspace.family("ios-app")?.blocked)
    }

    @Test fun answeringTheSideChatPutsTheParentBack() {
        val workspace = demo()
        workspace.respond("ios-snapshots", Workspace.Decision.Answer("Record new"))
        assertNull(workspace.family("ios-app")?.blocked)
        assertEquals(ChatIndicator.Idle, workspace.attention(workspace.thread("ios-app")!!))
        assertEquals(3, workspace.needsYouCount)
    }

    @Test fun stopAllStopsTheRunningAndBlockedSideChats() {
        val workspace = demo()
        assertEquals(listOf("ios-snapshots", "ios-icons"), workspace.family("ios-app")?.stopAll)
        workspace.stopSideChats("ios-app")
        assertEquals(ChatIndicator.Idle, workspace.thread("ios-snapshots")?.indicator)
        assertNull(workspace.thread("ios-snapshots")?.pending)
        assertEquals(ChatIndicator.Idle, workspace.thread("ios-icons")?.indicator)
        assertEquals(ChatIndicator.Completed, workspace.thread("ios-readme")?.indicator)
        assertTrue(workspace.family("ios-app")?.stopAll.orEmpty().isEmpty())
    }

    @Test fun settledSideChatsStayOutOfSettled() {
        val workspace = demo()
        workspace.archive("ios-readme")
        assertTrue(workspace.settled(null, "").isEmpty())
        assertEquals("2 side", workspace.family("ios-app")?.rollup)
    }
}
