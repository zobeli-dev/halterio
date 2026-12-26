package dev.halterio.android

import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.WirePart
import dev.halterio.android.link.ffi.SandboxOutcomeKind
import dev.halterio.android.link.ffi.SandboxState
import dev.halterio.android.link.ffi.SandboxToolKind
import dev.halterio.android.link.ffi.SandboxWatchItem
import dev.halterio.android.link.ffi.sandboxAwakeText
import dev.halterio.android.link.ffi.sandboxDurationText
import dev.halterio.android.link.ffi.sandboxHeader
import dev.halterio.android.link.ffi.sandboxHeldView
import dev.halterio.android.link.ffi.sandboxOutputEndOffset
import dev.halterio.android.link.ffi.sandboxRunNotes
import dev.halterio.android.link.ffi.sandboxWatchItem
import dev.halterio.android.link.ffi.sandboxLine
import dev.halterio.android.link.ffi.sandboxRecords
import dev.halterio.android.link.ffi.sandboxRunOutcome
import dev.halterio.android.link.ffi.sandboxSizeText
import dev.halterio.android.link.ffi.sandboxStateLabel
import dev.halterio.android.link.ffi.sandboxSwitcher
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoSandbox
import dev.halterio.android.model.SandboxOutputBuffer
import dev.halterio.android.model.ToolLine
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.cloudSandboxPicture
import dev.halterio.android.model.deleteSandbox
import dev.halterio.android.model.loadSandbox
import dev.halterio.android.model.sandboxRunRows
import dev.halterio.android.model.sandboxMatches
import dev.halterio.android.model.sandboxRecord
import dev.halterio.android.model.sandboxRun
import dev.halterio.android.model.sandboxShown
import dev.halterio.android.model.stopSandbox
import dev.halterio.android.screens.summary
import dev.halterio.android.screens.toolGroups
import java.io.File
import java.time.Instant
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun demoResource(name: String): String? = File("../../ios/Halterio/Resources/Demo/$name").takeIf(File::exists)?.readText()

