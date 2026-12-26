package dev.halterio.android

import dev.halterio.android.link.DecodedStreamBridge
import dev.halterio.android.link.HostConnection
import dev.halterio.android.link.LinkIdentity
import dev.halterio.android.link.LiveBackend
import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.PairedHost
import dev.halterio.android.link.PairedHostStore
import dev.halterio.android.link.WireEntry
import dev.halterio.android.link.WireTranscript
import dev.halterio.android.link.decodeTranscriptFrame
import dev.halterio.android.link.WireTranscriptFrame
import dev.halterio.android.link.drainQueued
import dev.halterio.android.link.ffi.PairingDevice
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.Attachments
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.Harness
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Project
import dev.halterio.android.model.ThreadSummary
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import kotlinx.serialization.json.JsonObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertSame
import org.junit.Before
import org.junit.Test
import java.nio.file.Files
import java.time.Instant

/** `LiveBackend.rebuild` without a computer: a connection that never dials, fed frames as its watch would deliver them. */
@OptIn(ExperimentalCoroutinesApi::class)
class LiveRebuildTests {
    @Before fun main() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @After fun reset() = Dispatchers.resetMain()

    private fun rig(): Triple<Workspace, LiveBackend, HostConnection> {
        val store = PairedHostStore(null)
        val live = LiveBackend(store, LinkIdentity(Files.createTempDirectory("link").toFile()), PairingDevice("Pixel", "android", "0"))
        val workspace = Workspace(isDemo = false)
        live.attach(workspace)
        val paired = PairedHost("mac", "Mac", ByteArray(0), "", emptyList(), listOf("drive"), Instant.now())
        store.upsert(paired)
        val connection = HostConnection("mac", paired, null, live)
        live.connections["mac"] = connection
        return Triple(workspace, live, connection)
    }

    private fun frame(json: String) = WireTranscriptFrame.decode(parseJson(json) as JsonObject)

    private fun placeholder(id: String) = ThreadSummary(
        id, "mac", Project.None, "New session", null, 0, 0, ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high"),
        AccessMode.AcceptEdits, ChatIndicator.Working, null, Instant.now(),
    )

    @Test fun anUnchangedRebuildWritesNothing() {
        val (workspace, live, connection) = rig()
        connection.placeholders["p"] = placeholder("p")
        var threadWrites = 0
        workspace.onThreadsChange = { threadWrites++ }
        connection.receiveTranscript(listOf(frame("""{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"hi"}]}]}""")), "c")
        live.rebuild()
        assertEquals(1, threadWrites)
        val rows = workspace.transcripts.getValue("c")
        assertEquals(listOf(TranscriptEntry.User("u", "hi")), rows)
        // Nothing changed: the same rows, no list write (and no notifier pass).
        live.rebuild()
        live.rebuild()
        assertEquals(1, threadWrites)
        assertSame(rows, workspace.transcripts.getValue("c"))
    }

    @Test fun onlyTheChangedChatIsMappedAgain() {
        val (workspace, live, connection) = rig()
        connection.receiveTranscript(listOf(frame("""{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"one"}]}]}""")), "a")
        connection.receiveTranscript(listOf(frame("""{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"two"}]}]}""")), "b")
        live.rebuild()
        val before = workspace.transcripts.getValue("a")
        connection.receiveTranscript(
            listOf(frame("""{"upsert":[{"after":"u","entry":{"id":"r","role":"assistant","parts":[{"kind":"text","id":"t","text":"reply"}]}}],"count":2}""")),
            "b",
        )
        live.rebuild()
        assertSame(before, workspace.transcripts.getValue("a"))
        assertEquals(2, workspace.transcripts.getValue("b").size)
    }

    @Test fun rebuildKeepsPlaceholdersAndDrainsSentFollowUps() {
        val (workspace, live, connection) = rig()
        connection.placeholders["p"] = placeholder("p")
        workspace.queued = mapOf("c" to listOf("first", "second"))
        connection.receiveTranscript(listOf(frame("""{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"first"}]}]}""")), "c")
        live.rebuild()
        assertEquals(listOf("p"), workspace.threads.map { it.id })
        assertEquals(listOf("second"), workspace.queued["c"])
        live.rebuild()
        assertEquals(listOf("p"), workspace.threads.map { it.id })
    }

    @Test fun drainingMatchesFollowUpsWithFilesByTheirFiles() {
        // The computer writes its own trailer: the same files, other words.
        val queued = drainQueued(
            mapOf("c" to listOf(Attachments.withAttachments("Look at this", listOf("/uploads/a.png")), "next")),
            mapOf("c" to listOf(TranscriptEntry.User("u", "Look at this, from the computer", listOf("/uploads/a.png")))),
        )
        assertEquals(listOf("next"), queued["c"])
    }

