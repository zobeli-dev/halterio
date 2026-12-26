package dev.halterio.android

import dev.halterio.android.model.DiffFile
import dev.halterio.android.model.Workspace
import org.junit.Assert.assertEquals
import org.junit.Test

/** The Changes sheet without files: loading, then the error, then empty. */
class ChangesStateTests {
    @Test fun loadingThenErrorThenEmpty() {
        val workspace = Workspace(isDemo = false)
        assertEquals(Workspace.ChangesState.Empty, workspace.changesState("s"))
        workspace.diffsLoading = setOf("s")
        workspace.diffErrors = mapOf("s" to "Couldn’t load the changes. The connection closed.")
        assertEquals(Workspace.ChangesState.Loading, workspace.changesState("s"))
        workspace.diffsLoading = emptySet()
        assertEquals(Workspace.ChangesState.Failed("Couldn’t load the changes. The connection closed."), workspace.changesState("s"))
        workspace.diffErrors = emptyMap()
        workspace.diffs = mapOf("s" to emptyList())
        assertEquals(Workspace.ChangesState.Empty, workspace.changesState("s"))
        // A refresh over files already here keeps showing them.
        workspace.diffs = mapOf("s" to listOf(DiffFile("a.kt", 1, 0, emptyList())))
        workspace.diffsLoading = setOf("s")
        assertEquals(Workspace.ChangesState.Files, workspace.changesState("s"))
    }
}
