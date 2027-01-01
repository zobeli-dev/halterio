package dev.halterio.android

import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.WireEntry
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Harness
import dev.halterio.android.model.RequestAnswer
import dev.halterio.android.model.Workspace.Decision
import dev.halterio.android.model.answersFor
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The iOS suite uses the same wire cases, including Codex's binary approval. */
class RequestMappingTests {
    private val entries = parseJson(fixture("input-requests")).objects.mapNotNull(WireEntry::decode)

    private fun request(id: String) = requireNotNull(LiveMapping.pendingRequest(entries.filter { it.id == id }, Harness.Codex))

    @Test fun quickDecisionsRequireAnExactScope() {
        val binary = request("binary")
        assertEquals("Run pnpm test?", binary.displayPrompt)
        assertFalse(binary.allowsSession)
        assertNull(binary.answersFor(Decision.AllowForThread))
        assertEquals(listOf(RequestAnswer("run", listOf("Yes"))), binary.answersFor(Decision.Allow))
        assertEquals(listOf(RequestAnswer("run", listOf("No"))), binary.answersFor(Decision.Deny))
        assertNull(binary.answersFor(Decision.Answer("Yes")))
        val scoped = request("scoped")
        assertTrue(scoped.allowsSession)
        assertEquals(listOf("Allow once"), scoped.answersFor(Decision.Allow)?.single()?.labels)
        assertEquals(listOf("Allow for this thread"), scoped.answersFor(Decision.AllowForThread)?.single()?.labels)
        assertNull(LiveMapping.label(Decision.Allow, listOf("Allow always", "Deny")))
        assertNull(LiveMapping.label(Decision.Allow, listOf("Allow for this session", "Deny")))
    }

    @Test fun customOptionsPollsAndPreviewsKeepTheirOwnWords() {
        for (id in listOf("custom", "poll", "preview")) {
            val item = request(id)
            assertEquals(1, item.questions.size)
            assertFalse(item.allowsSession)
            assertNull(item.answersFor(Decision.Allow))
            assertNull(item.answersFor(Decision.Deny))
            assertEquals(item.options, item.questions.single().options)
        }
        assertEquals(listOf("No"), request("poll").answersFor(Decision.Answer("No"))?.single()?.labels)
        val preview = request("preview")
        assertTrue(preview.needsReview)
        assertNull(preview.answersFor(Decision.Answer("Yes")))
    }

    @Test fun aFormRequiresEveryPageAndKeepsTheOriginalQuestionIds() {
        val item = request("review")
        assertTrue(item.needsReview)
        assertEquals(listOf("plan", "checks", "notes"), item.questions.map { it.id })
        assertEquals("Start with tests", item.questions.first().optionDetails.first().description)
        assertEquals("1. Cover search\n2. Fix search", item.questions.first().optionDetails.first().preview)
        assertTrue(item.questions[1].multiSelect)
        assertEquals("Draft\n\nNotes", item.questions[2].prefill)
        val answers = listOf(
            RequestAnswer("plan", listOf("Yes")),
            RequestAnswer("checks", listOf("Unit", "Interface")),
            RequestAnswer("notes", listOf("")),
        )
        assertEquals(answers, item.answersFor(Decision.Answers(answers)))
        assertNull(item.answersFor(Decision.Answers(answers.take(1))))
        assertNull(item.answersFor(Decision.Answers(answers.reversed())))
        assertNull(item.answersFor(Decision.Answer("Yes")))
        val name = request("ordinary")
        assertNull(name.answersFor(Decision.Answers(listOf(RequestAnswer("name", listOf("  "))))))
        val written = listOf(RequestAnswer("name", listOf("Studio")))
        assertEquals(written, name.answersFor(Decision.Answers(written)))
    }

    @Test fun aFailedOfflineOrReplacedApprovalCannotClearTheRequest() = runTest {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher()))
        val id = "fix-auth"
        val pending = request("binary")
        workspace.update(id) { it.copy(pending = pending) }
        workspace.respond(id, Decision.AllowForThread, pending.id)
        assertEquals(pending, workspace.thread(id)?.pending)
        workspace.respond(id, Decision.Allow, "stale")
        assertEquals(pending, workspace.thread(id)?.pending)
        val hosts = workspace.hosts
        workspace.hosts = emptyList()
        assertFalse(workspace.respondNow(id, Decision.Allow, pending.id))
        assertEquals(pending, workspace.thread(id)?.pending)
        workspace.hosts = hosts
        workspace.update(id) { it.copy(pending = pending.copy(id = "demo-failed")) }
        assertFalse(workspace.respondNow(id, Decision.Allow, "demo-failed"))
        assertNotNull(workspace.responseError(id))
        assertFalse(workspace.isAnswering(id))
        assertEquals("demo-failed", workspace.thread(id)?.pending?.id)
        workspace.update(id) { it.copy(pending = pending) }
        assertNull(workspace.responseError(id))
        assertTrue(workspace.respondNow(id, Decision.Allow, pending.id))
        assertNull(workspace.thread(id)?.pending)
    }
}
