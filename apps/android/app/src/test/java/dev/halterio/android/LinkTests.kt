package dev.halterio.android

import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.WireChat
import dev.halterio.android.link.WireEntry
import dev.halterio.android.link.WireSession
import dev.halterio.android.link.WireSpace
import dev.halterio.android.link.WireTranscript
import dev.halterio.android.link.WireTranscriptFrame
import dev.halterio.android.link.WireHarness
import dev.halterio.android.link.ffi.ContinuationLink
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DiffLine
import dev.halterio.android.model.Harness
import dev.halterio.android.model.LinkPath
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.ToolLine
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Stream items recorded from a real engine, shared with the iOS tests (`apps/ios/HalterioTests/Fixtures`). */
fun fixture(name: String): String =
    requireNotNull(Thread.currentThread().contextClassLoader!!.getResource("$name.json")) { "no fixture $name" }.readText()

private fun obj(json: String) = parseJson(json) as JsonObject

/** `watch-*.json` were recorded from a real engine running the mock harness (2026-10-28). */
class WireDecodingTests {
    @Test fun decodesRecordedStreams() {
        val chats = parseJson(fixture("watch-chats")).objects.mapNotNull(WireChat::decode)
        assertTrue(chats.isNotEmpty())
        assertTrue(chats.all { it.config?.harness == "mock" })
        assertTrue(chats.any { it.archived })
        val sessions = parseJson(fixture("watch-sessions")).objects.mapNotNull(WireSession::decode)
        assertTrue(sessions.all { it.status in listOf("idle", "working", "awaitingInput", "errored") })
        val spaces = parseJson(fixture("watch-spaces")).objects.mapNotNull(WireSpace::decode)
        assertEquals(listOf("web-app"), spaces.map { it.displayName })
    }

    @Test fun aPageIsALine() {
        val frame = WireTranscriptFrame.decode(
            obj(
                """
                {"reset":[{"id":"a","role":"assistant","status":"complete","parts":[
                  {"kind":"text","id":"t0","text":"Here it is."},
                  {"kind":"html","id":"h:1","path":"/uploads/h_1-page.html","name":"Latency by region"},
                  {"kind":"from-the-future","id":"f","path":"/p","name":"Dropped"}
                ]}]}
                """,
            ),
        )
        val transcript = WireTranscript()
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame))
        val rows = LiveMapping.transcript(transcript.entries)
        assertEquals(2, rows.size)
        assertEquals("Page: Latency by region. Open it on a computer.", (rows.last() as TranscriptEntry.Assistant).text)
    }

    @Test fun mapsARecordedTranscript() {
        val transcript = WireTranscript()
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(WireTranscriptFrame.decode(obj(fixture("watch-doc-messages-mock")))))
        val rows = LiveMapping.transcript(transcript.entries)
        assertEquals("Explain how the streaming pipeline works", (rows.first() as TranscriptEntry.User).text)
        // Text, then a two-step activity rail, then text again.
        val tools = rows.filterIsInstance<TranscriptEntry.Tools>()
        assertEquals(1, tools.size)
        assertEquals(listOf(ToolLine.Verb.Ran, ToolLine.Verb.Ran), tools[0].lines.map { it.verb })
        assertEquals("cargo test --workspace", tools[0].lines[0].subject)
        assertEquals(2, rows.count { it is TranscriptEntry.Assistant })
    }
}

class WireTranscriptTests {
    private fun entry(id: String, text: String, role: String = "assistant") =
        """{"id":"$id","role":"$role","parts":[{"kind":"text","id":"t0","text":"$text"}],"status":"streaming"}"""

    @Test fun appliesDeltasInOrderAndCatchesDesync() {
        val transcript = WireTranscript()
        fun frame(json: String) = WireTranscriptFrame.decode(obj(json))
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame("""{"reset":[${entry("u", "hi", "user")}]}""")))
        assertEquals(
            WireTranscript.Outcome.Applied,
            transcript.apply(frame("""{"upsert":[{"after":"u","entry":${entry("a", "Hel")}}],"count":2}""")),
        )
        assertEquals(
            WireTranscript.Outcome.Applied,
            transcript.apply(frame("""{"append":[{"entry":"a","part":"t0","text":"lo","len":5}],"count":2}""")),
        )
        assertEquals(listOf("u", "a"), transcript.entries.map { it.id })
        assertEquals("Hello", transcript.entries[1].parts[0].text)
        // A length that doesn't match is the engine's desync tripwire; the transcript keeps what it had.
        assertEquals(
            WireTranscript.Outcome.Desync,
            transcript.apply(frame("""{"append":[{"entry":"a","part":"t0","text":"!","len":9}],"count":2}""")),
        )
        assertEquals("Hello", transcript.entries[1].parts[0].text)
    }

    @Test fun multiByteTextCountsUtf8Bytes() {
        val transcript = WireTranscript()
        transcript.apply(WireTranscriptFrame.decode(obj("""{"reset":[${entry("a", "")}]}""")))
        val outcome = transcript.apply(WireTranscriptFrame.decode(obj("""{"append":[{"entry":"a","part":"t0","text":"→é","len":5}]}""")))
        assertEquals(WireTranscript.Outcome.Applied, outcome)
    }
}

class LiveMappingTests {
    @Test fun linkPaths() {
        assertEquals(LinkPath.Loopback, LiveMapping.linkPath("127.0.0.1:28655"))
        assertEquals(LinkPath.Tailnet, LiveMapping.linkPath("100.96.31.50:28655"))
        assertEquals(LinkPath.Tailnet, LiveMapping.linkPath("[fd7a:115c:a1e0::6301:1fc7]:28655"))
        assertEquals(LinkPath.Tailnet, LiveMapping.linkPath("mac.tail1234.ts.net:28655"))
        assertEquals(LinkPath.Lan, LiveMapping.linkPath("192.168.1.20:28655"))
    }

