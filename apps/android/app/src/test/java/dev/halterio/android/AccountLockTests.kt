package dev.halterio.android

import dev.halterio.android.account.ACCOUNT_LOCK_OFF_COPY
import dev.halterio.android.account.AccountLockState
import dev.halterio.android.account.AccountMember
import dev.halterio.android.account.JoinAlerts
import dev.halterio.android.account.JoinRequest
import dev.halterio.android.account.LockConfirmCard
import dev.halterio.android.account.approverNames
import dev.halterio.android.account.joinCodeGroups
import dev.halterio.android.account.waitingCopy
import dev.halterio.android.screens.memberId
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AccountLockTests {
    private val pixel = JoinRequest("phone-1", "Pixel 9", "phone", "android", "4821-0937-5512-6630")

    @Test
    fun theCardFollowsTheState() {
        assertEquals(AccountLockState.Card.Hidden, AccountLockState().card)
        assertEquals(AccountLockState.Card.Off, AccountLockState(available = true).card)
        // Off asks for nothing: signing in is enough.
        assertEquals(0, AccountLockState(available = true, devices = 3).attentionCount)
        assertEquals(
            AccountLockState.Card.Waiting("1111-2222-3333-4444"),
            AccountLockState(available = true, enabled = true, joinCode = "1111-2222-3333-4444").card,
        )
        assertEquals(AccountLockState.Card.On(listOf(pixel)), AccountLockState(available = true, enabled = true, approved = true, pending = listOf(pixel)).card)
        // F3-4: a lock this phone holds back asks the person first.
        val held = LockConfirmCard("s", "Account lock was turned on from “Mac mini”", "")
        assertEquals(AccountLockState.Card.Confirm(held), AccountLockState(available = true, confirm = held).card)
        assertEquals(1, AccountLockState(available = true, confirm = held).attentionCount)
    }

    @Test
    fun copyIsSentenceCaseWithCurlyApostrophes() {
        assertEquals("Pixel 9 wants to join your account", pixel.title)
        assertEquals("A device wants to join your account", pixel.copy(name = " ").title)
        assertEquals("Cloud computer", pixel.copy(kind = "cloud").kindLabel)
        assertFalse(ACCOUNT_LOCK_OFF_COPY.contains('\''))
    }

    @Test
    fun eachRequestIsAnnouncedOnceAndOnlyOnAnApprovedPhone() {
        val alerts = JoinAlerts()
        val state = AccountLockState(available = true, enabled = true, approved = true, pending = listOf(pixel))
        assertEquals(listOf(pixel), alerts.take(state))
        assertEquals(emptyList<JoinRequest>(), alerts.take(state))
        val browser = JoinRequest("browser-1", "Chrome on macOS", "browser", "web", "0384-2291-7765-1408")
        assertEquals(listOf(browser), alerts.take(state.copy(pending = listOf(pixel, browser))))
        val waiting = AccountLockState(available = true, enabled = true, pending = listOf(pixel.copy(id = "z")))
        assertEquals(emptyList<JoinRequest>(), alerts.take(waiting))
        assertEquals(listOf("z"), alerts.take(waiting.copy(approved = true)).map { it.id })
    }

    @Test
    fun theCodeShowsInItsGroups() {
        assertEquals(listOf("4821", "0937", "5512", "6630"), joinCodeGroups("4821-0937-5512-6630"))
        assertEquals(listOf("ABCDEF"), joinCodeGroups("ABCDEF"))
        assertEquals("Phone · Android", pixel.detail)
        assertEquals("Computer · macOS", JoinRequest("x", "mac", "computer", "macos", "").detail)
        assertEquals("Cloud computer", JoinRequest("x", "box", "cloud", "", "").detail)
    }

    @Test
    fun aWaitingPhoneSaysWhereToGo() {
        val mac = AccountMember("a", "MacBook Pro", "computer", "macos", status = AccountMember.Status.Approved)
        val chrome = AccountMember("b", "Chrome on macOS", "browser", "web", status = AccountMember.Status.Approved)
        val pixel = AccountMember("c", "Pixel 9", "phone", "android", status = AccountMember.Status.Approved)
        val unnamed = AccountMember("d", "", "phone", "ios", status = AccountMember.Status.Approved)
        assertNull(approverNames(emptyList()))
        assertEquals("MacBook Pro", approverNames(listOf(mac)))
        assertEquals("MacBook Pro", approverNames(listOf(mac, mac)))
        assertEquals("MacBook Pro or Chrome on macOS", approverNames(listOf(mac, chrome)))
        assertEquals("MacBook Pro, Chrome on macOS or Pixel 9", approverNames(listOf(mac, chrome, pixel)))
        assertEquals("MacBook Pro, Chrome on macOS, Pixel 9 or another of your devices", approverNames(listOf(mac, chrome, pixel, unnamed)))
        assertEquals("A phone", unnamed.displayName)
    }

    @Test
    fun aComputerThatCantShowTheRequestIsntWhereToGo() {
        val laptop = AccountMember("a", "Laptop", "computer", "windows", status = AccountMember.Status.Approved, offline = true)
        val pixel = AccountMember("c", "Pixel 9", "phone", "android", status = AccountMember.Status.Approved)
        val both = waitingCopy(listOf(laptop, pixel))
        assertTrue(both, both.startsWith("Open Halterio on Pixel 9 and approve"))
        assertTrue(both, both.contains("If nothing is waiting there, restart Halterio on it."))
        assertFalse(both, both.contains("Laptop"))
        val alone = waitingCopy(listOf(laptop))
        assertTrue(alone, alone.startsWith("Laptop can approve this phone, but Halterio isn’t connected there now."))
        assertTrue(alone, alone.contains("restart it"))
        assertTrue(waitingCopy(emptyList()).contains("recovery code"))
        assertFalse((both + alone).contains('\''))
    }

    @Test
    fun theSettingsBadgeCountsWhatNeedsYou() {
        assertEquals(0, AccountLockState(available = true).attentionCount)
        assertEquals(1, AccountLockState(available = true, enabled = true, joinCode = "1").attentionCount)
        assertEquals(0, AccountLockState(available = true, enabled = true, approved = true).attentionCount)
        assertEquals(2, AccountLockState(available = true, enabled = true, approved = true, pending = listOf(pixel, pixel)).attentionCount)
        val members = listOf(AccountMember("a", "a", "phone", ""))
        assertEquals(4, AccountLockState(available = true, devices = 4).deviceCount)
        assertEquals(1, AccountLockState(available = true, devices = 4, members = members).deviceCount)
    }

    @Test
    fun theBadgeNumbersThePass() {
        assertEquals("ID USER DEMO", memberId("user_demo"))
        assertEquals("ID 01HX 9ZQ4", memberId("user_01HX9ZQ4"))
        assertEquals("AB", memberId("a-b"))
    }
}
