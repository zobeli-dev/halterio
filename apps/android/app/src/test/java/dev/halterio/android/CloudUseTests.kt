package dev.halterio.android

import dev.halterio.android.app.LaunchOptions
import dev.halterio.android.link.ffi.CloudUseSetting
import dev.halterio.android.link.ffi.cloudUseWith
import dev.halterio.android.model.CloudUseEdits
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoCloudUse
import dev.halterio.android.model.DemoProviders
import dev.halterio.android.model.DemoSandbox
import dev.halterio.android.model.SandboxEdgeAction
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.accountSandbox
import dev.halterio.android.model.cloudSandboxPicture
import dev.halterio.android.model.cloudUse
import dev.halterio.android.model.setCloudUse
import java.io.File
import java.time.Instant
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** How agents use Cloud (docs/design/cloud-providers.md §5) as the phone's screens drive it, against the demo's account. Mirrors the iOS `CloudUseTests`. */
@OptIn(ExperimentalCoroutinesApi::class)
class CloudUseTests {
    private fun demo(
        use: DemoCloudUse.State, providers: DemoProviders.State = DemoProviders.State.Connected, sandboxes: DemoSandbox.Scenario? = null, speed: Double = 0.0,
    ): Workspace {
        val workspace = DemoBackend.makeWorkspace(
            speed = speed, resource = { File("../../ios/Halterio/Resources/Demo/$it").takeIf(File::exists)?.readText() },
            scope = CoroutineScope(StandardTestDispatcher()), signedIn = true, providers = providers, use = use,
        )
        sandboxes?.let { DemoSandbox.apply(it, workspace, Instant.now()) }
        return workspace
    }

    @Test fun manyMachinesAreWarnedAboutAndNothingIsInTheWay() = runBlocking {
        val warned = demo(DemoCloudUse.State.Warning, sandboxes = DemoSandbox.Scenario.Several)
        assertEquals("4 machines are running in your Boat account. Boat bills you for each one.", warned.cloudUse?.warning)
        assertTrue(warned.accountCloud!!.canAdd)
        val picture = warned.cloudSandboxPicture()
        assertEquals("3 sandboxes running", picture.summary)
        assertNull(picture.limit)
        // A higher number asks for no warning; never is a value too.
        warned.setCloudUse(CloudUseSetting.WARN_AT, 8u)
        assertEquals(8u, warned.cloudUse?.warnAt)
        assertNull(warned.cloudUse?.warning)
        warned.setCloudUse(CloudUseSetting.WARN_AT, null)
        assertNull(warned.cloudUse!!.warnAt)
        assertNull(demo(DemoCloudUse.State.Usual, sandboxes = DemoSandbox.Scenario.Several).cloudUse!!.warning)
    }

    @Test fun aCloudComputerIsAddedPastTheOldLimit() {
        val cloud = demo(DemoCloudUse.State.Usual).accountCloud!!
        assertTrue(cloud.copy(limit = 1).canAdd)
        // 0 isn't a limit: there is nothing to make one on.
        assertFalse(cloud.copy(limit = 0).canAdd)
    }

