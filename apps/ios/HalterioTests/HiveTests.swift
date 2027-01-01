import Foundation
import Testing
@testable import Halterio

/// The Hive on the phone (H5) on the demo's three bugs: Scout leads a crew
/// of five, one of which waits on an answer; Quill is alone and quiet; Lumen
/// was just made and is setting up. The rules are `crates/mobile-link`'s
/// `hiveRows` (tested in Rust); these check that the screens use them.
@MainActor
struct HiveTests {
    @Test func bugsLeaveTheSessionsListForTheHive() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.hiveRows.map(\.id) == ["hive-scout", "hive-quill", "hive-lumen"])
        let listed = workspace.sections(organization: .attention, hostFilter: nil, search: "").flatMap(\.threads).map(\.id)
        #expect(!listed.contains { $0.hasPrefix("hive-") || $0.hasPrefix("scout-") })
        #expect(listed.contains("fix-auth"))
        // The section follows the computer filter and the search.
        #expect(workspace.hiveSection(hostFilter: "air", search: "").isEmpty)
        #expect(workspace.hiveSection(hostFilter: nil, search: "quill").map(\.id) == ["hive-quill"])
    }

    @Test func searchKeepsTheLeadAndOnlyMatchingLiveHiveChildren() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        func find(_ query: String, on host: String? = nil) -> [HiveBugRow] {
            workspace.hiveSection(hostFilter: host, search: query)
        }
        let original = try #require(workspace.hiveRow("hive-scout"))
        let morning = try #require(find("CHECK morning").first)
        #expect(morning.id == original.id)
        #expect(morning.threads.map(\.id) == ["scout-morning"])
        #expect(morning.crew.isEmpty && morning.more == 0)
        #expect(find("flaky still-pond", on: "studio").first?.crew.map(\.id) == ["scout-checkout"])
        #expect(find("flaky", on: "air").isEmpty)
        #expect(find("scout").first?.crew.isEmpty == true)
        #expect(find("clock debounce").isEmpty) // A pending question isn't the session title.
        #expect(find("coupon").isEmpty) // A settled crew session belongs in Done.
        let hidden = try #require(find("benchmark view").first)
        #expect(hidden.crew.map(\.id) == ["scout-bench"])
        #expect(hidden.threads.isEmpty && hidden.more == 0)
        #expect(hidden.lineAttention == original.lineAttention)
        #expect(find("web-app").first?.crew.map(\.id) == original.crewIds)
        #expect(find("  \n").first == original)
        workspace.archive("scout-bench")
        #expect(find("benchmark").isEmpty)
    }

    @Test func searchUsesSharedTitlesForHiddenConversationsAndTheirCrew() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let scout = try #require(workspace.hive.firstIndex { $0.sessionId == "hive-scout" })
        let extra = ["fix-auth", "dark-mode", "docs-search"]
        workspace.hive[scout].threads += extra.enumerated().map { offset, id in
            HiveMemberThread(sessionId: id, createdAtMs: Hive.millis(.now) + Int64(offset))
        }
        // The fourth conversation is untitled. It started the fifth crew row.
        let conversation = try #require(workspace.index(of: "docs-search"))
        workspace.threads[conversation].rawTitle = ""
        let crew = try #require(workspace.index(of: "scout-bench"))
        workspace.threads[crew].parentID = "docs-search"
        workspace.threads[crew].rawTitle = ""
        workspace.threads[crew].preview = "Inspect\n  navigation"
        let summary = try #require(workspace.hiveRow("hive-scout"))
        #expect(summary.more == 2)
        let conversations = workspace.hiveSection(hostFilter: nil, search: "new conversation")
        #expect(conversations.first?.threads.map(\.title) == ["New conversation"])
        let matches = workspace.hiveSection(hostFilter: nil, search: "inspect navigation")
        #expect(matches.first?.crew.map(\.title) == ["Inspect navigation"])
        workspace.threads[crew].hostID = "air"
        #expect(workspace.hiveSection(hostFilter: "studio", search: "inspect").isEmpty)
        workspace.archive("docs-search")
        #expect(workspace.hiveSection(hostFilter: nil, search: "inspect").isEmpty)
    }

    @Test func aBugsLineCountsItsCrewAndItsFaceWearsTheirNeed() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let scout = try #require(workspace.hiveRow("hive-scout"))
        // The waiting crew session (which a digest line names) and the
        // digest's other two lines (one its other conversation's).
        #expect(scout.lineAttention == "3 need you")
        #expect(scout.lineQuiet == "3 running")
        #expect(scout.needs.map(\.crewId) == ["scout-checkout", nil, nil])
        #expect(scout.status == .awaitingInput)
        #expect(scout.crew.map(\.id) == ["scout-checkout", "scout-deps", "scout-a11y", "scout-readme"])
        #expect(scout.more == 1)
        // Named by the digest, it isn't listed twice.
        #expect(scout.needsYouIds.isEmpty)
        let quill = try #require(workspace.hiveRow("hive-quill"))
        #expect(quill.lineAttention == nil)
        // Paused, with two reports waiting (H11).
        #expect(quill.lineQuiet == "Paused · 2 waiting")
        #expect(quill.species == "moth")
        #expect(workspace.hiveRow("hive-lumen")?.lineQuiet == "Running")
    }

    @Test func aSettledBugIsWhereAnySettledSessionIs() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.archive("hive-quill")
        #expect(workspace.hiveRow("hive-quill") == nil)
        #expect(workspace.settled(hostFilter: nil, search: "").map(\.id).contains("hive-quill"))
        workspace.restore("hive-quill")
        #expect(workspace.hiveRow("hive-quill") != nil)
    }

    @Test func aNewBugSaysSettingUpUntilItSpeaks() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.hiveGreeting("hive-lumen") == .settingUp)
        #expect(workspace.hiveGreeting("hive-scout") == nil)
        #expect(workspace.hiveGreeting("fix-auth") == nil)
        workspace.transcripts["hive-lumen", default: []].append(.assistant(id: "a0", text: "Hi, I’m Lumen."))
        #expect(workspace.hiveGreeting("hive-lumen") == nil)
        // Live, the row's preview can say so before the transcript arrives.
        let kickoff = "[Halterio: the person just made you, Lumen, a lead in the Hive. Nobody typed this.]"
        #expect(Hive.greeting(entries: [], preview: kickoff, indicator: .working) == .settingUp)
        #expect(Hive.greeting(entries: [], preview: nil, indicator: .idle) == .untouched)
        #expect(Hive.greeting(entries: [], preview: "Hello", indicator: .idle) == nil)
    }

    @Test func theKickoffIsNotShownAsSomethingThePersonTyped() throws {
        let frame = try Wire.decode(WireTranscriptFrame.self, #"""
        {"reset":[
          {"id":"k","role":"user","status":"complete","parts":[{"kind":"text","id":"t","text":"[Halterio: the person just made you, Scout, a lead in the Hive. Nobody typed this.]\n\nSay hello."}]},
          {"id":"a","role":"assistant","status":"complete","parts":[{"kind":"text","id":"t","text":"Hi, I’m Scout."}]}
        ]}
        """#)
        var transcript = WireTranscript()
        #expect(transcript.apply(frame) == .applied)
        let rows = LiveMapping.transcript(transcript.entries)
        #expect(rows.count == 2)
        guard case .kickoff = rows.first else { Issue.record("the kickoff became \(rows.first.debugDescription)"); return }
        #expect(Hive.greeting(entries: rows, preview: nil, indicator: .idle) == nil)
        #expect(Hive.greeting(entries: Array(rows.prefix(1)), preview: nil, indicator: .working) == .settingUp)
    }

    @Test func theOverviewReadsTheBugsHome() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        await workspace.loadHiveHome("hive-scout")
        let home = try #require(workspace.hiveHomes["hive-scout"])
        #expect(home.files.map(\.title) == [
            "scout-readme", "Notes", "Crew rules", "Rules", "coupon-codes-scoutcou", "tax-scouttax", "release",
        ])
        let crew = try await workspace.hiveFile("hive-scout", name: "CREW.md")
        #expect(crew.title == "Crew rules")
        #expect(crew.content.contains("One pull request per fix"))
    }

    /// H6 and H13: what a bug is for, and its other conversation, which
    /// sits under it and leaves the Sessions list.
    @Test func aBugsPurposeAndConversationsAreOnItsRow() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let scout = try #require(workspace.hiveRow("hive-scout"))
        #expect(scout.purpose == "Keep web-app healthy: flaky tests, stale dependencies, accessibility.")
        #expect(scout.threadIds == ["scout-morning"])
        #expect(scout.threads.map(\.title) == ["Morning check"])
        let listed = workspace.sections(organization: .attention, hostFilter: nil, search: "").flatMap(\.threads).map(\.id)
        #expect(!listed.contains("scout-morning"))
        // Its line opens the conversation and keeps no buttons.
        let fromConversation = try #require(scout.needs.last)
        #expect(fromConversation.threadId == "scout-morning")
        #expect(fromConversation.choices.isEmpty)
        // Settle the bug and its conversation is a plain session again.
        workspace.archive("hive-scout")
        let after = workspace.sections(organization: .attention, hostFilter: nil, search: "").flatMap(\.threads).map(\.id)
        #expect(after.contains("scout-morning"))
    }

    /// H10: a line's answers are buttons; a tap sends the line and the
    /// answer once, and the choice stays while the line is there.
    @Test func anAnswerIsSentOnceAndRemembered() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let need = try #require(workspace.hiveRow("hive-scout")?.needs[1])
        #expect(need.text == "Move the date library to its next major version?")
        #expect(need.choices == ["Move it now", "After the release"])
        await workspace.answer("hive-scout", need: need, choice: "After the release")
        let answered = try #require(workspace.hiveAnswer("hive-scout", need: need))
        #expect(answered.choice == "After the release" && !answered.sending)
        // Scout is running: the answer waits in its queue as the person's message.
        let sent = "> Move the date library to its next major version?\n\nAfter the release"
        #expect(workspace.queued["hive-scout"] == [sent])
        // A second tap sends nothing more.
        await workspace.answer("hive-scout", need: need, choice: "Move it now")
        #expect(workspace.queued["hive-scout"] == [sent])
        // When the line leaves the row, so does the memory.
        workspace.hive[0].needs.remove(at: 1)
        workspace.hive[0].needsFrom.remove(at: 1)
        #expect(workspace.hiveAnswers["hive-scout"] == nil)
    }

    /// H10, the desktop's rule (mobile-link's `hivePruneAnswers`): once the
    /// lead has had its turn with the answer and lists the same line again,
    /// the buttons come back.
    @Test func aSentAnswerReopensWhenTheLeadAsksAgainAfterItsTurn() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let need = try #require(workspace.hiveRow("hive-scout")?.needs[1])
        await workspace.answer("hive-scout", need: need, choice: "After the release")
        // The demo names no queue row: as good as delivered.
        #expect(workspace.hiveAnswer("hive-scout", need: need)?.at == .delivered)
        // Scout rewrites its list during its turn: still sent.
        let asked = try #require(workspace.hive[0].needsAtMs)
        workspace.hive[0].needsAtMs = asked + 1000
        #expect(workspace.hiveAnswer("hive-scout", need: need) != nil)
        // Its turn ends with the same line listed again: the buttons come back.
        let scout = try #require(workspace.threads.firstIndex { $0.id == "hive-scout" })
        workspace.threads[scout].indicator = .idle
        #expect(workspace.hiveAnswer("hive-scout", need: need) == nil)
        // Answered again and not rewritten since: it stays sent while idle.
        await workspace.answer("hive-scout", need: need, choice: "Move it now")
        #expect(workspace.hiveAnswer("hive-scout", need: need)?.choice == "Move it now")
        // A line in other case and spacing is the same line.
        let shouted = HiveNeed(text: "MOVE the date library  to its next major version?", crewId: nil, choices: need.choices, threadId: nil)
        #expect(workspace.hiveAnswer("hive-scout", need: shouted)?.choice == "Move it now")
    }

    /// H11: Resume clears the pause once the computer says so.
    @Test func pauseAndResume() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.hiveRow("hive-quill")?.paused == true)
        await workspace.setHivePaused("hive-quill", paused: false)
        let quill = try #require(workspace.hiveRow("hive-quill"))
        #expect(!quill.paused)
        #expect(quill.lineQuiet == "The changelog for 0.7 is drafted in NOTES.md.")
        await workspace.setHivePaused("hive-scout", paused: true)
        #expect(workspace.hiveRow("hive-scout")?.lineQuiet == "Paused")
        #expect(workspace.hiveErrors.isEmpty)
        #expect(hivePausedLine(held: 2) == "Paused · 2 waiting")
    }

    /// H9: settled crew, newest first, with their reports' first lines.
    @Test func doneListsSettledCrewWithTheirReports() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let done = workspace.hiveDone("hive-scout")
        #expect(done.map(\.id) == ["scout-coupon", "scout-tax"])
        #expect(done[0].line == "Codes are case-insensitive now, with a test for each path.")
        #expect(done[0].pullRequestLabel == "#412")
        #expect(done[1].line == "Rounded half-even at the line, not the total.")
        #expect(done[1].pullRequestLabel == nil)
        #expect(workspace.hiveDone("hive-quill").isEmpty)
    }

    /// H8: the timers that message the bug, read from its computer; no
    /// switch without `admin`.
    @Test func theScheduleListsTheBugsTimers() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        await workspace.loadHiveSchedule("hive-scout")
        guard case let .loaded(schedule) = workspace.hiveSchedules["hive-scout"] else {
            Issue.record("not loaded: \(String(describing: workspace.hiveSchedules["hive-scout"]))")
            return
        }
        #expect(schedule.timers.map(\.name) == ["Morning check", "Friday dependency sweep"])
        #expect(schedule.timers[0].line == "Next tomorrow 09:00 · last: done")
        #expect(schedule.timers[1].line == "Off")
        #expect(schedule.waiting == ["Weekly accessibility pass"])
        #expect(!workspace.canSwitchTimers("hive-scout"))
        #expect(workspace.hiveScheduleLine("hive-scout") == nil)
        await workspace.loadHiveSchedule("hive-quill")
        #expect(workspace.hiveScheduleLine("hive-quill") == "No timers")
    }

    /// Where a bug lives, and a bug whose computer is away.
    @Test func anAwayBugSaysWhereItIsAndWhatWaits() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let scout = try #require(workspace.hiveRow("hive-scout"))
        #expect(workspace.hiveHostLine(scout) == "Lives on Studio · crew there too")
        #expect(workspace.hiveAway("hive-scout") == nil)
        DemoData.withAwayBug(workspace, now: .now)
        let nightly = try #require(workspace.hiveRow("hive-nightly"))
        let away = try #require(workspace.hiveAway("hive-nightly"))
        #expect(away.away == .offline && away.reach == .unreachable)
        #expect(workspace.hiveLine(nightly).quiet == "Build-box is offline · 1 report waits")
        #expect(workspace.hiveHostLine(nightly) == "Lives on build-box · offline · crew on Studio")
    }

    /// The home's cards: a playbook says so, and the notes say they were
    /// tidied (H14, H17); a playbook reads without its front matter.
    @Test func theHomesCardsSayWhatTheyAre() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        await workspace.loadHiveHome("hive-scout")
        let files = try #require(workspace.hiveHomes["hive-scout"]?.files)
        let now = Hive.millis(.now)
        let playbook = try #require(files.first { $0.kind == .playbook })
        #expect(hiveCardNote(file: playbook, nowMs: now, utcOffsetMinutes: Hive.utcOffsetMinutes) == "playbook · 2d")
        let notes = try #require(files.first { $0.name == "NOTES.md" })
        let tidied = try #require(hiveTidyLine(file: notes, nowMs: now, utcOffsetMinutes: Hive.utcOffsetMinutes))
        #expect(tidied.hasPrefix("Tidied ") && tidied.hasSuffix(" · 18 KB → 7 KB"))
        let body = try await workspace.hiveFile("hive-scout", name: "playbooks/release/SKILL.md")
        #expect(body.title == "release")
        #expect(body.content.hasPrefix("# Release"))
    }

    /// A bug's proposal (§7) and a hand-off (H16) in the transcript.
    @Test func aProposalAndAHandoffReadAsTheDesktopShowsThem() throws {
        let frame = try Wire.decode(WireTranscriptFrame.self, #"""
        {"reset":[
          {"id":"u","role":"user","status":"complete","parts":[{"kind":"text","id":"t","text":"[Handed to you by the person from Halterio chat “Fix login” (0123abcd). Read that session with the Halterio `read_chat` tool, chat 0123abcd-ef, if you need more.]\n\nLook at the flaky test"}]},
          {"id":"s","role":"system","status":"complete","parts":[{"kind":"hiveProposal","id":"hp","name":"Docs keeper","purpose":"Keep the docs current","species":"moth","spaceIds":["web-app","nowhere"],"githubRepos":["acme/site"]}]}
        ]}
        """#)
        var transcript = WireTranscript()
        #expect(transcript.apply(frame) == .applied)
        let rows = LiveMapping.transcript(transcript.entries)
        #expect(rows.count == 2)
        guard case let .user(_, text) = rows.first else { Issue.record("no user row"); return }
        #expect(text == "From Fix login\n\nLook at the flaky test")
        guard case let .hiveProposal(_, proposal) = rows.last else { Issue.record("no proposal"); return }
        #expect(proposal.name == "Docs keeper" && proposal.species == "moth")
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.hiveProposalPlaces(proposal) == "Works in web-app, a project on another computer and acme/site")
        #expect(hiveProposalTitle(proposer: workspace.hiveProposer("hive-scout")) == "Scout proposes a new bug")
        #expect(hiveProposalTitle(proposer: workspace.hiveProposer("scout-morning")) == "Scout proposes a new bug")
    }

    /// Pause and Resume go to the computer that keeps the account's row (one
    /// that relays the bug's session), not to the bug's own host, which
    /// would write only its own copy (docs/design/hive.md §2). The rule is
    /// mobile-link's `hive_row_holder`, shared with Android.
    @Test func aRowSwitchGoesToTheComputerThatKeepsTheAccountsRow() {
        // A Cloud computer the phone reaches itself, and the Mac that relays it.
        #expect(hiveRowHolder(holders: [
            HiveHolder(host: "cloud-1", chatDevice: "cloud-1", online: true),
            HiveHolder(host: "studio", chatDevice: "cloud-1", online: true),
        ]) == "studio")
        // A reachable relay before one that is offline.
        #expect(hiveRowHolder(holders: [
            HiveHolder(host: "air", chatDevice: "cloud-1", online: false),
            HiveHolder(host: "cloud-1", chatDevice: "cloud-1", online: true),
            HiveHolder(host: "studio", chatDevice: "cloud-1", online: true),
        ]) == "studio")
        // Only the host lists it (a Direct Link computer outside the account).
        #expect(hiveRowHolder(holders: [HiveHolder(host: "box", chatDevice: "box", online: true)]) == "box")
        // A chat without its device (an older host) isn't taken for a relay.
        #expect(hiveRowHolder(holders: [
            HiveHolder(host: "old", chatDevice: "", online: true),
            HiveHolder(host: "box", chatDevice: "box", online: true),
        ]) == "box")
        #expect(hiveRowHolder(holders: []) == nil)
    }

    /// A Hive action that fails because the link is down says so in the
    /// Hive's words, not the pull request screen's.
    @Test func aFailedActionOnAnAwayComputerNamesIt() {
        #expect(hiveActionError(action: "pause the bug", raw: Workspace.hiveRaw(WorkspaceError.offline("Build-box")))
            == "Couldn’t pause the bug. Build-box is offline.")
        #expect(hiveActionError(action: "send your answer", raw: Workspace.hiveRaw(WorkspaceError.notFound))
            == "Couldn’t send your answer. This phone doesn’t reach the bug’s computer right now.")
    }

    @Test func everySpeciesHasAFace() {
        for species in hiveSpecies() {
            let face = Hive.face(species)
            #expect(face.dots.count == 81)
            #expect(face.dark != face.light)
        }
        #expect(Hive.face("cicada").species == "ant")
    }
}