    /** The row's activity line reads the last wire entry; it says what mapping the whole transcript would. */
    @Test fun activityLineMatchesTheMappedTranscript() {
        val cases = listOf(
            """[{"id":"a","role":"assistant","parts":[{"kind":"text","id":"t","text":"Let me look."},{"kind":"tool","id":"x","call":{"kind":"exec","command":"cargo test"}}]}]""",
            """[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}},{"kind":"text","id":"t","text":"Done."}]}]""",
            """[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"readFile","path":"a.rs"}},{"kind":"text","id":"t","text":""},{"kind":"reasoning","id":"r","text":"hm"}]}]""",
            """[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"readFile","path":"a.rs"}},{"kind":"tool","id":"y","call":{"kind":"todo"}}]}]""",
            """[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}}]},{"id":"b","role":"assistant","parts":[{"kind":"reasoning","id":"r","text":"…"}]}]""",
            """[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}}]},{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"stop"}]}]""",
            """[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}},{"kind":"error","id":"e","message":"boom"}]}]""",
            """[]""",
        )
        for (json in cases) {
            val entries = parseJson(json).objects.mapNotNull(WireEntry::decode)
            val expected = (LiveMapping.transcript(entries).lastOrNull() as? TranscriptEntry.Tools)?.lines?.lastOrNull()
            assertEquals(json, expected, LiveMapping.activity(entries))
        }
    }
}

/** `WatchDocMessages` with `openingTail`: the last parts first (`historyPending`), then the whole history, then deltas. */
@OptIn(ExperimentalCoroutinesApi::class)
class OpeningTailTests {
    @Before fun main() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @After fun reset() = Dispatchers.resetMain()

    private fun frame(json: String) = WireTranscriptFrame.decode(parseJson(json) as JsonObject)

    private val tail = """{"historyPending":true,"reset":[{"id":"a2","role":"assistant","parts":[{"kind":"text","id":"t","text":"latest"}]}]}"""
    private val full = """{"reset":[{"id":"u1","role":"user","parts":[{"kind":"text","id":"t","text":"first"}]},""" +
        """{"id":"a2","role":"assistant","parts":[{"kind":"text","id":"t","text":"latest"}]}],"count":2}"""

    @Test fun theTailShowsThenTheFullHistoryReplacesIt() {
        val transcript = WireTranscript()
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame(tail)))
        assertEquals(listOf("a2"), transcript.entries.map { it.id })
        assertFalse(transcript.complete)
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame(full)))
        assertEquals(listOf("u1", "a2"), transcript.entries.map { it.id })
        assertTrue(transcript.complete)
        // Deltas after the full reset apply to the whole history.
        val append = """{"append":[{"entry":"a2","part":"t","text":"!","len":7}],"count":2}"""
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame(append)))
        assertEquals("latest!", transcript.entries.last().parts.first().text)
    }

    @Test fun aTailNeverReplacesAFullHistory() {
        val transcript = WireTranscript()
        transcript.apply(frame(full))
        // A resubscribe (after a desync) opens with a tail again.
        val revision = transcript.revision
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame(tail)))
        assertEquals(listOf("u1", "a2"), transcript.entries.map { it.id })
        assertEquals(revision, transcript.revision)
        assertTrue(transcript.complete)
    }

    @Test fun aBatchLandsInOrderAndADesyncDropsTheRest() {
        val live = LiveBackend(PairedHostStore(null), LinkIdentity(Files.createTempDirectory("link").toFile()), PairingDevice("Pixel", "android", "0"))
        val connection = HostConnection("mac", null, null, live)
        assertTrue(connection.receiveTranscript(listOf(frame(tail), frame(full)), "c"))
        assertEquals(listOf("u1", "a2"), connection.transcripts.getValue("c").entries.map { it.id })
        val bad = """{"append":[{"entry":"a2","part":"t","text":"!","len":99}],"count":2}"""
        val late = """{"upsert":[{"after":"a2","entry":{"id":"a3","role":"assistant","parts":[]}}],"count":3}"""
        assertFalse(connection.receiveTranscript(listOf(frame(bad), frame(late)), "c"))
        // Unchanged: the fresh subscription's reset heals it.
        assertEquals(listOf("u1", "a2"), connection.transcripts.getValue("c").entries.map { it.id })
        assertEquals(2, connection.mappedTranscript("c")?.size)
    }

    @Test fun framesDecodeOffTheMainThreadAndArriveInOrder() = runBlocking {
        val seen = java.util.Collections.synchronizedList(mutableListOf<String>())
        val done = CompletableDeferred<Unit>()
        val scope = CoroutineScope(SupervisorJob())
        val bridge = DecodedStreamBridge(scope, ::decodeTranscriptFrame) { frames ->
            seen += frames.map { it.upsert.first().entry.id }
            if (seen.size == 50) done.complete(Unit)
        }
        for (index in 0 until 50) {
            bridge.onItem("""{"upsert":[{"after":null,"entry":{"id":"e$index","role":"user","parts":[]}}]}""")
            if (index == 10) bridge.onItem("not json")
        }
        withTimeout(5_000) { done.await() }
        assertEquals((0 until 50).map { "e$it" }, seen.toList())
        scope.cancel()
    }
}