    @Test fun accessRoundTripsThroughSandbox() {
        for (access in AccessMode.entries) {
            assertEquals(access, LiveMapping.access(LiveMapping.sandbox(access).first))
        }
        assertEquals("workspace-write" to true, LiveMapping.sandbox(AccessMode.AcceptEdits))
        // Ask before edits is gone; its wire value reads as Accept edits.
        assertEquals(AccessMode.AcceptEdits, LiveMapping.access("workspace-write"))
    }

    @Test fun readOnlyIsOfferedOnlyWhereTheAgentHoldsIt() {
        assertEquals(
            listOf(AccessMode.ReadOnly, AccessMode.AcceptEdits, AccessMode.FullAccess),
            AccessMode.offered(enforcesSandbox = true, current = AccessMode.AcceptEdits),
        )
        assertEquals(
            listOf(AccessMode.AcceptEdits, AccessMode.FullAccess),
            AccessMode.offered(enforcesSandbox = false, current = AccessMode.AcceptEdits),
        )
        // Already chosen: kept, so the menu never widens access by itself.
        assertTrue(AccessMode.ReadOnly in AccessMode.offered(enforcesSandbox = false, current = AccessMode.ReadOnly))
        val harnesses = parseJson(
            """[{"id":"claude-code","name":"Claude Code","enforcesSandbox":true},{"id":"cursor","name":"Cursor"}]""",
        ).objects.mapNotNull(WireHarness::decode)
        assertEquals(listOf(true, false), harnesses.map { it.enforcesSandbox })
    }

    @Test fun permissionPromptsMapToTheirOptions() {
        val entries = parseJson(
            """
            [{"id":"a","role":"assistant","status":"complete","parts":[{"kind":"input","id":"i","requestId":"req-1","resolved":false,
              "questions":[{"id":"q1","header":"Permission","question":"Run pnpm add -D msw@2?","options":["Allow","Allow for this session","Deny"]}]}]}]
            """,
        ).objects.mapNotNull(WireEntry::decode)
        val pending = requireNotNull(LiveMapping.pendingRequest(entries, Harness.ClaudeCode))
        assertEquals("req-1", pending.id)
        assertEquals("q1", pending.questionId)
        assertEquals(PendingRequest.Kind.Permission("Run pnpm add -D msw@2?"), pending.kind)
        assertEquals("Allow", LiveMapping.label(Workspace.Decision.Allow, pending.options))
        assertEquals("Allow for this session", LiveMapping.label(Workspace.Decision.AllowForThread, pending.options))
        assertEquals("Deny", LiveMapping.label(Workspace.Decision.Deny, pending.options))
    }

    @Test fun aContinuationsLinksAreReadAndAnUnreadableOneCostsOnlyTheLink() {
        val chat = WireChat.decode(
            obj(
                """
                {"id":"c","continuedFrom":{"chatId":"old","deviceId":"d","deviceName":"Mac mini","title":"Fix login","at":"2026-12-30T10:00:00.250Z"},
                 "continuedTo":{"chatId":"new","deviceId":"d","at":"2026-12-30T10:00:00Z","dismissedAt":"2026-12-30T11:00:00Z"}}
                """,
            ),
        )!!
        assertEquals(ContinuationLink("old", "Mac mini", "Fix login", 1_798_624_800_250, false), chat.continuedFrom)
        assertEquals(ContinuationLink("new", "", "", 1_798_624_800_000, true), chat.continuedTo)
        val odd = WireChat.decode(obj("""{"id":"c","continuedFrom":"?","continuedTo":{"chatId":"new","at":"soon"}}"""))!!
        assertNull(odd.continuedFrom)
        assertNull(odd.continuedTo)
    }

    @Test fun unreadFinishedTurnsNeedYou() {
        val chat = WireChat.decode(obj("""{"id":"c","lastSeenAt":"2026-10-28T10:00:00Z"}"""))!!
        val later = WireSession.decode(obj("""{"chatId":"c","status":"idle","lastTurnOutcome":{"status":"completed","finishedAt":"2026-10-28T11:00:00.5Z"}}"""))
        val earlier = WireSession.decode(obj("""{"chatId":"c","status":"idle","lastTurnOutcome":{"status":"completed","finishedAt":"2026-10-28T09:00:00Z"}}"""))
        assertEquals(ChatIndicator.Completed, LiveMapping.indicator(later, chat))
        assertEquals(ChatIndicator.Idle, LiveMapping.indicator(earlier, chat))
    }

    @Test fun parsesAUnifiedPatch() {
        val patch = listOf(
            "diff --git a/src/a.ts b/src/a.ts", "index 1..2 100644", "--- a/src/a.ts", "+++ b/src/a.ts",
            "@@ -1,2 +1,3 @@", " keep", "-old", "+new", "+added",
        ).joinToString("\n")
        val files = LiveMapping.diffFiles(patch, emptyList())
        assertEquals(listOf("src/a.ts"), files.map { it.path })
        assertEquals(
            listOf(DiffLine.Kind.Hunk, DiffLine.Kind.Context, DiffLine.Kind.Removed, DiffLine.Kind.Added, DiffLine.Kind.Added),
            files[0].lines.map { it.kind },
        )
        assertEquals(listOf(1, 2, 2, 3), files[0].lines.mapNotNull { it.number })
    }
}
