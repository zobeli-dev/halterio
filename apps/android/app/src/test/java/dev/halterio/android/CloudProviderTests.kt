package dev.halterio.android

import dev.halterio.android.link.ffi.CloudDisconnect
import dev.halterio.android.link.ffi.CloudMachineUse
import dev.halterio.android.link.ffi.CloudProviderSignInStep
import dev.halterio.android.link.ffi.CloudUnavailable
import dev.halterio.android.link.ffi.readAccountProviders
import dev.halterio.android.model.CloudAccess
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoProviders
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.cloud
import dev.halterio.android.model.cloudComputerNeed
import dev.halterio.android.model.cloudProviderSignInStep
import dev.halterio.android.model.cloudProviders
import dev.halterio.android.model.cloudUnavailableLine
import dev.halterio.android.model.connectCloudProvider
import dev.halterio.android.model.disconnectCloudProvider
import dev.halterio.android.model.needsCloudProvider
import dev.halterio.android.model.others
import dev.halterio.android.model.setCloudMachinePlace
import dev.halterio.android.model.startCloudProviderSignIn
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun demoResource(name: String): String? = File("../../ios/Halterio/Resources/Demo/$name").takeIf(File::exists)?.readText()

/**
 * The person's cloud provider accounts (docs/design/cloud-providers.md §1) as
 * the phone's screens drive them, against the demo's scripted ones.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class CloudProviderTests {
    private fun workspace(state: DemoProviders.State, signedIn: Boolean = true): Workspace = DemoBackend.makeWorkspace(
        speed = 0.0, resource = ::demoResource, scope = CoroutineScope(StandardTestDispatcher()), signedIn = signedIn, providers = state,
    )

    @Test fun aConnectedAccountSaysWhatIsInIt() {
        val providers = workspace(DemoProviders.State.Connected).cloudProviders!!
        val boat = providers.connections.single()
        assertEquals("Boat", boat.name)
        assertEquals("Connected", boat.state)
        assertNull(boat.note)
        assertEquals("dani@halterio-demo.dev · 2 Cloud computers", boat.detail)
        assertTrue(providers.makesComputers && providers.places.isEmpty())
        assertEquals(listOf("sprites", "freestyle", "railway", "daytona"), providers.others.map { it.id })
        assertEquals(
            listOf("New Cloud computers", "New sandboxes"), workspace(DemoProviders.State.Several).cloudProviders?.places?.map { it.title },
        )
    }

    @Test fun anEdgeFromBeforeCloudProvidersShowsNothingOfThem() {
        val old = workspace(DemoProviders.State.Old)
        assertNull(old.cloudProviders)
        assertFalse(old.needsCloudProvider)
        assertTrue(old.accountCloud!!.canAdd)
        // Signed out there is no Cloud, so nothing to connect either.
        assertFalse(workspace(DemoProviders.State.Connected, signedIn = false).needsCloudProvider)
    }

    /** New session on Cloud: what is missing, and only a step that helps. */
    @Test fun aCloudSessionWithoutAComputerSaysWhatHelps() {
        for (state in listOf(DemoProviders.State.Connected, DemoProviders.State.Reconnect, DemoProviders.State.Old)) {
            assertNull(workspace(state).cloudComputerNeed)
        }
        val none = workspace(DemoProviders.State.None).cloudComputerNeed!!
        assertEquals("Connect a cloud provider", none.button)
        assertNull(none.provider)
        // Daytona alone: a provider is connected, and none that would do.
        val sandboxes = workspace(DemoProviders.State.Sandboxes)
        assertFalse(sandboxes.needsCloudProvider)
        assertFalse(sandboxes.accountCloud!!.canAdd)
        assertEquals(
            "What you have connected runs only sandboxes. Connect Boat, Fly.io Sprites or Freestyle to send this.",
            sandboxes.cloudComputerNeed!!.text,
        )
        assertTrue("Connect Boat, Fly.io Sprites or Freestyle to add" in sandboxes.cloudProviders!!.addNote!!)
    }

    /** Where no provider is offered, a computer that has no Cloud either isn't blamed for it. */
    @Test fun whereNoProviderIsOfferedNobodyIsSentToSignInOnTheComputer() {
        val workspace = workspace(DemoProviders.State.Unoffered)
        assertNull(workspace.cloudProviders)
        assertNull(workspace.cloudComputerNeed)
        assertEquals(CloudAccess.Unavailable(CloudUnavailable.NOT_SIGNED_IN), workspace.cloud("studio").access)
        assertEquals("Cloud isn’t available for this account yet.", workspace.cloudUnavailableLine(workspace.host("studio")))
        assertEquals("Cloud isn’t available for this account yet.", workspace.cloudUnavailableLine(null))
        // With a provider to connect, the computer really is signed out.
        workspace.accountCloud = workspace.accountCloud!!.copy(providers = workspace(DemoProviders.State.None).accountCloud!!.providers)
        assertTrue(workspace.cloudUnavailableLine(workspace.host("studio"))!!.startsWith("Sign in to Halterio on Studio"))
    }

    /** An older Cloud computer is left where no provider is offered: nothing would make another. */
    @Test fun nothingIsAddedWhereNoProviderIsOffered() {
        val cloud = workspace(DemoProviders.State.Connected).accountCloud!!
        assertTrue(cloud.canAdd)
        val left = cloud.copy(providers = readAccountProviders("""{"providers":[],"connections":[]}"""))
        assertTrue(left.available)
        assertFalse(left.canAdd)
    }

    @Test fun aKeyConnectsAProviderAndARefusedOneSaysWhy() = runBlocking {
        val workspace = workspace(DemoProviders.State.None)
        assertTrue(workspace.needsCloudProvider)
        assertFalse(workspace.accountCloud!!.canAdd)
        assertEquals("Boat doesn’t accept this API key. Check it, or make a new one.", workspace.connectCloudProvider("boat", "bad"))
        assertTrue(workspace.needsCloudProvider)
        assertNull(workspace.connectCloudProvider("boat", "boat_1"))
        assertFalse(workspace.needsCloudProvider)
        assertTrue(workspace.accountCloud!!.canAdd)
        // One that runs only sandboxes has no room for a Cloud computer.
        val sandboxes = workspace(DemoProviders.State.None)
        assertNull(sandboxes.connectCloudProvider("daytona", "k"))
        assertFalse(sandboxes.cloudProviders!!.makesComputers)
        assertFalse(sandboxes.accountCloud!!.canAdd)
    }

    @Test fun aSignInIsAskedAboutUntilItLands() = runBlocking {
        val workspace = workspace(DemoProviders.State.Reconnect)
        assertTrue(workspace.cloudProviders!!.connections.single().needsReconnect)
        assertFalse(workspace.accountCloud!!.canAdd)
        val signIn = workspace.startCloudProviderSignIn("boat")
        assertEquals(CloudProviderSignInStep.Waiting, workspace.cloudProviderSignInStep(signIn))
        assertEquals(CloudProviderSignInStep.Waiting, workspace.cloudProviderSignInStep(signIn))
        assertEquals(CloudProviderSignInStep.Connected, workspace.cloudProviderSignInStep(signIn))
        assertFalse(workspace.cloudProviders!!.connections.single().needsReconnect)
        assertTrue(workspace.accountCloud!!.canAdd)
    }

    @Test fun disconnectingAsksAboutTheMachinesLeft() = runBlocking {
        val workspace = workspace(DemoProviders.State.Connected)
        val boat = workspace.cloudProviders!!.connections.single()
        assertTrue(boat.hasMachines && "2 Cloud computers" in boat.disconnectText)
        assertTrue(workspace.disconnectCloudProvider(boat, forget = false) is CloudDisconnect.MachinesLeft)
        assertEquals(1, workspace.cloudProviders!!.connections.size)
        assertTrue(workspace.disconnectCloudProvider(boat, forget = true) is CloudDisconnect.Done)
        assertTrue(workspace.needsCloudProvider)
        assertTrue(workspace.accountCloud!!.computers.isEmpty())
        assertTrue(workspace.hosts.none { it.isCloudComputer })
    }

    @Test fun newMachinesGoWhereThePersonSays() = runBlocking {
        val workspace = workspace(DemoProviders.State.Several)
        assertEquals(listOf("cx-demo-boat", "cx-demo-boat"), workspace.cloudProviders!!.places.map { it.connectionId })
        assertNull(workspace.setCloudMachinePlace(CloudMachineUse.SANDBOXES, "cx-demo-daytona"))
        assertEquals(listOf("cx-demo-boat", "cx-demo-daytona"), workspace.cloudProviders!!.places.map { it.connectionId })
    }
}
