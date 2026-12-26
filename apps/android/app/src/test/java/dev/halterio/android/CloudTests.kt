package dev.halterio.android

import dev.halterio.android.link.WireCloudComputers
import dev.halterio.android.link.WireCloudPlacement
import dev.halterio.android.link.WireDevice
import dev.halterio.android.link.ffi.CloudUnavailable
import dev.halterio.android.link.ffi.cloudComputerStatus
import dev.halterio.android.link.ffi.cloudRefusal
import dev.halterio.android.link.ffi.cloudStartFailure
import dev.halterio.android.link.ffi.cloudUnavailableText
import dev.halterio.android.link.ffi.cloudWakingText
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import dev.halterio.android.link.str
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.CloudAccess
import dev.halterio.android.model.CloudState
import dev.halterio.android.model.CloudAction
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Harness
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Scope
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.cloud
import dev.halterio.android.model.cloudComputer
import dev.halterio.android.model.cloudPlaceName
import dev.halterio.android.model.cloudUnavailableLine
import dev.halterio.android.model.createCloudThread
import dev.halterio.android.model.defaultCloudComputer
import dev.halterio.android.model.placeName
import dev.halterio.android.model.signedIn
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun demoResource(name: String): String? = File("../../ios/Halterio/Resources/Demo/$name").takeIf(File::exists)?.readText()

/** Cloud through a paired computer (MC1, docs/design/mobile-app.md §4.5a), on the demo. Mirrors the iOS `CloudTests`. */
@OptIn(ExperimentalCoroutinesApi::class)
class CloudTests {
    private val dispatcher = StandardTestDispatcher()
    /**
     * Cloud is the signed-in account's, so these are signed in, with the
     * Cloud computers behind Studio rather than reached by the phone itself.
     */
    private fun demo(): Workspace = DemoBackend.makeWorkspace(
        speed = 0.0, resource = ::demoResource, scope = CoroutineScope(dispatcher), signedIn = true, reachesCloud = false,
    )

