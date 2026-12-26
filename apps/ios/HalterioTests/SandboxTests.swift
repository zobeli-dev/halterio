import Foundation
import Testing
@testable import Halterio

/// Cloud sandboxes on the phone (docs/design/cloud-sandboxes.md §10). The rules
/// are mobile-link's, tested there in full with the web app's cases; these
/// check the app reads them the same way: the record, the words, the run
/// matching, the grouping, the output buffer and the demo's actions.
@MainActor
struct SandboxTests {
    private func signedIn(_ scenario: DemoSandbox.Scenario = .running) -> Workspace {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        DemoSandbox.apply(scenario, to: workspace, now: .now)
        return workspace
    }

    @Test func theRecordComesFromTheSidebarPreferences() throws {
        let json = """
        {"hive": [], "cloudSandboxes": [{"sessionId": "s1", "sandboxId": "sb-1", "hostDeviceId": "h", "state": "running",
         "cores": 4, "memoryGb": 8, "rate": 1, "run": {"id": "r-1", "command": "cargo test", "startedAt": 1},
         "runs": [{"id": "r-1", "command": "cargo test", "startedAt": 1}], "liveRuns": 0, "seconds": 1561,
         "heldPatch": {"runId": "r-0", "files": [{"path": "notes.txt", "change": "modified"}], "at": 5}, "updatedAt": 9}]}
        """
        let records = sandboxRecords(preferencesJson: json)
        let record = try #require(records.first)
        #expect(record.sessionId == "s1")
        #expect(record.state == .running)
        #expect(record.heldPatch?.files.map(\.path) == ["notes.txt"])
        #expect(sandboxRecords(preferencesJson: "{\"hive\": []}").isEmpty)
    }

