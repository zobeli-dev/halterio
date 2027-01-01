package dev.halterio.android

import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Harness
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.Workspace
import dev.halterio.android.notifications.NotificationCategory
import dev.halterio.android.notifications.NotificationEvent
import dev.halterio.android.notifications.NotificationPlan
import dev.halterio.android.notifications.NotificationPreferences
import dev.halterio.android.notifications.NotificationRules
import dev.halterio.android.notifications.NotificationRules.Snapshot
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Which session changes notify (docs/design/mobile-app.md §4.9). The same
 * cases as the iOS app's `NotificationTests`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class NotificationRulesTests {
    private val all = NotificationPreferences(categories = NotificationCategory.entries.toSet())

    private fun session(
        indicator: ChatIndicator, id: String = "chat-1", host: String = "studio", pending: PendingRequest? = null, archived: Boolean = false,
    ) = Snapshot(id, host, "Fix the login redirect", indicator, pending, archived)

    private fun permission(id: String = "req-1") = PendingRequest(id, Harness.ClaudeCode, PendingRequest.Kind.Permission("pnpm test"))

    private fun plan(
        old: Snapshot, new: Snapshot, preferences: NotificationPreferences = all, onScreen: String? = null, snoozed: Set<String> = emptySet(),
    ): NotificationPlan = NotificationRules.plan(
        listOf(old), listOf(new),
        NotificationRules.Context(preferences, onScreen, snoozed, mapOf("studio" to "Studio")),
    )

    // Which events notify

    @Test fun aPermissionRequestIsAnswerable() {
        val event = plan(session(ChatIndicator.Working), session(ChatIndicator.AwaitingInput, pending = permission())).deliver.first()
        assertEquals(NotificationEvent.Kind.Permission("req-1", "pnpm test"), event.kind)
        assertEquals(NotificationCategory.NeedsYou, event.category)
        assertEquals("Studio", event.computer)
        assertEquals("Wants to run pnpm test", event.body)
        assertEquals("req-1", event.requestId)
        assertEquals("halterio://thread/studio/chat-1", event.uri)
    }

    @Test fun approvalQuestionsKeepTheirWordingAndLongCommandsOpenTheSession() {
        fun event(prompt: String) = plan(
            session(ChatIndicator.Working),
            session(ChatIndicator.AwaitingInput, pending = permission().copy(kind = PendingRequest.Kind.Permission(prompt))),
        ).deliver.single()
        assertEquals("Run the checks?", event("Run the checks?").body)
        for (prompt in listOf("Check changes\nthen run the tests?", "a".repeat(65), "  ")) {
            assertEquals(NotificationEvent.Kind.Question("req-1", prompt), event(prompt).kind)
        }
    }

    @Test fun aQuestionOpensTheSession() {
        val question = PendingRequest("q-1", Harness.Codex, PendingRequest.Kind.Question("Which branch?", listOf("main", "dev")))
        val event = plan(session(ChatIndicator.Working), session(ChatIndicator.AwaitingInput, pending = question)).deliver.first()
        assertEquals(NotificationEvent.Kind.Question("q-1", "Which branch?"), event.kind)
        assertEquals("Which branch?", event.body)
    }

    @Test fun finishedAndFailedNotifyOnceOnTheWayIn() {
        assertEquals(listOf(NotificationEvent.Kind.Finished), plan(session(ChatIndicator.Working), session(ChatIndicator.Completed)).deliver.map { it.kind })
        assertEquals(listOf(NotificationEvent.Kind.Failed), plan(session(ChatIndicator.Working), session(ChatIndicator.Errored)).deliver.map { it.kind })
        // Staying there says nothing new.
        assertTrue(plan(session(ChatIndicator.Completed), session(ChatIndicator.Completed)).isEmpty)
        assertTrue(plan(session(ChatIndicator.Errored), session(ChatIndicator.Errored)).isEmpty)
        // Starting or going idle never notifies.
        assertTrue(plan(session(ChatIndicator.Idle), session(ChatIndicator.Working)).deliver.isEmpty())
        assertTrue(plan(session(ChatIndicator.Working), session(ChatIndicator.Idle)).deliver.isEmpty())
    }

    @Test fun aNewRequestInTheSameWaitNotifiesAgain() {
        val first = session(ChatIndicator.AwaitingInput, pending = permission("req-1"))
        assertTrue(plan(first, first).isEmpty)
        assertEquals(1, plan(first, session(ChatIndicator.AwaitingInput, pending = permission("req-2"))).deliver.size)
    }

    @Test fun aWaitWithoutItsRequestYetSaysNeedsYouThenTheRequest() {
        val waiting = session(ChatIndicator.AwaitingInput)
        val first = plan(session(ChatIndicator.Working), waiting).deliver
        assertEquals(listOf<NotificationEvent.Kind>(NotificationEvent.Kind.Waiting), first.map { it.kind })
        assertEquals("Waiting on you.", first.single().body)
        assertNull(first.single().requestId)
        // The request arriving makes it answerable.
        assertEquals(
            listOf(NotificationCategory.NeedsYou),
            plan(waiting, session(ChatIndicator.AwaitingInput, pending = permission())).deliver.map { it.category },
        )
    }

    @Test fun aSessionThatFirstAppearsNeverNotifies() {
        // A computer connecting, or the app starting: old news, not a change.
        val result = NotificationRules.plan(
            emptyList(),
            listOf(session(ChatIndicator.AwaitingInput, pending = permission()), session(ChatIndicator.Completed, id = "chat-2")),
            NotificationRules.Context(all),
        )
        assertTrue(result.isEmpty)
    }

    // The open session

    @Test fun theSessionOnScreenNeverNotifies() {
        val result = plan(session(ChatIndicator.Working), session(ChatIndicator.Completed), onScreen = "chat-1")
        assertTrue(result.deliver.isEmpty())
        assertEquals(listOf("chat-1"), result.withdraw)
        // Another session still does.
        assertEquals(1, plan(session(ChatIndicator.Working), session(ChatIndicator.Completed), onScreen = "chat-9").deliver.size)
    }

    @Test fun archivedAndSnoozedSessionsStayQuiet() {
        assertTrue(plan(session(ChatIndicator.Working), session(ChatIndicator.Completed, archived = true)).deliver.isEmpty())
        assertTrue(plan(session(ChatIndicator.Working), session(ChatIndicator.Errored), snoozed = setOf("chat-1")).deliver.isEmpty())
    }

    // The switches

    @Test fun eachCategoryHasItsSwitch() {
        val onlyNeedsYou = NotificationPreferences(categories = setOf(NotificationCategory.NeedsYou))
        assertEquals(1, plan(session(ChatIndicator.Working), session(ChatIndicator.AwaitingInput, pending = permission()), onlyNeedsYou).deliver.size)
        assertTrue(plan(session(ChatIndicator.Working), session(ChatIndicator.Completed), onlyNeedsYou).deliver.isEmpty())
        assertTrue(plan(session(ChatIndicator.Working), session(ChatIndicator.Errored), onlyNeedsYou).deliver.isEmpty())
        // Nothing switched on (the start, or Android said no): nothing.
        assertTrue(
            plan(session(ChatIndicator.Working), session(ChatIndicator.AwaitingInput, pending = permission()), NotificationPreferences()).deliver.isEmpty(),
        )
    }

    @Test fun aComputerSwitchedOffNeverNotifies() {
        val preferences = all.copy(mutedComputers = setOf("studio"))
        assertTrue(plan(session(ChatIndicator.Working), session(ChatIndicator.Errored), preferences).deliver.isEmpty())
        assertEquals(
            1,
            plan(session(ChatIndicator.Working, host = "air"), session(ChatIndicator.Errored, host = "air"), preferences).deliver.size,
        )
        assertTrue(preferences.allows(NotificationCategory.Failed, "air"))
        assertFalse(preferences.allows(NotificationCategory.Failed, "studio"))
    }

    // Taking notifications back

    @Test fun anAnsweredOrSeenSessionLosesItsNotification() {
        // Answered on the desktop.
        assertEquals(listOf("chat-1"), plan(session(ChatIndicator.AwaitingInput, pending = permission()), session(ChatIndicator.Working)).withdraw)
        // Seen on the desktop.
        assertEquals(listOf("chat-1"), plan(session(ChatIndicator.Completed), session(ChatIndicator.Idle)).withdraw)
        // Archived, or gone.
        assertEquals(listOf("chat-1"), plan(session(ChatIndicator.Errored), session(ChatIndicator.Errored, archived = true)).withdraw)
        val gone = NotificationRules.plan(listOf(session(ChatIndicator.Completed)), emptyList(), NotificationRules.Context(all))
        assertEquals(listOf("chat-1"), gone.withdraw)
        // Nothing was up: nothing to take back.
        assertTrue(plan(session(ChatIndicator.Working), session(ChatIndicator.Idle)).withdraw.isEmpty())
    }

    // Links

    @Test fun threadLinksRoundTrip() {
        val uri = NotificationRules.threadUri("studio", "chat 1")
        assertEquals("halterio://thread/studio/chat%201", uri)
        assertEquals("studio" to "chat 1", NotificationRules.parseThreadUri(uri))
        assertEquals("host/with" to "chat?#é", NotificationRules.parseThreadUri(NotificationRules.threadUri("host/with", "chat?#é")))
        assertNull(NotificationRules.parseThreadUri("halterio://pair?x=1"))
        assertNull(NotificationRules.parseThreadUri("halterio://thread/only-one"))
        assertNull(NotificationRules.parseThreadUri("halterio://thread/a/b/c"))
        assertNull(NotificationRules.parseThreadUri("halterio://thread/a/%4"))
    }

    // The workspace's side of it

    @Test fun theWorkspaceTellsTheOldListAndAnswersNow() = runTest {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher()))
        val waiting = workspace.threads.first { it.pending != null }
        val changes = mutableListOf<Pair<List<ThreadSummary>, List<ThreadSummary>>>()
        workspace.onThreadsChange = { old -> changes += old to workspace.threads }

        assertTrue(workspace.respondNow(waiting.id, Workspace.Decision.Allow))
        assertNull(workspace.thread(waiting.id)?.pending)
        val (before, after) = changes.last()
        assertNotNull(before.first { it.id == waiting.id }.pending)
        // The rules see the answer and take the notification back.
        val plan = NotificationRules.plan(before.map(::Snapshot), after.map(::Snapshot), NotificationRules.Context(all))
        assertTrue(waiting.id in plan.withdraw)
        // Nothing left to answer.
        assertFalse(workspace.respondNow(waiting.id, Workspace.Decision.Deny))
    }
}