    @Test fun anOlderEdgeKeepsItsLimitsAndHasNoSetting() = runBlocking {
        val several = DemoSandbox.Scenario.Several
        for (old in listOf(demo(DemoCloudUse.State.Old, sandboxes = several), demo(DemoCloudUse.State.Usual, DemoProviders.State.Old, several))) {
            assertNull(old.cloudUse)
            old.setCloudUse(CloudUseSetting.MAX_RUNNING, 3u)
            assertEquals(CloudUseEdits(), old.cloudUseEdits)
            val picture = old.cloudSandboxPicture()
            assertEquals("3 of 16 sandboxes running", picture.summary)
            assertEquals("Up to 16 sandboxes run at once, 8 for one session.", picture.limit)
            assertFalse(old.accountCloud!!.copy(limit = 2).canAdd)
        }
        // Nothing connected: nothing it would be about.
        assertNull(demo(DemoCloudUse.State.Usual, DemoProviders.State.None).cloudUse)
        assertNull(DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher())).cloudUse)
    }

    @Test fun aChangeShowsAtOnceAndTheLastOneIsKept() = runTest {
        val workspace = demo(DemoCloudUse.State.Usual, speed = 1.0)
        // As the screen makes it, and the screen closes while it saves.
        val saving = backgroundScope.launch(start = CoroutineStart.UNDISPATCHED) { workspace.setCloudUse(CloudUseSetting.MAX_RUNNING, 4u) }
        assertEquals(4u, workspace.cloudUse?.maxRunning)
        assertNull(workspace.accountCloud!!.agentUse!!.maxRunning)
        saving.cancel()
        // Made while the first is on its way: sent after it, by the same task.
        workspace.setCloudUse(CloudUseSetting.MAX_RUNNING, 6u)
        workspace.setCloudUse(CloudUseSetting.SANDBOX_IDLE, null)
        assertNull(workspace.accountCloud!!.agentUse!!.maxRunning)
        saving.join()
        assertEquals(CloudUseEdits(), workspace.cloudUseEdits)
        val use = workspace.accountCloud!!.agentUse!!
        assertEquals(6u, use.maxRunning)
        assertNull(use.sandboxIdleMinutes)
        assertTrue(workspace.cloudUse!!.note!!.startsWith("Your Boat account stops every machine"))
        // The same again is no change.
        workspace.setCloudUse(CloudUseSetting.MAX_RUNNING, 6u)
        assertEquals(CloudUseEdits(), workspace.cloudUseEdits)
        // Signing out leaves nothing of it.
        launch(start = CoroutineStart.UNDISPATCHED) { workspace.setCloudUse(CloudUseSetting.MAX_RUNNING, null) }
        assertTrue(workspace.cloudUseEdits.saving)
        workspace.accountCloud = null
        advanceUntilIdle()
        assertEquals(CloudUseEdits(), workspace.cloudUseEdits)
        assertNull(workspace.accountCloud)
    }

    /** A list asked for before a save finished still has the old numbers. */
    @Test fun anAnswerAskedForBeforeASaveDoesNotPutTheOldNumberBack() {
        val cloud = demo(DemoCloudUse.State.Usual).accountCloud!!
        val old = cloud.agentUse!!
        val new = cloudUseWith(old, CloudUseSetting.MAX_RUNNING, 6u)
        val saved = cloud.saved(new)
        assertEquals(new, saved.read(old, cloud.useSaves).agentUse)
        // One asked for since counts.
        assertEquals(old, saved.read(old, saved.useSaves).agentUse)
        assertNull(saved.read(null, saved.useSaves).agentUse)
    }

    @Test fun whatHalterioCannotPromiseIsSaid() = runBlocking {
        val workspace = demo(DemoCloudUse.State.Usual)
        assertNull(workspace.cloudUse!!.note)
        workspace.setCloudUse(CloudUseSetting.DELETE_STOPPED, null)
        assertEquals("Boat deletes a stopped machine after 14 days.", workspace.cloudUse!!.note)
    }

    @Test fun atThePersonsOwnMaximumASandboxSaysWhereTheNumberLives() = runBlocking {
        val workspace = demo(DemoCloudUse.State.Max, sandboxes = DemoSandbox.Scenario.Several)
        workspace.accountSandbox(SandboxEdgeAction.Start, "sb-91aa07d4")
        assertEquals(
            "Couldn’t start the sandbox. Agents may run 3 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, under Computers.",
            workspace.sandbox.errors["sb-91aa07d4"],
        )
        workspace.setCloudUse(CloudUseSetting.MAX_RUNNING, 4u)
        workspace.accountSandbox(SandboxEdgeAction.Start, "sb-91aa07d4")
        assertNull(workspace.sandbox.errors["sb-91aa07d4"])
        assertEquals("4 sandboxes running", workspace.cloudSandboxPicture().summary)
    }

    @Test fun capturesSayHowTheAccountHasIt() {
        assertEquals(DemoCloudUse.State.Warning, LaunchOptions(screen = "accountComputersWarning").demoUse)
        assertEquals(DemoCloudUse.State.Usual, LaunchOptions(screen = "accountCloudUse").demoUse)
        val asked = LaunchOptions.fromExtras(mapOf("screen" to "accountCloudUse", "demoUse" to "never"), debug = true)
        assertEquals(DemoCloudUse.State.Never, asked.demoUse)
        assertNotNull(asked.screen)
    }
}