    @Test func statesReadAsTheWebAppReadsThem() {
        let labels: [(SandboxState, String)] = [
            (.creating, "Creating sandbox…"), (.starting, "Starting sandbox…"), (.syncing, "Syncing files…"),
            (.running, "Running"), (.idle, "Ready"), (.stopping, "Stopping sandbox…"), (.stopped, "Stopped"),
            (.error, "Couldn’t run"), (.deleted, "Deleted"), (.unknown, "Sandbox"),
        ]
        for (state, label) in labels { #expect(sandboxStateLabel(state: state) == label) }
        #expect(sandboxAwakeText(seconds: 5400) == "Awake 1 h 30 min in total")
        #expect(sandboxAwakeText(seconds: 0) == nil)
        #expect(sandboxSizeText(cores: 8, memoryGb: 16) == "8 cores, 16 GB")
        #expect(sandboxDurationText(ms: 4 * 60_000 + 5_000) == "4 min")
        #expect(sandboxDurationText(ms: 65 * 60_000) == "1 h 5 min")
    }

    @Test func theDockLineSaysEachState() throws {
        let workspace = signedIn()
        let record = try #require(workspace.sandboxRecord("cloud-billing"))
        let running = sandboxLine(record: record)
        #expect(running.lead == "Sandbox")
        #expect(running.command == "cargo test --workspace --all-features")
        #expect(running.stopRunId == "r-7c1e")
        #expect(running.busy)
        let leads: [(DemoSandbox.Scenario, String)] = [
            (.creating, "Creating sandbox…"), (.starting, "Starting sandbox…"), (.syncing, "Syncing files…"),
            (.ready, "Sandbox ready"), (.stopped, "Sandbox stopped"), (.error, "Sandbox · couldn’t run"),
        ]
        for (scenario, lead) in leads {
            let line = sandboxLine(record: try #require(signedIn(scenario).sandboxRecord("cloud-billing")))
            #expect(line.lead == lead)
        }
        let held = sandboxLine(record: try #require(signedIn(.held).sandboxRecord("cloud-billing")))
        #expect(held.held == "3 changed files weren’t applied")
    }

    @Test func transcriptLinesMatchTheirRuns() {
        let workspace = signedIn()
        let matches = workspace.sandboxMatches("cloud-billing")
        #expect(matches["a-sbx/p1"]?.id == "r-3e7a")
        #expect(matches["a-sbx/p2"]?.id == "r-4f8b")
        #expect(matches["a-sbx/p7"]?.id == "r-7c1e")
        // A call that failed before it ran has no run: "Couldn’t run in a sandbox".
        #expect(matches["a-sbx/p8"] == nil)
        #expect(sandboxRunOutcome(run: matches["a-sbx/p1"]!).label == "Timed out")
        #expect(sandboxRunOutcome(run: matches["a-sbx/p2"]!).label == "Exit 101")
        #expect(sandboxRunOutcome(run: matches["a-sbx/p7"]!).kind == .running)
    }

    @Test func aSandboxToolReadsAsWhatItDid() throws {
        let part = try JSONDecoder().decode(WirePart.self, from: Data("""
        {"kind": "tool", "id": "p1", "isError": false, "resolved": true,
         "call": {"kind": "mcp", "server": "halterio", "tool": "sandbox_expose", "input": {"port": 3000}}}
        """.utf8))
        let line = try #require(LiveMapping.toolLine(part))
        #expect(line.verb == .sandbox)
        #expect(ToolRail.summary([line]) == "Sandbox · expose port 3000")
        let run = try JSONDecoder().decode(WirePart.self, from: Data("""
        {"kind": "tool", "id": "p2", "isError": true, "call": {"kind": "mcp", "server": "halterio", "tool": "sandbox_run",
         "input": {"command": "cargo test", "needs": {"cores": 8}}}}
        """.utf8))
        let runLine = try #require(LiveMapping.toolLine(run))
        #expect(runLine.sandbox?.tool == .run)
        #expect(runLine.sandbox?.command == "cargo test")
        #expect(runLine.sandbox?.failed == true)
        // Each sandbox_run stands alone between the folded steps.
        let other = ToolLine(id: "x", verb: .read, subject: "a.rs", detail: nil)
        #expect(ToolSteps.groups([other, runLine, other, other]).count == 3)
    }

    @Test func computersGroupAgentsAndSandboxesWithOrphansLast() {
        let workspace = signedIn(.busy)
        let picture = workspace.cloudSandboxPicture(now: .now)
        #expect(picture.summary == "8 sandboxes running")
        let cloud = picture.computers.first { $0.deviceId == "cloud-1" }
        #expect(cloud?.agents.count == 12)
        #expect(cloud?.agents.filter { $0.sandbox != nil }.count == 8)
        #expect(cloud?.summary == "9 agents working · 8 sandboxes")
        // The asleep computer's session and the edge's own orphan.
        #expect(picture.others.map(\.title).contains("Fix the CI cache"))
        #expect(picture.others.map(\.title).contains("Find the flaky checkout test"))
    }

    @Test func signedOutThereIsNoAccountList() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.sandbox.account == nil)
        #expect(workspace.cloudSandboxPicture(now: .now).summary == nil)
    }

    @Test func theOutputKeepsABoundedWindow() {
        let buffer = SandboxOutputBuffer()
        buffer.append(offset: 0, "\u{1b}[32mok\u{1b}[0m line 1\npartial")
        #expect(buffer.lines == ["ok line 1"])
        #expect(buffer.tail == "partial")
        // A repeat of what is held is skipped; the rest is taken.
        buffer.append(offset: 0, "\u{1b}[32mok\u{1b}[0m line 1\npartial end\n")
        #expect(buffer.lines == ["ok line 1", "partial end"])
        #expect(buffer.tail.isEmpty)
        // Earlier output joins at the front.
        let tail = SandboxOutputBuffer(offset: 9)
        tail.append(offset: 9, "rest\nnext\n")
        tail.prepend(offset: 0, "first\nsec")
        #expect(tail.lines == ["first", "secrest", "next"])
        #expect(!tail.hasEarlier)
        // A long log stays light.
        let long = SandboxOutputBuffer()
        let chunk = String(repeating: "x\n", count: 30_000)
        long.append(offset: 0, chunk)
        #expect(long.lines.count == SandboxOutputBuffer.maxLines)
        #expect(long.dropped == 10_000)
        #expect(long.start == 20_000)
    }

    @Test func stoppingAndDeletingGoThroughTheHostOrTheEdge() async {
        let workspace = signedIn()
        await workspace.stopSandbox("cloud-billing")
        #expect(workspace.sandbox.records["cloud-billing"]?.state == .stopped)
        #expect(workspace.sandbox.errors["cloud-billing"] == nil)
        // The asleep computer's sandbox: through the edge.
        await workspace.deleteSandbox("cloud-flaky")
        #expect(workspace.sandbox.account?.sandboxes.contains { $0.id == "sb-91aa07d4" } == false)
        // Its record stays a day, saying it was deleted, with no links.
        #expect(workspace.sandbox.records["cloud-flaky"]?.state == .deleted)
        #expect(workspace.sandbox.records["cloud-flaky"]?.ports.isEmpty == true)
    }

    @Test func aDeletedSandboxIsQuietAndKeepsItsRuns() throws {
        let workspace = signedIn(.deleted)
        let record = try #require(workspace.sandboxRecord("cloud-billing"))
        let line = sandboxLine(record: record)
        #expect(line.lead == "Sandbox deleted")
        #expect(line.message == DemoSandbox.deletedNote)
        #expect(line.stopRunId == nil)
        let head = sandboxHeader(record: record, hoursUsed: nil)
        #expect(!head.canStop && !head.canDelete)
        #expect(!record.runs.isEmpty)
        // The edge lists it no more.
        #expect(workspace.sandbox.account?.sandboxes.contains { $0.sessionId == "cloud-billing" } == false)
    }

    @Test func heldChangesSayWhyAndOnlyDropWhenHeldForSafety() throws {
        let held = signedIn(.held)
        let view = sandboxHeldView(held: try #require(held.sandboxRecord("cloud-billing")?.heldPatch), runs: held.sandboxRunRows("cloud-billing"))
        #expect(view.title == "3 changed files weren’t applied")
        #expect(view.reason == DemoSandbox.folderChanged)
        #expect(view.canApply)
        let safety = signedIn(.safety)
        let refused = sandboxHeldView(held: try #require(safety.sandboxRecord("cloud-billing")?.heldPatch), runs: safety.sandboxRunRows("cloud-billing"))
        #expect(refused.reason == DemoSandbox.heldForSafety)
        #expect(!refused.canApply)
    }

    @Test func aRunsDetailNamesWhatBecameOfItsChanges() async throws {
        let workspace = signedIn(.readOnly)
        await workspace.loadSandbox("cloud-billing")
        let build = try #require(workspace.sandboxRunRows("cloud-billing").first { $0.id == "r-5a9c" })
        #expect(sandboxRunNotes(run: build) == [
            "Its changes weren’t brought back. \(DemoSandbox.readOnlyNote)",
            "Made executable: scripts/migrate.sh.",
            "Processes it left running were stopped.",
        ])
    }

    @Test func aSessionWithSeveralSandboxesCountsThemAndActsOnThePickedOne() async throws {
        let workspace = signedIn(.several)
        let record = try #require(workspace.sandboxRecord("cloud-billing"))
        let line = sandboxLine(record: record)
        #expect(line.lead == "3 sandboxes · 2 running")
        #expect(line.count == 3 && line.stopRunId == nil)
        // The switcher: the first is "Sandbox", the others by name.
        #expect(sandboxSwitcher(record: record).map(\.label) == ["Sandbox", "shard-2", "arm64"])
        #expect(workspace.sandboxShown("cloud-billing", "arm64")?.state == .stopped)
        // Each transcript line in the runs of the sandbox it names.
        let matches = workspace.sandboxMatches("cloud-billing")
        #expect(matches["a-sbx/p9"]?.id == "r-81a0")
        #expect(matches["a-sbx/p10"]?.id == "r-8d2f")
        #expect(workspace.sandboxRun("cloud-billing", runID: "r-8d2f")?.sandbox == "shard-2")
        // A named one's runs come from the host by its name, and Stop acts on it alone.
        await workspace.loadSandbox("cloud-billing", sandbox: "shard-2")
        #expect(workspace.sandboxRunRows("cloud-billing", sandbox: "shard-2").map(\.id) == ["r-8d2f"])
        await workspace.stopSandbox("cloud-billing", sandbox: "shard-2")
        #expect(workspace.sandboxShown("cloud-billing", "shard-2")?.state == .stopped)
        #expect(workspace.sandboxShown("cloud-billing", nil)?.state == .running)
        // The Computers tab lists each, with its name.
        let picture = workspace.cloudSandboxPicture(now: .now)
        let billing = picture.computers.flatMap(\.agents).first { $0.sessionId == "cloud-billing" }
        #expect(billing?.more.compactMap(\.name) == ["shard-2", "arm64"])
        #expect(picture.summary == "3 sandboxes running")
    }

    @Test func theOutputResumesFromTheHostsNextOffset() async throws {
        let workspace = signedIn(.ready)
        let backend = try #require(workspace.backend as? any SandboxBackend)
        // An ended run's first page is its end, in one read.
        let page = try await backend.sandboxOutput(
            threadID: "cloud-billing", runID: "r-5a9c", offset: 0, limit: SandboxOutputBuffer.page, fromEnd: true, in: workspace
        )
        #expect(page.offset > 0)
        #expect(page.nextOffset == page.total)
        #expect(sandboxOutputEndOffset(page: page, limit: SandboxOutputBuffer.page) == nil)
        // The host's nextOffset is where the buffer ends.
        let buffer = SandboxOutputBuffer(offset: 10)
        buffer.append(offset: 10, "é\n", next: 13)
        #expect(buffer.end == 13)
        guard case let .output(offset, data, next)? = sandboxWatchItem(json: #"{"event": "output", "offset": 13, "data": "ok\n", "nextOffset": 16}"#) else {
            Issue.record("an output item")
            return
        }
        buffer.append(offset: offset, data, next: next)
        #expect(buffer.lines == ["é", "ok"])
        #expect(buffer.end == 16)
    }
}
