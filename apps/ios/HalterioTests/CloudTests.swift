import Foundation
import Testing
@testable import Halterio

/// Cloud through a computer that relays it (MC1, docs/design/mobile-app.md
/// §4.5a). Cloud is the signed-in account's, so every one of these is signed in.
@MainActor
struct CloudTests {
    /// Signed in, with the Cloud computers behind Studio rather than reached
    /// by the phone itself.
    private func signedInThroughStudio() -> Workspace {
        DemoBackend.makeWorkspace(speed: 0, signedIn: true, reachesCloud: false)
    }

    @Test func signedOutThereIsNoCloud() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(!workspace.signedIn)
        #expect(workspace.cloudStates.isEmpty)
        #expect(workspace.accountCloud == nil)
        #expect(workspace.threads.filter(\.onCloudComputer).isEmpty)
        #expect(workspace.thread("cloud-billing") == nil)
        #expect(workspace.transcripts["cloud-billing"] == nil)
        #expect(!workspace.hosts.contains { $0.scopes.contains(.cloud) })
        // The paired computers and their sessions are all still there.
        #expect(workspace.hosts.map(\.id) == ["studio", "air", "build-box"])
        #expect(workspace.thread("fix-auth") != nil)
    }

    @Test func theDemoShowsEveryCloudState() {
        let workspace = signedInThroughStudio()
        #expect(workspace.cloud("studio").access == .available)
        #expect(workspace.cloud("studio").computers.map(\.name) == ["Cloud computer", "Cloud computer 2"])
        #expect(workspace.host("studio")?.scopes.contains(.cloud) == true)
        // Air never got the scope: Cloud stays visible, with what to do.
        #expect(workspace.cloud("air").access == .unavailable(.missingScope))
        let line = workspace.cloudUnavailableLine(workspace.host("air"))
        #expect(line?.contains("Allow Cloud for this phone on Air") == true)
        #expect(line?.contains("Settings → Remote access → iPhone") == true)
        // Studio can: no line.
        #expect(workspace.cloudUnavailableLine(workspace.host("studio")) == nil)
    }

    @Test func noComputerOnlineSaysWhatIsNeeded() {
        let workspace = signedInThroughStudio()
        let offline = workspace.host("build-box")
        workspace.cloudStates = [:]
        #expect(workspace.cloudUnavailableLine(offline)?.contains("Open Halterio on one") == true)
        #expect(workspace.cloudUnavailableLine(nil)?.contains("through one of your computers") == true)
    }

    @Test func onlyAMissingScopeOrAnOlderHostStopsThePolling() {
        #expect(CloudAccess.unavailable(.missingScope).isFinalRefusal)
        #expect(CloudAccess.unavailable(.hostTooOld).isFinalRefusal)
        #expect(!CloudAccess.unavailable(.notSignedIn).isFinalRefusal)
        #expect(!CloudAccess.unavailable(.other).isFinalRefusal)
        #expect(!CloudAccess.available.isFinalRefusal)
        #expect(!CloudAccess.unknown.isFinalRefusal)
    }

    @Test func aComputerThatCouldntSayKeepsWhatWasKnown() {
        let known = CloudState(access: .available, computers: signedInThroughStudio().cloud("studio").computers)
        #expect(known.refused(.other) == known)
        #expect(known.refused(.missingScope) == CloudState(access: .unavailable(.missingScope)))
        #expect(CloudState().refused(.other).access == .unavailable(.other))
    }

    @Test func theDefaultIsTheRunningOne() {
        let workspace = signedInThroughStudio()
        #expect(workspace.defaultCloudComputer(hostID: "studio", project: nil)?.deviceID == "cloud-1")
        // Both running: the one with fewer running sessions.
        workspace.cloudStates["studio"]?.computers[1].state = "ready"
        #expect(workspace.defaultCloudComputer(hostID: "studio", project: nil)?.deviceID == "cloud-2")
        #expect(workspace.defaultCloudComputer(hostID: "air", project: nil) == nil)
    }

    @Test func sessionsOnACloudComputerNameIt() {
        let workspace = signedInThroughStudio()
        let billing = try! #require(workspace.thread("cloud-billing"))
        #expect(workspace.placeName(of: billing) == "Cloud computer")
        #expect(workspace.cloudComputer(of: billing)?.status.running == true)
        let local = try! #require(workspace.thread("dark-mode"))
        #expect(workspace.placeName(of: local) == "Studio")
        #expect(workspace.cloudComputer(of: local) == nil)
        #expect(workspace.cloudPlaceName(of: billing) == "Cloud computer")
        #expect(workspace.cloudPlaceName(of: local) == nil)
    }

    @Test func aWslDistroIsNamedButNotCloud() {
        let workspace = signedInThroughStudio()
        var distro = try! #require(workspace.thread("dark-mode"))
        distro.computerID = "wsl-ubuntu"
        distro.computerName = "Ubuntu (WSL)"
        #expect(workspace.placeName(of: distro) == "Ubuntu (WSL)")
        #expect(workspace.cloudComputer(of: distro) == nil)
        #expect(workspace.cloudPlaceName(of: distro) == nil)
    }

    @Test func startingAComputerShowsTheStepThenItsEnd() async throws {
        let workspace = signedInThroughStudio()
        let asleep = try #require(workspace.cloud("studio").computers.first { $0.deviceID == "cloud-2" })
        #expect(asleep.status.canStart && !asleep.status.canStop)
        await workspace.cloudComputer(.start, asleep.id, hostID: "studio")
        #expect(workspace.cloud("studio").computers[1].state == "starting")
        try await waitUntil { workspace.cloud("studio").computers[1].state == "ready" }
        await workspace.cloudComputer(.stop, asleep.id, hostID: "studio")
        try await waitUntil { workspace.cloud("studio").computers[1].state == "stopped" }
    }

    @Test func aSendToAnAsleepComputerWakesItFirst() async throws {
        let workspace = signedInThroughStudio()
        workspace.send("Run it 500 more times.", to: "cloud-flaky")
        try await waitUntil { workspace.cloud("studio").computers[1].state == "ready" }
        try await waitUntil { workspace.thread("cloud-flaky")?.indicator == .completed }
    }

    @Test func aCloudSessionRunsOnTheDefaultComputer() async throws {
        let workspace = signedInThroughStudio()
        let project = try #require(workspace.host("studio")?.projects.first)
        let id = workspace.createCloudThread(
            hostID: "studio", project: project, branch: "main", computerID: nil,
            model: ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high"), access: .acceptEdits,
            prompt: "Bump the SDK and fix what breaks"
        )
        let thread = try #require(workspace.thread(id))
        #expect(thread.computerID == "cloud-1")
        #expect(thread.branch == "halterio/bump-the-sdk-and")
        try await waitUntil { workspace.thread(id)?.indicator == .completed }
        // Picked: the asleep one is started first.
        let picked = workspace.createCloudThread(
            hostID: "studio", project: nil, branch: "main", computerID: "cloud-2",
            model: ModelChoice(harness: .codex, model: "GPT-5.5", reasoning: "medium"), access: .acceptEdits,
            prompt: "Profile the import"
        )
        #expect(workspace.thread(picked)?.activity == "Starting Cloud computer 2…")
        try await waitUntil { workspace.thread(picked)?.indicator == .completed }
        #expect(workspace.cloud("studio").computers[1].state == "ready")
    }

    @Test func noCloudSessionWithoutAccess() {
        let workspace = signedInThroughStudio()
        let id = workspace.createCloudThread(
            hostID: "air", project: nil, branch: "main", computerID: nil,
            model: ModelChoice(harness: .codex, model: "GPT-5.5", reasoning: "medium"), access: .acceptEdits,
            prompt: "Anything"
        )
        #expect(id.isEmpty)
    }

    private func waitUntil(_ condition: @MainActor () -> Bool) async throws {
        for _ in 0 ..< 400 where !condition() {
            try await Task.sleep(for: .milliseconds(5))
        }
        #expect(condition())
    }
}

