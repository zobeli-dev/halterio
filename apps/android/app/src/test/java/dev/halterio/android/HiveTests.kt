package dev.halterio.android

import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.WireTranscript
import dev.halterio.android.link.WireTranscriptFrame
import dev.halterio.android.link.ffi.ChatStatus
import dev.halterio.android.link.ffi.HiveAway
import dev.halterio.android.link.ffi.HiveFileKind
import dev.halterio.android.link.ffi.HiveHolder
import dev.halterio.android.link.ffi.HiveMemberThread
import dev.halterio.android.link.ffi.HiveReach
import dev.halterio.android.link.ffi.hiveActionError
import dev.halterio.android.link.ffi.hiveCardNote
import dev.halterio.android.link.ffi.hivePausedLine
import dev.halterio.android.link.ffi.hiveProposalTitle
import dev.halterio.android.link.ffi.hiveRowHolder
import dev.halterio.android.link.ffi.hiveSpecies
import dev.halterio.android.link.ffi.hiveTidyLine
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoData
import dev.halterio.android.model.Hive
import dev.halterio.android.model.HiveGreeting
import dev.halterio.android.model.HiveScheduleState
import dev.halterio.android.model.Organization
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.WorkspaceException
import dev.halterio.android.model.answer
import dev.halterio.android.model.canSwitchTimers
import dev.halterio.android.model.hiveAnswer
import dev.halterio.android.model.hiveAway
import dev.halterio.android.model.hiveDone
import dev.halterio.android.model.hiveHostLine
import dev.halterio.android.model.hiveLine
import dev.halterio.android.model.hiveProposalPlaces
import dev.halterio.android.model.hiveProposer
import dev.halterio.android.model.hiveRaw
import dev.halterio.android.model.hiveScheduleLine
import dev.halterio.android.model.loadHiveSchedule
import dev.halterio.android.model.sending
import dev.halterio.android.model.setHivePaused
import dev.halterio.android.link.ffi.HiveAnswerState
import dev.halterio.android.link.ffi.HiveNeed
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.time.Instant

private fun demoResource(name: String): String? = File("../../ios/Halterio/Resources/Demo/$name").takeIf(File::exists)?.readText()