    @Test fun signedOutThereIsNoCloud() {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, resource = ::demoResource, scope = CoroutineScope(dispatcher))
        assertFalse(workspace.signedIn)
        assertTrue(workspace.cloudStates.isEmpty())
        assertNull(workspace.accountCloud)
        assertTrue(workspace.threads.none { it.onCloudComputer })
        assertNull(workspace.thread("cloud-billing"))
        assertNull(workspace.transcripts["cloud-billing"])
        assertTrue(workspace.hosts.none { Scope.Cloud in it.scopes })
        // The paired computers and their sessions are all still there.
        assertEquals(listOf("studio", "air", "build-box"), workspace.hosts.map { it.id })
        assertNotNull(workspace.thread("fix-auth"))
    }
    private fun settle() = dispatcher.scheduler.advanceUntilIdle()
    private val opus = ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high")
    private val codex = ModelChoice(Harness.Codex, "GPT-5.5", "medium")

    @Test fun theDemoShowsEveryCloudState() {
        val workspace = demo()
        assertEquals(CloudAccess.Available, workspace.cloud("studio").access)
        assertEquals(listOf("Cloud computer", "Cloud computer 2"), workspace.cloud("studio").computers.map { it.name })
        assertTrue(Scope.Cloud in workspace.host("studio")!!.scopes)
        // Air never got the scope: Cloud stays visible, with what to do.
        assertEquals(CloudAccess.Unavailable(CloudUnavailable.MISSING_SCOPE), workspace.cloud("air").access)
        val line = workspace.cloudUnavailableLine(workspace.host("air"))!!
        assertTrue(line, line.contains("Allow Cloud for this phone on Air"))
        assertTrue(line, line.contains("Settings → Remote access → Pixel"))
        // Studio can: no line.
        assertNull(workspace.cloudUnavailableLine(workspace.host("studio")))
    }

    @Test fun noComputerOnlineSaysWhatIsNeeded() {
        val workspace = demo()
        val offline = workspace.host("build-box")
        workspace.cloudStates = emptyMap()
        assertTrue(workspace.cloudUnavailableLine(offline)!!.contains("Open Halterio on one"))
        assertTrue(workspace.cloudUnavailableLine(null)!!.contains("through one of your computers"))
    }

    @Test fun aComputerThatCouldntSayKeepsWhatWasKnown() {
        val known = demo().cloud("studio")
        assertEquals(known, known.refused(CloudUnavailable.OTHER))
        assertEquals(CloudState(CloudAccess.Unavailable(CloudUnavailable.MISSING_SCOPE)), known.refused(CloudUnavailable.MISSING_SCOPE))
        assertEquals(CloudAccess.Unavailable(CloudUnavailable.OTHER), CloudState().refused(CloudUnavailable.OTHER).access)
    }

    @Test fun onlyAMissingScopeOrAnOlderHostStopsThePolling() {
        assertTrue(CloudAccess.Unavailable(CloudUnavailable.MISSING_SCOPE).isFinalRefusal)
        assertTrue(CloudAccess.Unavailable(CloudUnavailable.HOST_TOO_OLD).isFinalRefusal)
        assertFalse(CloudAccess.Unavailable(CloudUnavailable.NOT_SIGNED_IN).isFinalRefusal)
        assertFalse(CloudAccess.Unavailable(CloudUnavailable.OTHER).isFinalRefusal)
        assertFalse(CloudAccess.Available.isFinalRefusal)
        assertFalse(CloudAccess.Unknown.isFinalRefusal)
    }

    @Test fun theDefaultIsTheRunningOne() {
        val workspace = demo()
        assertEquals("cloud-1", workspace.defaultCloudComputer("studio", null)?.deviceId)
        // Both running: the one with fewer running sessions.
        val state = workspace.cloud("studio")
        workspace.cloudStates = workspace.cloudStates +
            ("studio" to state.copy(computers = state.computers.map { it.copy(state = "ready") }))
        assertEquals("cloud-2", workspace.defaultCloudComputer("studio", null)?.deviceId)
        assertNull(workspace.defaultCloudComputer("air", null))
    }

    @Test fun sessionsOnACloudComputerNameIt() {
        val workspace = demo()
        val billing = workspace.thread("cloud-billing")!!
        assertEquals("Cloud computer", workspace.placeName(billing))
        assertTrue(workspace.cloudComputer(billing)!!.status.running)
        val local = workspace.thread("dark-mode")!!
        assertEquals("Studio", workspace.placeName(local))
        assertNull(workspace.cloudComputer(local))
        assertEquals("Cloud computer", workspace.cloudPlaceName(billing))
        assertNull(workspace.cloudPlaceName(local))
    }

    @Test fun aWslDistroIsNamedButNotCloud() {
        val workspace = demo()
        val distro = workspace.thread("dark-mode")!!.copy(computerId = "wsl-ubuntu", computerName = "Ubuntu (WSL)")
        assertEquals("Ubuntu (WSL)", workspace.placeName(distro))
        assertNull(workspace.cloudComputer(distro))
        assertNull(workspace.cloudPlaceName(distro))
    }

    @Test fun startingAComputerShowsTheStepThenItsEnd() {
        val workspace = demo()
        val asleep = workspace.cloud("studio").computers.first { it.deviceId == "cloud-2" }
        assertTrue(asleep.status.canStart && !asleep.status.canStop)
        runBlocking { workspace.cloudComputer(CloudAction.Start, asleep.id, "studio") }
        assertEquals("starting", workspace.cloud("studio").computers[1].state)
        settle()
        assertEquals("ready", workspace.cloud("studio").computers[1].state)
        runBlocking { workspace.cloudComputer(CloudAction.Stop, asleep.id, "studio") }
        assertEquals("stopping", workspace.cloud("studio").computers[1].state)
        settle()
        assertEquals("stopped", workspace.cloud("studio").computers[1].state)
    }

    @Test fun aStartWithoutAccessSaysItCouldNot() {
        val workspace = demo()
        workspace.cloudStates = workspace.cloudStates +
            ("studio" to workspace.cloud("studio").copy(access = CloudAccess.Unavailable(CloudUnavailable.NOT_SIGNED_IN)))
        val computer = workspace.cloud("studio").computers[1]
        runBlocking { workspace.cloudComputer(CloudAction.Start, computer.id, "studio") }
        assertEquals("Couldn’t start it. Try again in a moment.", workspace.cloudErrors[computer.id])
    }

    @Test fun aSendToAnAsleepComputerWakesItFirst() {
        val workspace = demo()
        workspace.send("Run it 500 more times.", "cloud-flaky")
        settle()
        assertEquals("ready", workspace.cloud("studio").computers[1].state)
        assertEquals(ChatIndicator.Completed, workspace.thread("cloud-flaky")?.indicator)
    }

    @Test fun aCloudSessionRunsOnTheDefaultComputer() {
        val workspace = demo()
        val project = workspace.host("studio")!!.projects.first()
        val id = workspace.createCloudThread("studio", project, "main", null, opus, AccessMode.AcceptEdits, "Bump the SDK and fix what breaks")
        val thread = workspace.thread(id)!!
        assertEquals("cloud-1", thread.computerId)
        assertEquals("halterio/bump-the-sdk-and", thread.branch)
        settle()
        assertEquals(ChatIndicator.Completed, workspace.thread(id)?.indicator)
        // Picked: the asleep one is started first.
        val picked = workspace.createCloudThread("studio", null, "main", "cloud-2", codex, AccessMode.AcceptEdits, "Profile the import")
        assertEquals("Starting Cloud computer 2…", workspace.thread(picked)?.activity)
        settle()
        assertEquals(ChatIndicator.Completed, workspace.thread(picked)?.indicator)
        assertEquals("ready", workspace.cloud("studio").computers[1].state)
    }

    @Test fun noCloudSessionWithoutAccess() {
        val workspace = demo()
        val id = workspace.createCloudThread("air", null, "main", null, codex, AccessMode.AcceptEdits, "Anything")
        assertTrue(id.isEmpty())
    }

    @Test fun forgettingAComputerForgetsItsCloud() {
        val workspace = demo()
        workspace.forget("studio")
        assertEquals(CloudAccess.Unknown, workspace.cloud("studio").access)
    }
}

