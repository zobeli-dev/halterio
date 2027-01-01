package dev.halterio.android

import dev.halterio.android.link.LinkIdentity
import dev.halterio.android.link.LiveBackend
import dev.halterio.android.link.PairedHost
import dev.halterio.android.link.PairedHostStore
import dev.halterio.android.link.ffi.PairingDevice
import dev.halterio.android.link.ffi.SavedSessions
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.Workspace
import dev.halterio.android.notifications.NotificationCategory
import dev.halterio.android.notifications.NotificationPreferences
import dev.halterio.android.notifications.NotificationRules
import java.io.File
import java.nio.file.Files
import java.time.Instant
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** What the last launch knew, at the next one (`mobile-link`'s `saved`). */
@OptIn(ExperimentalCoroutinesApi::class)
class SavedSessionsTests {
    @Before fun main() = Dispatchers.setMain(UnconfinedTestDispatcher())

    @After fun reset() = Dispatchers.resetMain()

    private val directory: File = Files.createTempDirectory("saved").toFile()

    private fun launch(): Pair<Workspace, LiveBackend> {
        File(directory, "sessions.json").writeText(
            """{"computers":{"mac":{
              "devices":[{"id":"mac","name":"Studio","platform":"macos"}],
              "spaces":[{"id":"s","deviceId":"mac","path":"/code/app"}],
              "chats":[{"id":"c","deviceId":"mac","spaceId":"s","title":"Fix the build","lastMessageAt":"2026-12-31T10:00:00Z"}],
              "preferences":{}}}}""",
        )
        val store = PairedHostStore(null)
        store.upsert(PairedHost("mac", "Mac", ByteArray(32), "", emptyList(), emptyList(), Instant.now()))
        val live = LiveBackend(
            store, LinkIdentity(Files.createTempDirectory("link").toFile()), PairingDevice("Pixel", "android", "0"), SavedSessions(directory.path),
        )
        val workspace = Workspace(isDemo = false)
        live.attach(workspace)
        live.rebuild()
        return workspace to live
    }

    @Test fun theListIsThereBeforeAnyComputerAnswers() {
        val (workspace, live) = launch()
        val thread = workspace.thread("c")!!
        assertEquals("Fix the build", thread.title)
        assertEquals("app", thread.project.name)
        assertTrue(thread.saved)
        assertEquals(ChatIndicator.Idle, thread.indicator)
        assertEquals("Studio", workspace.hosts.first().name)
        // An answer from a notification waits for the computer's own row.
        assertEquals(NotificationRules.Answer.Wait, NotificationRules.answer("r", thread, online = true))
        live.shutdown()
    }

    @Test fun aForgottenComputerIsGoneAtTheNextLaunch() {
        val (_, live) = launch()
        live.forget("mac")
        assertNull(SavedSessions(directory.path).computer("mac"))
        live.shutdown()
    }

    @Test fun whatTheListTurnsIntoIsNotNews() {
        fun row(indicator: ChatIndicator, saved: Boolean) = NotificationRules.Snapshot("c", "mac", "Fix", indicator, saved = saved)
        val context = NotificationRules.Context(NotificationPreferences(NotificationCategory.entries.toSet()))
        for (now in listOf(ChatIndicator.Completed, ChatIndicator.Errored, ChatIndicator.AwaitingInput)) {
            val after = listOf(row(now, saved = false))
            assertTrue(NotificationRules.plan(listOf(row(ChatIndicator.Idle, saved = true)), after, context).deliver.isEmpty())
            assertFalse(NotificationRules.plan(listOf(row(ChatIndicator.Idle, saved = false)), after, context).deliver.isEmpty())
        }
    }
}