/**
 * Cloud sandboxes on the phone (docs/design/cloud-sandboxes.md §10). The rules are
 * mobile-link's, tested there in full with the web app's cases; these check the app
 * reads them the same way. Mirrors the iOS `SandboxTests`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class SandboxTests {
    private val dispatcher = StandardTestDispatcher()

    private fun signedIn(scenario: DemoSandbox.Scenario = DemoSandbox.Scenario.Running): Workspace {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, resource = ::demoResource, scope = CoroutineScope(dispatcher), signedIn = true)
        DemoSandbox.apply(scenario, workspace, Instant.now())
        return workspace
    }

    @Test fun theRecordComesFromTheSidebarPreferences() {
        val json = """
            {"hive": [], "cloudSandboxes": [{"sessionId": "s1", "sandboxId": "sb-1", "hostDeviceId": "h", "state": "running",
             "cores": 4, "memoryGb": 8, "run": {"id": "r-1", "command": "cargo test", "startedAt": 1},
             "runs": [{"id": "r-1", "command": "cargo test", "startedAt": 1}], "liveRuns": 0, "seconds": 1561,
             "heldPatch": {"runId": "r-0", "files": [{"path": "notes.txt", "change": "modified"}], "at": 5}, "updatedAt": 9}]}
        """.trimIndent()
        val record = sandboxRecords(json).single()
        assertEquals("s1", record.sessionId)
        assertEquals(SandboxState.RUNNING, record.state)
        assertEquals(listOf("notes.txt"), record.heldPatch?.files?.map { it.path })
        assertTrue(sandboxRecords("{\"hive\": []}").isEmpty())
    }

    @Test fun statesReadAsTheWebAppReadsThem() {
        val labels = listOf(
            SandboxState.CREATING to "Creating sandbox…", SandboxState.STARTING to "Starting sandbox…", SandboxState.SYNCING to "Syncing files…",
            SandboxState.RUNNING to "Running", SandboxState.IDLE to "Ready", SandboxState.STOPPING to "Stopping sandbox…",
            SandboxState.STOPPED to "Stopped", SandboxState.ERROR to "Couldn’t run", SandboxState.DELETED to "Deleted", SandboxState.UNKNOWN to "Sandbox",
        )
        for ((state, label) in labels) assertEquals(label, sandboxStateLabel(state))
        assertEquals("Awake 1 h 30 min in total", sandboxAwakeText(5400.0))
        assertNull(sandboxAwakeText(0.0))
        assertEquals("8 cores, 16 GB", sandboxSizeText(8u, 16.0))
        assertEquals("4 min", sandboxDurationText(4 * 60_000L + 5_000))
        assertEquals("1 h 5 min", sandboxDurationText(65 * 60_000L))
    }

    @Test fun theDockLineSaysEachState() {
        val running = sandboxLine(signedIn().sandboxRecord("cloud-billing")!!)
        assertEquals("Sandbox", running.lead)
        assertEquals("cargo test --workspace --all-features", running.command)
        assertEquals("r-7c1e", running.stopRunId)
        assertTrue(running.busy)
        val leads = listOf(
            DemoSandbox.Scenario.Creating to "Creating sandbox…", DemoSandbox.Scenario.Starting to "Starting sandbox…",
            DemoSandbox.Scenario.Syncing to "Syncing files…", DemoSandbox.Scenario.Ready to "Sandbox ready",
            DemoSandbox.Scenario.Stopped to "Sandbox stopped", DemoSandbox.Scenario.Error to "Sandbox · couldn’t run",
        )
        for ((scenario, lead) in leads) assertEquals(lead, sandboxLine(signedIn(scenario).sandboxRecord("cloud-billing")!!).lead)
        assertEquals("3 changed files weren’t applied", sandboxLine(signedIn(DemoSandbox.Scenario.Held).sandboxRecord("cloud-billing")!!).held)
    }

    @Test fun transcriptLinesMatchTheirRuns() {
        val matches = signedIn().sandboxMatches("cloud-billing")
        assertEquals("r-3e7a", matches["a-sbx/p1"]?.id)
        assertEquals("r-4f8b", matches["a-sbx/p2"]?.id)
        assertEquals("r-7c1e", matches["a-sbx/p7"]?.id)
        // A call that failed before it ran has no run: "Couldn’t run in a sandbox".
        assertNull(matches["a-sbx/p8"])
        assertEquals("Timed out", sandboxRunOutcome(matches["a-sbx/p1"]!!).label)
        assertEquals("Exit 101", sandboxRunOutcome(matches["a-sbx/p2"]!!).label)
        assertEquals(SandboxOutcomeKind.RUNNING, sandboxRunOutcome(matches["a-sbx/p7"]!!).kind)
    }

    @Test fun aSandboxToolReadsAsWhatItDid() {
        fun part(json: String) = WirePart.decode(parseJson(json) as JsonObject)
        val expose = LiveMapping.toolLine(part("""{"kind": "tool", "id": "p1", "call": {"kind": "mcp", "server": "halterio", "tool": "sandbox_expose", "input": {"port": 3000}}}"""))!!
        assertEquals(ToolLine.Verb.Sandbox, expose.verb)
        assertEquals("Sandbox · expose port 3000", summary(listOf(expose)))
        val run = LiveMapping.toolLine(part("""{"kind": "tool", "id": "p2", "isError": true, "call": {"kind": "mcp", "server": "halterio", "tool": "sandbox_run", "input": {"command": "cargo test", "needs": {"cores": 8}}}}"""))!!
        assertEquals(SandboxToolKind.RUN, run.sandbox?.tool)
        assertEquals("cargo test", run.sandbox?.command)
        assertTrue(run.sandbox?.failed == true)
        // Each sandbox_run stands alone between the folded steps.
        val other = ToolLine("x", ToolLine.Verb.Read, "a.rs")
        assertEquals(3, toolGroups(listOf(other, run, other, other)).size)
    }

    @Test fun computersGroupAgentsAndSandboxesWithOrphansLast() {
        val picture = signedIn(DemoSandbox.Scenario.Busy).cloudSandboxPicture()
        assertEquals("8 sandboxes running", picture.summary)
        val cloud = picture.computers.first { it.deviceId == "cloud-1" }
        assertEquals(12, cloud.agents.size)
        assertEquals(8, cloud.agents.count { it.sandbox != null })
        assertEquals("9 agents working · 8 sandboxes", cloud.summary)
        // The asleep computer's session and the edge's own orphan.
        assertTrue("Fix the CI cache" in picture.others.map { it.title })
        assertTrue("Find the flaky checkout test" in picture.others.map { it.title })
    }

    @Test fun signedOutThereIsNoAccountList() {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, resource = ::demoResource, scope = CoroutineScope(dispatcher))
        assertNull(workspace.sandbox.account)
        assertNull(workspace.cloudSandboxPicture().summary)
    }

    @Test fun theOutputKeepsABoundedWindow() {
        val buffer = SandboxOutputBuffer()
        buffer.append(0uL, "\u001b[32mok\u001b[0m line 1\npartial")
        assertEquals(listOf("ok line 1"), buffer.lines)
        assertEquals("partial", buffer.tail)
        // A repeat of what is held is skipped; the rest is taken.
        buffer.append(0uL, "\u001b[32mok\u001b[0m line 1\npartial end\n")
        assertEquals(listOf("ok line 1", "partial end"), buffer.lines)
        assertTrue(buffer.tail.isEmpty())
        // Earlier output joins at the front.
        val tail = SandboxOutputBuffer(9uL)
        tail.append(9uL, "rest\nnext\n")
        tail.prepend(0uL, "first\nsec")
        assertEquals(listOf("first", "secrest", "next"), tail.lines)
        assertFalse(tail.hasEarlier)
        // A long log stays light.
        val long = SandboxOutputBuffer()
        long.append(0uL, "x\n".repeat(30_000))
        assertEquals(SandboxOutputBuffer.MAX_LINES, long.lines.size)
        assertEquals(10_000, long.dropped)
        assertEquals(20_000uL, long.start)
    }

    @Test fun stoppingAndDeletingGoThroughTheHostOrTheEdge() = runBlocking {
        val workspace = signedIn()
        workspace.stopSandbox("cloud-billing")
        assertEquals(SandboxState.STOPPED, workspace.sandbox.records["cloud-billing"]?.state)
        assertNull(workspace.sandbox.errors["cloud-billing"])
        // The asleep computer's sandbox: through the edge.
        workspace.deleteSandbox("cloud-flaky")
        assertFalse(workspace.sandbox.account!!.sandboxes.any { it.id == "sb-91aa07d4" })
        // Its record stays a day, saying it was deleted, with no links.
        val deleted = workspace.sandbox.records["cloud-flaky"]!!
        assertEquals(SandboxState.DELETED, deleted.state)
        assertTrue(deleted.ports.isEmpty())
    }

    @Test fun aDeletedSandboxIsQuietAndKeepsItsRuns() {
        val workspace = signedIn(DemoSandbox.Scenario.Deleted)
        val record = workspace.sandboxRecord("cloud-billing")!!
        val line = sandboxLine(record)
        assertEquals("Sandbox deleted", line.lead)
        assertEquals(DemoSandbox.DELETED, line.message)
        assertNull(line.stopRunId)
        val head = sandboxHeader(record, null)
        assertFalse(head.canStop || head.canDelete)
        assertTrue(record.runs.isNotEmpty())
        // The edge lists it no more.
        assertFalse(workspace.sandbox.account!!.sandboxes.any { it.sessionId == "cloud-billing" })
    }

    @Test fun heldChangesSayWhyAndOnlyDropWhenHeldForSafety() {
        val held = signedIn(DemoSandbox.Scenario.Held)
        val view = sandboxHeldView(held.sandboxRecord("cloud-billing")!!.heldPatch!!, held.sandboxRunRows("cloud-billing"))
        assertEquals("3 changed files weren’t applied", view.title)
        assertEquals(DemoSandbox.FOLDER_CHANGED, view.reason)
        assertTrue(view.canApply)
        val safety = signedIn(DemoSandbox.Scenario.Safety)
        val refused = sandboxHeldView(safety.sandboxRecord("cloud-billing")!!.heldPatch!!, safety.sandboxRunRows("cloud-billing"))
        assertEquals(DemoSandbox.HELD_FOR_SAFETY, refused.reason)
        assertFalse(refused.canApply)
    }

    @Test fun aRunsDetailNamesWhatBecameOfItsChanges() = runBlocking {
        val workspace = signedIn(DemoSandbox.Scenario.ReadOnly)
        workspace.loadSandbox("cloud-billing")
        val build = workspace.sandboxRunRows("cloud-billing").first { it.id == "r-5a9c" }
        assertEquals(
            listOf(
                "Its changes weren’t brought back. ${DemoSandbox.READ_ONLY}",
                "Made executable: scripts/migrate.sh.",
                "Processes it left running were stopped.",
            ),
            sandboxRunNotes(build),
        )
    }

    @Test fun aSessionWithSeveralSandboxesCountsThemAndActsOnThePickedOne() = runBlocking {
        val workspace = signedIn(DemoSandbox.Scenario.Several)
        val record = workspace.sandboxRecord("cloud-billing")!!
        val line = sandboxLine(record)
        assertEquals("3 sandboxes · 2 running", line.lead)
        assertEquals(3u, line.count)
        assertNull(line.stopRunId)
        // The switcher: the first is "Sandbox", the others by name.
        assertEquals(listOf("Sandbox", "shard-2", "arm64"), sandboxSwitcher(record).map { it.label })
        assertEquals(SandboxState.STOPPED, workspace.sandboxShown("cloud-billing", "arm64")?.state)
        // Each transcript line in the runs of the sandbox it names.
        val matches = workspace.sandboxMatches("cloud-billing")
        assertEquals("r-81a0", matches["a-sbx/p9"]?.id)
        assertEquals("r-8d2f", matches["a-sbx/p10"]?.id)
        assertEquals("shard-2", workspace.sandboxRun("cloud-billing", "r-8d2f")?.second)
        // A named one's runs come from the host by its name, and Stop acts on it alone.
        workspace.loadSandbox("cloud-billing", "shard-2")
        assertEquals(listOf("r-8d2f"), workspace.sandboxRunRows("cloud-billing", "shard-2").map { it.id })
        workspace.stopSandbox("cloud-billing", "shard-2")
        assertEquals(SandboxState.STOPPED, workspace.sandboxShown("cloud-billing", "shard-2")?.state)
        assertEquals(SandboxState.RUNNING, workspace.sandboxShown("cloud-billing", null)?.state)
        // The Computers tab lists each, with its name, and says how many run.
        val picture = workspace.cloudSandboxPicture()
        val billing = picture.computers.flatMap { it.agents }.first { it.sessionId == "cloud-billing" }
        assertEquals(listOf("shard-2", "arm64"), billing.more.mapNotNull { it.name })
        assertEquals("3 sandboxes running", picture.summary)
        assertNull(picture.limit)
    }

    @Test fun theOutputResumesFromTheHostsNextOffset() = runBlocking {
        val workspace = signedIn(DemoSandbox.Scenario.Ready)
        val backend = workspace.backend!!.sandboxes!!
        // An ended run's first page is its end, in one read.
        val page = backend.sandboxOutput("cloud-billing", "r-5a9c", 0uL, SandboxOutputBuffer.PAGE, workspace, fromEnd = true)
        assertTrue(page.offset > 0uL)
        assertEquals(page.total, page.nextOffset)
        assertNull(sandboxOutputEndOffset(page, SandboxOutputBuffer.PAGE))
        // The host's nextOffset is where the buffer ends.
        val buffer = SandboxOutputBuffer(10uL)
        buffer.append(10uL, "é\n", next = 13uL)
        assertEquals(13uL, buffer.end)
        val item = sandboxWatchItem("""{"event": "output", "offset": 13, "data": "ok\n", "nextOffset": 16}""") as SandboxWatchItem.Output
        buffer.append(item.offset, item.data, item.nextOffset)
        assertEquals(listOf("é", "ok"), buffer.lines)
        assertEquals(16uL, buffer.end)
    }
}
