package dev.halterio.android

import dev.halterio.android.link.ffi.ContinuationOpen
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.continuation
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * A session continued on another computer (DAN-130), on the demo's pair:
 * "Search results page layout" on Studio went on on Air. The words and the
 * rules are mobile-link's, loaded from a host build (`buildHostLink`).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class ContinuationTests {
    private fun demo(): Workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher()))

    @Test fun bothEndsOpenTheOtherAndTheNewOneSaysFromWhere() {
        val workspace = demo()
        val original = workspace.continuation("docs-search")!!
        assertNull(original.from)
        assertEquals(listOf(ContinuationOpen("docs-search-air", "Open “Search results page layout (continued)” on Air")), original.open)
        val next = workspace.continuation("docs-search-air")!!
        assertEquals("Continued from Studio", next.from)
        assertEquals(listOf(ContinuationOpen("docs-search", "Open “Search results page layout” on Studio")), next.open)
        assertNull(workspace.continuation("fix-auth"))
    }

    @Test fun anOriginalThatIsGoneIsNamedButNotOpened() {
        val workspace = demo()
        workspace.threads = workspace.threads.filter { it.id != "docs-search" }
        val next = workspace.continuation("docs-search-air")!!
        assertEquals("Continued from Studio", next.from)
        assertTrue(next.open.isEmpty())
    }
}