/** The shared rules from `crates/mobile-link` (both apps call them), through the host build. */
class CloudRulesTests {
    @Test fun refusalsAndLines() {
        assertEquals(CloudUnavailable.MISSING_SCOPE, cloudRefusal("forbidden: CloudComputers needs the cloud scope"))
        assertEquals(CloudUnavailable.HOST_TOO_OLD, cloudRefusal("forbidden: CloudComputers is not available to paired devices"))
        assertEquals(
            CloudUnavailable.NO_CLOUD_COMPUTER,
            cloudRefusal("You don't have a Cloud computer yet. Add one in Settings → Cloud, then start the chat again."),
        )
        assertEquals(
            "Update Halterio on Studio to start Cloud sessions from this phone.",
            cloudUnavailableText(CloudUnavailable.HOST_TOO_OLD, "Studio", "Pixel"),
        )
        assertEquals("Starting Cloud computer…", cloudWakingText("Cloud computer"))
    }

    @Test fun statesOfferStartOrStop() {
        assertTrue(cloudComputerStatus("ready", null).canStop)
        assertTrue(cloudComputerStatus("stopped", null).canStart)
        assertTrue(cloudComputerStatus("starting", null).busy)
        // The desktop's words (Settings → Cloud).
        assertEquals("Needs attention", cloudComputerStatus("error", null).label)
        assertTrue(cloudComputerStatus("error", "stop").canStop)
        assertEquals("Updating Halterio…", cloudComputerStatus("updating", null).label)
    }

