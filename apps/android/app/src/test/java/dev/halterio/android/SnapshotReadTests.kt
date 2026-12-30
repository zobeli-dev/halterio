package dev.halterio.android

import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.referentialEqualityPolicy
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.snapshots.SnapshotStateObserver
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Organization
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * The derived states the Sessions list reads, observed as Compose observes them: the release
 * crash "Reading a state that was created after the snapshot was taken" (DAN-157), which came
 * from derived states sharing `Workspace`'s side chat families and Hive rows.
 */
class SnapshotReadTests {
    @Test
    fun aSessionsListOnScreenTakesEachChangeFromTheLink() {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, resource = { null })
        val sections by derivedStateOf { workspace.sections(Organization.Attention, null, "") }
        val settled by derivedStateOf { workspace.settled(null, "") }
        val snoozed by derivedStateOf { workspace.snoozed(null, "") }
        val hive by derivedStateOf { workspace.hiveSection(null, "") }
        val rows = derivedStateOf(referentialEqualityPolicy()) { listOf(hive.size, sections.size, snoozed.size, settled.size) }
        val provider = derivedStateOf(referentialEqualityPolicy()) { listOf(rows.value) }
        val observer = SnapshotStateObserver { it() }
        observer.start()
        observer.observeReads(this, {}) { provider.value }
        repeat(20) { turn ->
            workspace.threads = workspace.threads.map { it.copy(title = "${it.title} $turn") }
            Snapshot.sendApplyNotifications()
            observer.observeReads(this, {}) { provider.value }
        }
        assertEquals(4, rows.value.size)
        observer.stop()
    }
}