/**
 * The Hive on the phone (H5–H17) on the demo's bugs: Scout leads a crew of
 * five, one of which waits on an answer, with two settled, one other
 * conversation and timers; Quill is alone and paused; Lumen was just made and
 * is setting up. The rules are mobile-link's (tested in Rust), loaded from a
 * host build; these check that the screens use them, as the iOS `HiveTests`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class HiveTests {
    private val dispatcher = StandardTestDispatcher()
    private fun demo(): Workspace = DemoBackend.makeWorkspace(speed = 0.0, resource = ::demoResource, scope = CoroutineScope(dispatcher))

    @Test fun bugsLeaveTheSessionsListForTheHive() {
        val workspace = demo()
        assertEquals(listOf("hive-scout", "hive-quill", "hive-lumen"), workspace.hiveRows.map { it.id })
        val listed = workspace.sections(Organization.Attention, null, "").flatMap { it.threads }.map { it.id }
        assertFalse(listed.any { it.startsWith("hive-") || it.startsWith("scout-") })
        assertTrue("fix-auth" in listed)
        // The section follows the computer filter and the search.
        assertTrue(workspace.hiveSection("air", "").isEmpty())
        assertEquals(listOf("hive-quill"), workspace.hiveSection(null, "quill").map { it.id })
    }

    @Test fun searchKeepsTheLeadAndOnlyMatchingLiveHiveChildren() {
        val workspace = demo()
        fun find(query: String, host: String? = null) = workspace.hiveSection(host, query)
        val original = workspace.hiveRow("hive-scout")!!
        val morning = find("CHECK morning").single()
        assertEquals(original.id, morning.id)
        assertEquals(listOf("scout-morning"), morning.threads.map { it.id })
        assertTrue(morning.crew.isEmpty() && morning.more == 0u)
        assertEquals(listOf("scout-checkout"), find("flaky still-pond", "studio").single().crew.map { it.id })
        assertTrue(find("flaky", "air").isEmpty())
        assertTrue(find("scout").single().crew.isEmpty())
        assertTrue(find("clock debounce").isEmpty()) // A pending question isn't the session title.
        assertTrue(find("coupon").isEmpty()) // A settled crew session belongs in Done.
        val hidden = find("benchmark view").single()
        assertEquals(listOf("scout-bench"), hidden.crew.map { it.id })
        assertTrue(hidden.threads.isEmpty() && hidden.more == 0u)
        assertEquals(original.lineAttention, hidden.lineAttention)
        assertEquals(original.crewIds, find("web-app").single().crew.map { it.id })
        assertEquals(original, find("  \n").first())
        workspace.archive("scout-bench")
        assertTrue(find("benchmark").isEmpty())
    }

    @Test fun searchUsesSharedTitlesForHiddenConversationsAndTheirCrew() {
        val workspace = demo()
        val extra = listOf("fix-auth", "dark-mode", "docs-search").mapIndexed { offset, id ->
            HiveMemberThread(id, System.currentTimeMillis() + offset)
        }
        workspace.hive = workspace.hive.map { if (it.sessionId == "hive-scout") it.copy(threads = it.threads + extra) else it }
        // The fourth conversation is untitled. It started the fifth crew row.
        workspace.threads = workspace.threads.map {
            when (it.id) {
                "docs-search" -> it.copy(title = "")
                "scout-bench" -> it.copy(parentId = "docs-search", title = "", preview = "Inspect\n  navigation")
                else -> it
            }
        }
        assertEquals(2u, workspace.hiveRow("hive-scout")!!.more)
        val conversations = workspace.hiveSection(null, "new conversation")
        assertEquals(listOf("New conversation"), conversations.single().threads.map { it.title })
        val matches = workspace.hiveSection(null, "inspect navigation")
        assertEquals(listOf("Inspect navigation"), matches.single().crew.map { it.title })
        workspace.threads = workspace.threads.map { if (it.id == "scout-bench") it.copy(hostId = "air") else it }
        assertTrue(workspace.hiveSection("studio", "inspect").isEmpty())
        workspace.archive("docs-search")
        assertTrue(workspace.hiveSection(null, "inspect").isEmpty())
    }

    @Test fun aBugsLineCountsItsCrewAndItsFaceWearsTheirNeed() {
        val workspace = demo()
        val scout = workspace.hiveRow("hive-scout")!!
        // The waiting crew session (which a digest line names) and the digest's other two lines (one its other conversation's).
        assertEquals("3 need you", scout.lineAttention)
        assertEquals("3 running", scout.lineQuiet)
        assertEquals(ChatStatus.AWAITING_INPUT, scout.status)
        assertEquals(listOf("scout-checkout", "scout-deps", "scout-a11y", "scout-readme"), scout.crew.map { it.id })
        assertEquals(1u, scout.more)
        assertEquals(listOf("scout-checkout", null, null), scout.needs.map { it.crewId })
        // Named by the digest, it isn't listed twice.
        assertTrue(scout.needsYouIds.isEmpty())
        val quill = workspace.hiveRow("hive-quill")!!
        assertNull(quill.lineAttention)
        // Paused, with two reports waiting (H11).
        assertEquals("Paused · 2 waiting", quill.lineQuiet)
        assertEquals("moth", quill.species)
        assertEquals("Running", workspace.hiveRow("hive-lumen")?.lineQuiet)
    }

    @Test fun aSettledBugIsWhereAnySettledSessionIs() {
        val workspace = demo()
        workspace.archive("hive-quill")
        assertNull(workspace.hiveRow("hive-quill"))
        assertTrue(workspace.settled(null, "").any { it.id == "hive-quill" })
        workspace.restore("hive-quill")
        assertNotNull(workspace.hiveRow("hive-quill"))
    }

    @Test fun aNewBugSaysSettingUpUntilItSpeaks() {
        val workspace = demo()
        assertEquals(HiveGreeting.SettingUp, workspace.hiveGreeting("hive-lumen"))
        assertNull(workspace.hiveGreeting("hive-scout"))
        assertNull(workspace.hiveGreeting("fix-auth"))
        workspace.append(TranscriptEntry.Assistant("a0", "Hi, I’m Lumen."), "hive-lumen")
        assertNull(workspace.hiveGreeting("hive-lumen"))
        // Live, the row's preview can say so before the transcript arrives.
        val kickoff = "[Halterio: the person just made you, Lumen, a lead in the Hive. Nobody typed this.]"
        assertEquals(HiveGreeting.SettingUp, Hive.greeting(emptyList(), kickoff, ChatIndicator.Working))
        assertEquals(HiveGreeting.Untouched, Hive.greeting(emptyList(), null, ChatIndicator.Idle))
        assertNull(Hive.greeting(emptyList(), "Hello", ChatIndicator.Idle))
    }

    @Test fun theKickoffIsNotShownAsSomethingThePersonTyped() {
        val frame = WireTranscriptFrame.decode(
            parseJson(
                """
                {"reset":[
                  {"id":"k","role":"user","status":"complete","parts":[{"kind":"text","id":"t","text":"[Halterio: the person just made you, Scout, a lead in the Hive. Nobody typed this.]\n\nSay hello."}]},
                  {"id":"a","role":"assistant","status":"complete","parts":[{"kind":"text","id":"t","text":"Hi, I’m Scout."}]}
                ]}
                """,
            ) as JsonObject,
        )
        val transcript = WireTranscript()
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame))
        val rows = LiveMapping.transcript(transcript.entries)
        assertEquals(2, rows.size)
        assertTrue(rows.first() is TranscriptEntry.Kickoff)
        assertNull(Hive.greeting(rows, null, ChatIndicator.Idle))
        assertEquals(HiveGreeting.SettingUp, Hive.greeting(rows.take(1), null, ChatIndicator.Working))
    }

    @Test fun theOverviewReadsTheBugsHome() = runBlocking {
        val workspace = demo()
        workspace.loadHiveHome("hive-scout")
        val home = workspace.hiveHomes.getValue("hive-scout")
        assertEquals(
            listOf("scout-readme", "Notes", "Crew rules", "Rules", "coupon-codes-scoutcou", "tax-scouttax", "release"),
            home.files.map { it.title },
        )
        val crew = workspace.hiveFile("hive-scout", "CREW.md")
        assertEquals("Crew rules", crew.title)
        assertTrue(crew.content.contains("One pull request per fix"))
    }

    /** H6 and H13: what a bug is for, and its other conversation, which sits under it and leaves the Sessions list. */
    @Test fun aBugsPurposeAndConversationsAreOnItsRow() {
        val workspace = demo()
        val scout = workspace.hiveRow("hive-scout")!!
        assertEquals("Keep web-app healthy: flaky tests, stale dependencies, accessibility.", scout.purpose)
        assertEquals(listOf("scout-morning"), scout.threadIds)
        assertEquals(listOf("Morning check"), scout.threads.map { it.title })
        val listed = workspace.sections(Organization.Attention, null, "").flatMap { it.threads }.map { it.id }
        assertFalse("scout-morning" in listed)
        // Its line opens the conversation and keeps no buttons.
        val fromConversation = scout.needs.last()
        assertEquals("scout-morning", fromConversation.threadId)
        assertTrue(fromConversation.choices.isEmpty())
        // Settle the bug and its conversation is a plain session again.
        workspace.archive("hive-scout")
        val after = workspace.sections(Organization.Attention, null, "").flatMap { it.threads }.map { it.id }
        assertTrue("scout-morning" in after)
    }

    /** H10: a line's answers are buttons; a tap sends the line and the answer once, and the choice stays while the line is there. */
    @Test fun anAnswerIsSentOnceAndRemembered() = runBlocking {
        val workspace = demo()
        val need = workspace.hiveRow("hive-scout")!!.needs[1]
        assertEquals("Move the date library to its next major version?", need.text)
        assertEquals(listOf("Move it now", "After the release"), need.choices)
        workspace.answer("hive-scout", need, "After the release")
        val answered = workspace.hiveAnswer("hive-scout", need)!!
        assertEquals("After the release", answered.choice)
        assertFalse(answered.sending)
        // Scout is running: the answer waits in its queue as the person's message.
        val sent = "> Move the date library to its next major version?\n\nAfter the release"
        assertEquals(listOf(sent), workspace.queued["hive-scout"])
        // A second tap sends nothing more.
        workspace.answer("hive-scout", need, "Move it now")
        assertEquals(listOf(sent), workspace.queued["hive-scout"])
        // When the line leaves the row, so does the memory.
        workspace.hive = workspace.hive.mapIndexed { index, bug ->
            if (index != 0) bug else bug.copy(needs = bug.needs.filterIndexed { i, _ -> i != 1 }, needsFrom = bug.needsFrom.filterIndexed { i, _ -> i != 1 })
        }
        assertNull(workspace.hiveAnswers["hive-scout"])
    }

    /** H10, the desktop's rule (mobile-link's `hivePruneAnswers`): once the lead has had its turn with the answer and lists the same line again, the buttons come back. */
    @Test fun aSentAnswerReopensWhenTheLeadAsksAgainAfterItsTurn() = runBlocking {
        val workspace = demo()
        val need = workspace.hiveRow("hive-scout")!!.needs[1]
        workspace.answer("hive-scout", need, "After the release")
        // The demo names no queue row: as good as delivered.
        assertEquals(HiveAnswerState.DELIVERED, workspace.hiveAnswer("hive-scout", need)?.at)
        // Scout rewrites its list during its turn: still sent.
        val asked = workspace.hive[0].needsAtMs!!
        workspace.hive = workspace.hive.mapIndexed { index, bug -> if (index == 0) bug.copy(needsAtMs = asked + 1000) else bug }
        assertNotNull(workspace.hiveAnswer("hive-scout", need))
        // Its turn ends with the same line listed again: the buttons come back.
        workspace.update("hive-scout") { it.copy(indicator = ChatIndicator.Idle) }
        assertNull(workspace.hiveAnswer("hive-scout", need))
        // Answered again and not rewritten since: it stays sent while idle.
        workspace.answer("hive-scout", need, "Move it now")
        assertEquals("Move it now", workspace.hiveAnswer("hive-scout", need)?.choice)
        // A line in other case and spacing is the same line.
        val shouted = HiveNeed("MOVE the date library  to its next major version?", null, need.choices, null)
        assertEquals("Move it now", workspace.hiveAnswer("hive-scout", shouted)?.choice)
    }

    /** An answer cut off before its computer replied isn't kept as sent: the buttons come back for another tap. */
    @Test fun aCancelledAnswerBringsTheButtonsBack() = runBlocking {
        val workspace = DemoBackend.makeWorkspace(speed = 1.0, resource = ::demoResource, scope = CoroutineScope(dispatcher))
        val need = workspace.hiveRow("hive-scout")!!.needs[1]
        val send = launch { workspace.answer("hive-scout", need, "After the release") }
        delay(50)
        assertTrue(workspace.hiveAnswer("hive-scout", need)!!.sending)
        send.cancelAndJoin()
        assertNull(workspace.hiveAnswer("hive-scout", need))
        assertNull(workspace.queued["hive-scout"])
    }

    /** H11: Resume clears the pause once the computer says so. */
    @Test fun pauseAndResume() = runBlocking {
        val workspace = demo()
        assertEquals(true, workspace.hiveRow("hive-quill")?.paused)
        workspace.setHivePaused("hive-quill", false)
        val quill = workspace.hiveRow("hive-quill")!!
        assertFalse(quill.paused)
        assertEquals("The changelog for 0.7 is drafted in NOTES.md.", quill.lineQuiet)
        workspace.setHivePaused("hive-scout", true)
        assertEquals("Paused", workspace.hiveRow("hive-scout")?.lineQuiet)
        assertTrue(workspace.hiveErrors.isEmpty())
        assertTrue(workspace.hivePausing.isEmpty())
        assertEquals("Paused · 2 waiting", hivePausedLine(2u))
    }

    /** H9: settled crew, newest first, with their reports' first lines. */
    @Test fun doneListsSettledCrewWithTheirReports() {
        val workspace = demo()
        val done = workspace.hiveDone("hive-scout")
        assertEquals(listOf("scout-coupon", "scout-tax"), done.map { it.id })
        assertEquals("Codes are case-insensitive now, with a test for each path.", done[0].line)
        assertEquals("#412", done[0].pullRequestLabel)
        assertEquals("Rounded half-even at the line, not the total.", done[1].line)
        assertNull(done[1].pullRequestLabel)
        assertTrue(workspace.hiveDone("hive-quill").isEmpty())
    }

    /** H8: the timers that message the bug, read from its computer; no switch without `admin`. */
    @Test fun theScheduleListsTheBugsTimers() = runBlocking {
        val workspace = demo()
        workspace.loadHiveSchedule("hive-scout")
        val state = workspace.hiveSchedules["hive-scout"]
        assertTrue("not loaded: $state", state is HiveScheduleState.Loaded)
        val schedule = (state as HiveScheduleState.Loaded).schedule
        assertEquals(listOf("Morning check", "Friday dependency sweep"), schedule.timers.map { it.name })
        assertEquals("Next tomorrow 09:00 · last: done", schedule.timers[0].line)
        assertEquals("Off", schedule.timers[1].line)
        assertEquals(listOf("Weekly accessibility pass"), schedule.waiting)
        assertFalse(workspace.canSwitchTimers("hive-scout"))
        assertNull(workspace.hiveScheduleLine("hive-scout"))
        workspace.loadHiveSchedule("hive-quill")
        assertEquals("No timers", workspace.hiveScheduleLine("hive-quill"))
    }

    /** Where a bug lives, and a bug whose computer is away. */
    @Test fun anAwayBugSaysWhereItIsAndWhatWaits() {
        val workspace = demo()
        val scout = workspace.hiveRow("hive-scout")!!
        assertEquals("Lives on Studio · crew there too", workspace.hiveHostLine(scout))
        assertNull(workspace.hiveAway("hive-scout"))
        DemoData.withAwayBug(workspace, Instant.now())
        val nightly = workspace.hiveRow("hive-nightly")!!
        val away = workspace.hiveAway("hive-nightly")!!
        assertEquals(HiveAway.OFFLINE, away.away)
        assertEquals(HiveReach.UNREACHABLE, away.reach)
        assertEquals("Build-box is offline · 1 report waits", workspace.hiveLine(nightly).quiet)
        assertEquals("Lives on build-box · offline · crew on Studio", workspace.hiveHostLine(nightly))
    }

    /** The home's cards: a playbook says so, and the notes say they were tidied (H14, H17); a playbook reads without its front matter. */
    @Test fun theHomesCardsSayWhatTheyAre() = runBlocking {
        val workspace = demo()
        workspace.loadHiveHome("hive-scout")
        val files = workspace.hiveHomes.getValue("hive-scout").files
        val now = Instant.now().toEpochMilli()
        val playbook = files.first { it.kind == HiveFileKind.PLAYBOOK }
        assertEquals("playbook · 2d", hiveCardNote(playbook, now, Hive.utcOffsetMinutes))
        val notes = files.first { it.name == "NOTES.md" }
        val tidied = hiveTidyLine(notes, now, Hive.utcOffsetMinutes)!!
        assertTrue(tidied, tidied.startsWith("Tidied ") && tidied.endsWith(" · 18 KB → 7 KB"))
        val body = workspace.hiveFile("hive-scout", "playbooks/release/SKILL.md")
        assertEquals("release", body.title)
        assertTrue(body.content, body.content.startsWith("# Release"))
    }

    /** A bug's proposal (§7) and a hand-off (H16) in the transcript. */
    @Test fun aProposalAndAHandoffReadAsTheDesktopShowsThem() {
        val frame = WireTranscriptFrame.decode(
            parseJson(
                """
                {"reset":[
                  {"id":"u","role":"user","status":"complete","parts":[{"kind":"text","id":"t","text":"[Handed to you by the person from Halterio chat “Fix login” (0123abcd). Read that session with the Halterio `read_chat` tool, chat 0123abcd-ef, if you need more.]\n\nLook at the flaky test"}]},
                  {"id":"s","role":"system","status":"complete","parts":[{"kind":"hiveProposal","id":"hp","name":"Docs keeper","purpose":"Keep the docs current","species":"moth","spaceIds":["web-app","nowhere"],"githubRepos":["acme/site"]}]}
                ]}
                """,
            ) as JsonObject,
        )
        val transcript = WireTranscript()
        assertEquals(WireTranscript.Outcome.Applied, transcript.apply(frame))
        val rows = LiveMapping.transcript(transcript.entries)
        assertEquals(2, rows.size)
        assertEquals("From Fix login\n\nLook at the flaky test", (rows.first() as TranscriptEntry.User).text)
        val proposal = (rows.last() as TranscriptEntry.HiveProposal).proposal
        assertEquals("Docs keeper", proposal.name)
        assertEquals("moth", proposal.species)
        val workspace = demo()
        assertEquals("Works in web-app, a project on another computer and acme/site", workspace.hiveProposalPlaces(proposal))
        assertEquals("Scout proposes a new bug", hiveProposalTitle(workspace.hiveProposer("hive-scout")))
        assertEquals("Scout proposes a new bug", hiveProposalTitle(workspace.hiveProposer("scout-morning")))
    }

    /**
     * Pause and Resume go to the computer that keeps the account's row (one
     * that relays the bug's session), not to the bug's own host, which would
     * write only its own copy (docs/design/hive.md §2). The rule is
     * mobile-link's, shared with iOS.
     */
    @Test fun aRowSwitchGoesToTheComputerThatKeepsTheAccountsRow() {
        // A Cloud computer the phone reaches itself, and the Mac that relays it.
        assertEquals(
            "studio",
            hiveRowHolder(listOf(HiveHolder("cloud-1", "cloud-1", true), HiveHolder("studio", "cloud-1", true))),
        )
        // A reachable relay before one that is offline.
        assertEquals(
            "studio",
            hiveRowHolder(
                listOf(HiveHolder("air", "cloud-1", false), HiveHolder("cloud-1", "cloud-1", true), HiveHolder("studio", "cloud-1", true)),
            ),
        )
        // Only the host lists it (a Direct Link computer outside the account).
        assertEquals("box", hiveRowHolder(listOf(HiveHolder("box", "box", true))))
        // A chat without its device (an older host) isn't taken for a relay.
        assertEquals("box", hiveRowHolder(listOf(HiveHolder("old", "", true), HiveHolder("box", "box", true))))
        assertNull(hiveRowHolder(emptyList()))
    }

    /** A Hive action that fails because the link is down says so in the Hive's words, not the pull request screen's. */
    @Test fun aFailedActionOnAnAwayComputerNamesIt() {
        assertEquals(
            "Couldn’t pause the bug. Build-box is offline.",
            hiveActionError("pause the bug", hiveRaw(WorkspaceException.offline("Build-box"))),
        )
        assertEquals(
            "Couldn’t send your answer. This phone doesn’t reach the bug’s computer right now.",
            hiveActionError("send your answer", hiveRaw(WorkspaceException.notFound)),
        )
    }

    @Test fun everySpeciesHasAFace() {
        for (species in hiveSpecies()) {
            val face = Hive.face(species)
            assertEquals(81, face.dots.size)
            assertNotEquals(face.dark, face.light)
        }
        assertEquals("ant", Hive.face("cicada").species)
    }
}