    @Test fun aFailedStartKeepsTheHostsOwnSentence() {
        val failure = { message: String -> cloudStartFailure(message, "Studio", "Pixel") }
        assertEquals(
            cloudUnavailableText(CloudUnavailable.MISSING_SCOPE, "Studio", "Pixel"),
            failure("forbidden: Mutate createChat on Cloud needs the cloud scope"),
        )
        assertEquals(
            "Couldn’t start the Cloud session: Studio doesn’t allow it for this phone.",
            failure("forbidden: Mutate needs the drive scope"),
        )
        val own = "Claude Code isn't signed in on Cloud computer. Sign in once in Settings → Cloud (\"Sign in to Claude\"), or in Settings → Providers with Cloud computer picked, or add an API key there, then try again. An agent can't sign in for the person."
        assertEquals(own, failure(own))
        // Raw errors stay out of the UI, even ones that name a Cloud computer.
        assertEquals("Couldn’t start the Cloud session. Try again in a moment.", failure("transport: closed"))
        assertEquals("Couldn’t start the Cloud session. Try again in a moment.", failure("Cloud computer 2 is offline (Direct Link)"))
        assertTrue(failure("You don't have a Cloud computer yet. Add one in Settings → Cloud, then start the chat again.").startsWith("Add a Cloud computer on Studio"))
    }
}

/** The wire shapes the live backend reads for Cloud. Mirrors the iOS `CloudWireTests`. */
class CloudWireTests {
    @Test fun decodesTheDemoFixture() {
        val list = WireCloudComputers.decode(parseJson(demoResource("cloud-computers.json")!!) as JsonObject)
        assertTrue(list.available)
        assertEquals(listOf("cloud-1", "cloud-2"), list.computers.map { it.model.deviceId })
        assertEquals("Large", list.computers[1].model.sizeLabel)
        assertNull(list.computers[0].model.sizeLabel)
    }

    @Test fun aSignedOutComputerSaysUnavailable() {
        // What an engine that isn't signed in answers (engine test
        // `a_phone_with_cloud_reaches_the_hosts_cloud_computer`).
        val list = WireCloudComputers.decode(parseJson("""{"computers":[],"limit":0,"machines":[],"available":false}""") as JsonObject)
        assertFalse(list.available)
        assertTrue(list.computers.isEmpty())
    }

    @Test fun relayedDeviceRowsAreMarked() {
        val devices = parseJson(
            """
            [{"id":"host","name":"Studio","platform":"macos","lastSeenAt":"2026-11-11T12:00:00Z","capabilities":[]},
             {"id":"cloud-1","name":"Cloud computer","platform":"linux","lastSeenAt":"2026-11-11T12:00:05Z",
              "capabilities":["direct-link-host","relayed-device","cloud-computer"]}]
            """,
        ).objects.mapNotNull(WireDevice::decode)
        assertFalse(devices[0].isRelayed)
        assertTrue(devices[1].isRelayed && devices[1].isCloudComputer)
        assertNotNull(devices[1].lastSeenAt)
    }

    @Test fun aPlacementCarriesTheWorktree() {
        val placement = WireCloudPlacement.decode(
            """
            {"ok":true,"deviceId":"cloud-1","cwd":"/home/user/.halterio/repos/web-app","spaceId":"s1",
             "worktree":{"repoPath":"/home/user/.halterio/repos/web-app","base":"origin/main","spaceId":"s1"}}
            """,
        )!!
        assertEquals("cloud-1", placement.deviceId)
        assertEquals("/home/user/.halterio/repos/web-app", placement.cwd)
        assertEquals("origin/main", placement.worktree?.str("base"))
        // Project-less: no worktree, the computer's home.
        val bare = WireCloudPlacement.decode("""{"ok":true,"deviceId":"cloud-2"}""")!!
        assertNull(bare.cwd)
        assertNull(bare.worktree)
        assertNull(WireCloudPlacement.decode("""{"ok":true}"""))
    }
}
