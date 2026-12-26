package dev.halterio.android

import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.Organization
import dev.halterio.android.model.Snooze
import dev.halterio.android.model.Workspace
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime

/**
 * Snooze on the phone (T21): the demo snoozes "Review PR #214" until tomorrow
 * morning. The rules are mobile-link's (tested in Rust), loaded from a host
 * build; these check that the screens' model uses them.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class SnoozeTests {
    private val dispatcher = StandardTestDispatcher()
    private fun demo(): Workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(dispatcher))
    private fun listed(workspace: Workspace) =
        workspace.sections(Organization.Attention, null, "").flatMap { it.threads }.map { it.id }

    @Test fun aSnoozedSessionWaitsOnTheShelfUntilWoken() {
        val workspace = demo()
        assertFalse("review-214" in listed(workspace))
        assertEquals(listOf("review-214"), workspace.snoozed(null, "").map { it.id })

        workspace.snooze("docs-search", Instant.now().plusSeconds(600))
        assertFalse("docs-search" in listed(workspace))
        // Soonest first.
        assertEquals(listOf("docs-search", "review-214"), workspace.snoozed(null, "").map { it.id })
        // The shelf follows the computer filter and the search.
        assertTrue(workspace.snoozed("air", "").isEmpty())
        assertEquals(listOf("docs-search"), workspace.snoozed(null, "search").map { it.id })

        workspace.wake("docs-search")
        assertTrue("docs-search" in listed(workspace))
        assertEquals(listOf("review-214"), workspace.snoozed(null, "").map { it.id })
    }

    @Test fun aSessionThatAsksComesBackEarly() {
        val workspace = demo()
        val needsYou = workspace.needsYouCount
        workspace.snooze("ios-tokens", Instant.now().plusSeconds(3600))
        // Failed counts for Needs you; snoozed, it doesn't.
        assertEquals(needsYou - 1, workspace.needsYouCount)
        // Waiting on an answer: it stays in the list, snoozed or not.
        workspace.snooze("fix-auth", Instant.now().plusSeconds(3600))
        assertTrue("fix-auth" in listed(workspace))
        assertFalse("fix-auth" in workspace.snoozed(null, "").map { it.id })
        // A side chat's question doesn't wake its parent (the desktop's rule).
        workspace.snooze("ios-app", Instant.now().plusSeconds(3600))
        assertFalse("ios-app" in listed(workspace))
        assertTrue("ios-app" in workspace.snoozed(null, "").map { it.id })
    }

    /** A session on a device the phone reaches through a paired computer (here Studio's Cloud computer) can't be snoozed from the phone. */
    @Test fun aRelayedSessionIsNotOfferedSnooze() {
        // Signed in: Studio relays its stopped Cloud computer's session.
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(dispatcher), signedIn = true)
        assertFalse(workspace.canSnooze(workspace.thread("cloud-flaky")!!))
        assertTrue(workspace.canSnooze(workspace.thread("docs-search")!!))
        workspace.snooze("cloud-flaky", Instant.now().plusSeconds(600))
        assertFalse("cloud-flaky" in workspace.snoozes)
        assertTrue("cloud-flaky" in listed(workspace))
    }

    @Test fun aSettledSessionIsOnlyOnTheSettledShelf() {
        val workspace = demo()
        workspace.archive("review-214")
        assertTrue(workspace.snoozed(null, "").isEmpty())
        assertTrue("review-214" in workspace.settled(null, "").map { it.id })
    }

    @Test fun aWokenSessionComesBackNearTheTop() {
        val workspace = demo()
        val old = workspace.thread("docs-search")!!.updatedAt
        val woke = Instant.now().minusSeconds(5)
        workspace.snoozes = workspace.snoozes + ("docs-search" to woke.toEpochMilli())
        val row = workspace.sections(Organization.Attention, null, "").flatMap { it.threads }.first { it.id == "docs-search" }
        assertTrue(row.updatedAt.isAfter(old))
        assertEquals(woke.toEpochMilli(), row.updatedAt.toEpochMilli())
    }

    @Test fun thePresetsAreTheDesktops() {
        val zone = ZoneId.of("Europe/Zurich")
        // Thursday 2026-11-19, 10:30 in Zurich.
        val now = ZonedDateTime.of(2026, 11, 19, 10, 30, 0, 0, zone).toInstant()
        val choices = Snooze.choices(now, zone)
        assertEquals(
            listOf("In 1 hour · 11:30", "This evening · 18:00", "Tomorrow · 9:00", "Next week · Mon 9:00"),
            choices.map { it.title },
        )
        val monday = ZonedDateTime.of(2026, 11, 23, 9, 0, 0, 0, zone).toInstant()
        assertEquals(monday, choices.last().until)
        assertEquals("Mon 9:00", Snooze.wakeLabel(monday, now, zone))
    }
}
