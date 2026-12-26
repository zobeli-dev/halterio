import Foundation
import Testing
@testable import Halterio

/// How agents use Cloud (docs/design/cloud-providers.md §5) as the phone's
/// screens drive it, against the demo's account.
@MainActor
struct CloudUseTests {
    private func workspace(_ use: DemoCloudUse.State, _ providers: DemoProviders.State = .connected, sandboxes: DemoSandbox.Scenario? = nil) -> Workspace {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true, providers: providers, use: use)
        if let sandboxes { DemoSandbox.apply(sandboxes, to: workspace, now: .now) }
        return workspace
    }

    @Test func manyMachinesAreWarnedAboutAndNothingIsInTheWay() async throws {
        let warned = workspace(.warning, sandboxes: .several)
        #expect(warned.cloudUse?.warning == "4 machines are running in your Boat account. Boat bills you for each one.")
        #expect(warned.accountCloud?.canAdd == true)
        let picture = warned.cloudSandboxPicture(now: .now)
        #expect(picture.summary == "3 sandboxes running" && picture.limit == nil)
        // A higher number asks for no warning; never is a value too.
        await warned.setCloudUse(.warnAt, 8)?.value
        #expect(warned.cloudUse?.warnAt == 8 && warned.cloudUse?.warning == nil)
        await warned.setCloudUse(.warnAt, nil)?.value
        #expect(warned.cloudUse?.warnAt == nil)
        #expect(workspace(.usual, sandboxes: .several).cloudUse?.warning == nil)
    }

    @Test func aCloudComputerIsAddedPastTheOldLimit() throws {
        var cloud = try #require(workspace(.usual).accountCloud)
        cloud.limit = 1
        #expect(cloud.canAdd)
        // 0 isn't a limit: there is nothing to make one on.
        cloud.limit = 0
        #expect(!cloud.canAdd)
    }

    @Test func anOlderEdgeKeepsItsLimitsAndHasNoSetting() {
        for old in [workspace(.old, sandboxes: .several), workspace(.usual, .old, sandboxes: .several)] {
            #expect(old.cloudUse == nil)
            #expect(old.setCloudUse(.maxRunning, 3) == nil)
            let picture = old.cloudSandboxPicture(now: .now)
            #expect(picture.summary == "3 of 16 sandboxes running")
            #expect(picture.limit == "Up to 16 sandboxes run at once, 8 for one session.")
            old.accountCloud?.limit = 2
            #expect(old.accountCloud?.canAdd == false)
        }
        // Nothing connected: nothing it would be about.
        #expect(workspace(.usual, .none).cloudUse == nil)
        #expect(DemoBackend.makeWorkspace(speed: 0).cloudUse == nil)
    }

    @Test func aChangeShowsAtOnceAndTheLastOneIsKept() async throws {
        let workspace = workspace(.usual)
        let saving = try #require(workspace.setCloudUse(.maxRunning, 4))
        #expect(workspace.cloudUse?.maxRunning == 4 && workspace.accountCloud?.agentUse?.maxRunning == nil)
        // Made while the first is on its way: sent after it, by the same task.
        #expect(workspace.setCloudUse(.maxRunning, 6) == nil)
        #expect(workspace.setCloudUse(.sandboxIdle, nil) == nil)
        await saving.value
        #expect(workspace.cloudUseEdits == CloudUseEdits())
        #expect(workspace.accountCloud?.agentUse?.maxRunning == 6)
        #expect(workspace.accountCloud?.agentUse?.sandboxIdleMinutes == nil)
        #expect(workspace.cloudUse?.note?.hasPrefix("Your Boat account stops every machine") == true)
        // The same again is no change.
        #expect(workspace.setCloudUse(.maxRunning, 6) == nil)
        // Signing out leaves nothing of it.
        workspace.setCloudUse(.maxRunning, nil)
        workspace.accountCloud = nil
        #expect(workspace.cloudUseEdits == CloudUseEdits())
    }

    /// A list asked for before a save finished still has the old numbers.
    @Test func anAnswerAskedForBeforeASaveDoesNotPutTheOldNumberBack() throws {
        var cloud = try #require(workspace(.usual).accountCloud)
        let old = try #require(cloud.agentUse)
        let new = cloudUseWith(set: old, setting: .maxRunning, value: 6)
        let asked = cloud.useSaves
        cloud.saved(new)
        cloud.read(old, asked: asked)
        #expect(cloud.agentUse == new)
        // One asked for since counts.
        let since = cloud.useSaves
        cloud.read(old, asked: since)
        #expect(cloud.agentUse == old)
        cloud.read(nil, asked: since)
        #expect(cloud.agentUse == nil)
    }

    @Test func whatHalterioCannotPromiseIsSaid() async throws {
        let workspace = workspace(.usual)
        #expect(workspace.cloudUse?.note == nil)
        await workspace.setCloudUse(.deleteStopped, nil)?.value
        #expect(workspace.cloudUse?.note == "Boat deletes a stopped machine after 14 days.")
    }

    @Test func atThePersonsOwnMaximumASandboxSaysWhereTheNumberLives() async throws {
        let workspace = workspace(.max, sandboxes: .several)
        await workspace.accountSandbox(.start, id: "sb-91aa07d4")
        #expect(workspace.sandbox.errors["sb-91aa07d4"] ==
            "Couldn’t start the sandbox. Agents may run 3 machines at once, and all of them are busy. That is your own setting: How agents use Cloud, under Computers.")
        await workspace.setCloudUse(.maxRunning, 4)?.value
        await workspace.accountSandbox(.start, id: "sb-91aa07d4")
        #expect(workspace.sandbox.errors["sb-91aa07d4"] == nil)
        #expect(workspace.cloudSandboxPicture(now: .now).summary == "4 sandboxes running")
    }
}