/// The shared rules from `crates/mobile-link` (both apps call them).
struct CloudRulesTests {
    @Test func refusalsAndLines() {
        #expect(cloudRefusal(message: "forbidden: CloudComputers needs the cloud scope") == .missingScope)
        #expect(cloudRefusal(message: "forbidden: CloudComputers is not available to paired devices") == .hostTooOld)
        #expect(cloudRefusal(message: "You don't have a Cloud computer yet. Add one in Settings → Cloud, then start the chat again.") == .noCloudComputer)
        #expect(cloudUnavailableText(reason: .hostTooOld, computer: "Studio", phone: "iPhone") == "Update Halterio on Studio to start Cloud sessions from this phone.")
        #expect(cloudWakingText(computer: "Cloud computer") == "Starting Cloud computer…")
    }

    @Test func statesOfferStartOrStop() {
        #expect(cloudComputerStatus(state: "ready", failedAction: nil).canStop)
        #expect(cloudComputerStatus(state: "stopped", failedAction: nil).canStart)
        #expect(cloudComputerStatus(state: "starting", failedAction: nil).busy)
        // The desktop's words (Settings → Cloud).
        #expect(cloudComputerStatus(state: "error", failedAction: nil).label == "Needs attention")
        #expect(cloudComputerStatus(state: "error", failedAction: "stop").canStop)
        #expect(cloudComputerStatus(state: "updating", failedAction: nil).label == "Updating Halterio…")
    }

