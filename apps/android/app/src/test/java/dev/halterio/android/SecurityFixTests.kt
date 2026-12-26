package dev.halterio.android

import dev.halterio.android.app.LaunchOptions
import dev.halterio.android.link.PairedHostStore
import dev.halterio.android.link.ffi.KnownHostKey
import dev.halterio.android.link.ffi.pairedKeyShadowed
import dev.halterio.android.link.ffi.pairingConflict
import dev.halterio.android.link.ffi.pairingDirectoryUnreadable
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.SafeLinks
import dev.halterio.android.model.Workspace
import dev.halterio.android.notifications.NotificationCategory
import dev.halterio.android.notifications.NotificationRules
import dev.halterio.android.pairing.PairingOffer
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.nio.file.Files
import java.time.Instant

/** The phone's side of the 2026-12-05 security audit (docs/security/full-audit-2026-12-05.md). */
@OptIn(ExperimentalCoroutinesApi::class)
class SecurityFixTests {
    // M-02: a link never pairs by itself.

    @Test fun aPairingLinkLeadsToAConfirmationNeverStraightToPairing() {
        val start = PairingOffer.start(PairingOfferTests.uri, Instant.ofEpochSecond(1_700_000_000))
        assertTrue(start is PairingOffer.Start.Confirm)
        start as PairingOffer.Start.Confirm
        assertEquals("Daniel's MacBook Pro & co", start.offer.name)
        assertEquals(PairingOfferTests.uri, start.uri)
        assertTrue(PairingOffer.start(PairingOfferTests.uri, Instant.ofEpochSecond(1_900_000_000)) is PairingOffer.Start.Refused)
        assertTrue(PairingOffer.start("https://example.com") is PairingOffer.Start.Refused)
    }

    // M-03: a release build takes no launch extras from other apps.

    @Test fun aReleaseBuildReadsNoLaunchExtras() {
        val extras = mapOf<String, Any?>(
            "screen" to "thread", "demo" to true, "tab" to "settings", "openChat" to "c1",
            "pairOffer" to PairingOfferTests.uri, "notificationPermission" to "denied", "edgeURL" to "http://evil",
        )
        assertEquals(LaunchOptions(), LaunchOptions.fromExtras(extras, debug = false))
        val debug = LaunchOptions.fromExtras(extras, debug = true)
        assertEquals("thread", debug.screen)
        assertTrue(debug.demo)
        assertEquals(PairingOfferTests.uri, debug.pairOffer)
        assertEquals("http://evil", debug.edgeUrl)
    }

    // MB-1: a pairing never takes over a known computer's id.

    @Test fun aPairingNeverTakesOverAKnownIdWithAnotherKey() {
        val paired = listOf(KnownHostKey("mac", ByteArray(32) { 1 }))
        assertNull(pairingConflict("mac", ByteArray(32) { 1 }, paired, null))
        assertNull(pairingConflict("studio", ByteArray(32) { 2 }, paired, null))
        assertNotNull(pairingConflict("mac", ByteArray(32) { 2 }, paired, null))
        assertNotNull(pairingConflict("laptop", ByteArray(32) { 2 }, paired, ByteArray(32) { 3 }))
        // F1-14: at dial time a pairing the account lists with another key isn't dialed.
        assert(pairedKeyShadowed(ByteArray(32) { 1 }, ByteArray(32) { 2 }))
        assert(!pairedKeyShadowed(ByteArray(32) { 1 }, ByteArray(32) { 1 }))
        assert(!pairedKeyShadowed(ByteArray(32) { 1 }, null))
        assert(pairingDirectoryUnreadable().contains("didn’t pair"))
    }

    // MB-2: a notification answers only its own request.

    @Test fun aNotificationAnswersOnlyItsOwnRequest() = runTest {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher()))
        val waiting = workspace.threads.first { it.pending != null }
        val id = waiting.pending!!.id
        assertEquals(NotificationRules.Answer.Answer, NotificationRules.answer(id, waiting, online = true))
        // Another request waits now: never answered from the old notification.
        assertEquals(NotificationRules.Answer.Replaced, NotificationRules.answer("older", waiting, online = true))
        assertEquals(NotificationRules.Answer.Replaced, NotificationRules.answer("", waiting, online = true))
        // Not known yet: wait for the link.
        assertEquals(NotificationRules.Answer.Wait, NotificationRules.answer("older", waiting, online = false))
        assertEquals(NotificationRules.Answer.Wait, NotificationRules.answer("older", null, online = true))
        val answered = waiting.copy(pending = null, indicator = ChatIndicator.Working)
        assertEquals(NotificationRules.Answer.Answered, NotificationRules.answer(id, answered, online = true))
        // The workspace refuses an answer for another request id.
        assertFalse(workspace.respondNow(waiting.id, Workspace.Decision.Allow, requestId = "older"))
        assertNotNull(workspace.thread(waiting.id)?.pending)
        assertTrue(workspace.respondNow(waiting.id, Workspace.Decision.Allow, requestId = id))
    }

    // MB-5: the lock screen never shows what a session asks.

    @Test fun theLockScreenShowsOnlyThatASessionNeedsYou() {
        assertEquals("A session needs you", NotificationRules.lockScreenText(NotificationCategory.NeedsYou))
        for (category in NotificationCategory.entries) assertFalse(NotificationRules.lockScreenText(category).contains("run"))
    }

    // MB-6: links from a computer.

    @Test fun linksFromAComputerOpenOnlyOverHttps() {
        assertEquals("https://example.com/login", SafeLinks.https("https://example.com/login"))
        assertNull(SafeLinks.https("halterio://pair?v=1"))
        assertNull(SafeLinks.https("http://example.com"))
        assertNull(SafeLinks.https("intent://x#Intent;end"))
        assertNull(SafeLinks.https("https://user@example.com"))
        assertNull(SafeLinks.https(""))
        assertEquals("https://github.com/acme/app/pull/1", SafeLinks.pullRequest("https://github.com/acme/app/pull/1"))
        assertNull(SafeLinks.pullRequest("https://evil.example/acme/app/pull/1"))
        assertNull(SafeLinks.pullRequest("halterio://pair?v=1"))
    }

    // WB-1: Direct Link pins survive a restart.

    @Test fun directLinkPinsAreKept() {
        val dir = Files.createTempDirectory("pins").toFile()
        val store = PairedHostStore(dir)
        assertTrue(store.dlPins.isEmpty())
        store.addDlPins(listOf("mac", "studio"))
        store.addDlPins(listOf("mac"))
        assertEquals(setOf("mac", "studio"), PairedHostStore(dir).dlPins)
        assertEquals(emptySet<String>(), PairedHostStore(null).dlPins)
        dir.deleteRecursively()
    }
}
