package dev.halterio.android

import dev.halterio.android.link.ffi.ProjectRow
import dev.halterio.android.link.ffi.RelayedDevice
import dev.halterio.android.link.ffi.projectSections
import dev.halterio.android.link.ffi.relayedDeviceName
import dev.halterio.android.link.ffi.relayedDistros
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Harness
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Workspace
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * WSL distros through a paired Windows computer (W7c). The rules (which
 * relayed devices are distros, the projects' order, the "on <computer>" name)
 * are mobile-link's `relayed.rs`, tested in Rust and loaded here from a host
 * build; these check the bindings and that the screens' model uses them.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class WslDistroTests {
    private val dispatcher = StandardTestDispatcher()
    private fun demo(): Workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(dispatcher), wslDistro = true)
    private val opus = ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high")

    @Test fun theBindingsListTheHostsProjectsThenTheDistros() {
        val distros = relayedDistros(
            "pc",
            listOf(
                RelayedDevice("ubuntu", "Ubuntu (WSL)", listOf("relayed-device")),
                RelayedDevice("cloud", "Cloud computer", listOf("relayed-device", "cloud-computer")),
            ),
        )
        assertEquals(listOf("ubuntu"), distros.map { it.id })
        val sections = projectSections(
            "pc", distros,
            listOf(
                ProjectRow("u1", "ubuntu", "engine", false),
                ProjectRow("p1", "pc", "site", false),
                ProjectRow("c1", "cloud", "billing", false),
            ),
        )
        assertEquals(listOf(listOf("p1"), listOf("u1")), sections.map { it.projectIds })
        assertEquals(listOf(null, "Ubuntu (WSL)"), sections.map { it.title })
        assertEquals("Ubuntu (WSL) on Gaming PC", relayedDeviceName("Ubuntu (WSL)", "Gaming PC"))
    }

    @Test fun theWindowsComputerCarriesItsDistroAndItsProjects() {
        val pc = demo().host("gaming-pc")!!
        assertEquals(listOf("Ubuntu (WSL)"), pc.distros.map { it.name })
        assertEquals(listOf("pc-site", "wsl-engine", "wsl-dotfiles"), pc.projects.map { it.id })
        assertNull(DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(dispatcher)).host("gaming-pc"))
    }

    @Test fun aSessionInADistrosProjectRunsThereAndSaysSo() {
        val workspace = demo()
        val engine = workspace.host("gaming-pc")!!.projects.first { it.id == "wsl-engine" }
        val id = workspace.createThread("gaming-pc", engine, "main", true, opus, AccessMode.AcceptEdits, "Port the build script")
        val thread = workspace.thread(id)!!
        assertEquals("wsl-ubuntu", thread.computerId)
        assertEquals("Ubuntu (WSL) on Gaming PC", thread.computerName)
        assertTrue(!thread.onCloudComputer)
        val site = workspace.host("gaming-pc")!!.projects.first { it.id == "pc-site" }
        val own = workspace.createThread("gaming-pc", site, "main", false, opus, AccessMode.AcceptEdits, "Fix the footer")
        assertNull(workspace.thread(own)?.computerId)
    }
}