    @Test func aFailedStartKeepsTheHostsOwnSentence() {
        let failure = { (message: String) in cloudStartFailure(message: message, computer: "Studio", phone: "iPhone") }
        #expect(failure("forbidden: Mutate createChat on Cloud needs the cloud scope") == cloudUnavailableText(reason: .missingScope, computer: "Studio", phone: "iPhone"))
        #expect(failure("forbidden: Mutate needs the drive scope") == "Couldn’t start the Cloud session: Studio doesn’t allow it for this phone.")
        let own = "Claude Code isn't signed in on Cloud computer. Sign in once in Settings → Cloud (\"Sign in to Claude\"), or in Settings → Providers with Cloud computer picked, or add an API key there, then try again. An agent can't sign in for the person."
        #expect(failure(own) == own)
        // Raw errors stay out of the UI, even ones that name a Cloud computer.
        #expect(failure("transport: closed") == "Couldn’t start the Cloud session. Try again in a moment.")
        #expect(failure("Cloud computer 2 is offline (Direct Link)") == "Couldn’t start the Cloud session. Try again in a moment.")
    }
}

/// The wire shapes the live backend reads for Cloud.
struct CloudWireTests {
    @Test func decodesTheDemoFixture() throws {
        let url = try #require(Bundle.main.url(forResource: "cloud-computers", withExtension: "json"))
        let list = try JSONDecoder().decode(WireCloudComputers.self, from: Data(contentsOf: url))
        #expect(list.available)
        #expect(list.computers.map(\.model.deviceID) == ["cloud-1", "cloud-2"])
        #expect(list.computers[1].model.sizeLabel == "Large")
    }

    @Test func aSignedOutComputerSaysUnavailable() throws {
        // What an engine that isn't signed in answers (engine test
        // `a_phone_with_cloud_reaches_the_hosts_cloud_computer`).
        let list = try Wire.decode(WireCloudComputers.self, #"{"computers":[],"limit":0,"machines":[],"available":false}"#)
        #expect(!list.available && list.computers.isEmpty)
    }

    @Test func relayedDeviceRowsAreMarked() throws {
        let devices = try Wire.decode([WireDevice].self, #"""
        [{"id":"host","name":"Studio","platform":"macos","lastSeenAt":"2026-11-11T12:00:00Z","capabilities":[]},
         {"id":"cloud-1","name":"Cloud computer","platform":"linux","lastSeenAt":"2026-11-11T12:00:05Z",
          "capabilities":["direct-link-host","relayed-device","cloud-computer"]}]
        """#)
        #expect(!devices[0].isRelayed)
        #expect(devices[1].isRelayed && devices[1].isCloudComputer)
        #expect(devices[1].lastSeenAt != nil)
    }

    @Test func aPlacementCarriesTheWorktree() throws {
        let placement = try #require(WireCloudPlacement(#"""
        {"ok":true,"deviceId":"cloud-1","cwd":"/home/user/.halterio/repos/web-app","spaceId":"s1",
         "worktree":{"repoPath":"/home/user/.halterio/repos/web-app","base":"origin/main","spaceId":"s1"}}
        """#))
        #expect(placement.deviceId == "cloud-1")
        #expect(placement.cwd == "/home/user/.halterio/repos/web-app")
        #expect(placement.worktree?["base"] as? String == "origin/main")
        // Project-less: no worktree, the computer's home.
        let bare = try #require(WireCloudPlacement(#"{"ok":true,"deviceId":"cloud-2"}"#))
        #expect(bare.cwd == nil && bare.worktree == nil)
        #expect(WireCloudPlacement(#"{"ok":true}"#) == nil)
    }
}
