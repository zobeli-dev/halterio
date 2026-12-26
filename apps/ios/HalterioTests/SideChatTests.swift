import Foundation
import Testing
@testable import Halterio

/// Side chats reach the person (O4) on the demo's "Split the settings screen":
/// a working lead with a blocked, a running and a finished side chat. The
/// rules are `crates/mobile-link`'s `chatFamilies` (tested in Rust); these
/// check that the phone's screens use them.
@MainActor
struct SideChatTests {
    @Test func sideChatsLeaveTheListAndTheirBlockedOneLiftsTheParent() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let sections = workspace.sections(organization: .attention, hostFilter: nil, search: "")
        let listed = sections.flatMap(\.threads).map(\.id)
        #expect(listed.contains("settings-split"))
        #expect(!listed.contains { $0.hasPrefix("settings-") && $0 != "settings-split" })
        // Grouped as Needs you; its own status stays Running.
        #expect(sections.first { $0.group == .needsYou }?.threads.contains { $0.id == "settings-split" } == true)
        #expect(workspace.thread("settings-split")?.indicator == .working)
        // fix-auth, ios-tokens, the lead and the bug Scout (whose crew
        // waits on an answer); not the side chats themselves.
        #expect(workspace.needsYouCount == 4)
    }

    @Test func theFamilyCarriesTheRollupOrderBranchesAndBlockedChild() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let family = try #require(workspace.family("settings-split"))
        #expect(family.rollup == "3 side")
        #expect(family.rollupNeedsYou == "1 needs you")
        #expect(family.sideChats.map(\.id) == ["settings-tests", "settings-rows", "settings-docs"])
        #expect(family.sideChats.map(\.pill) == ["Needs you", "Running", "Done"])
        // Only a worktree of its own is worth a line.
        #expect(family.sideChats.map(\.branch) == ["halterio/quiet-river", nil, "halterio/swift-lake"])
        #expect(family.blocked == "settings-tests")
        #expect(Set(family.stopAll) == ["settings-tests", "settings-rows"])
        #expect(workspace.family("settings-tests")?.topLevel == false)
        #expect(workspace.family("fix-auth")?.rollup == nil)
    }

    @Test func answeringTheSideChatSendsTheParentBackToRunning() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.respond(to: "settings-tests", .answer("iPhone only"))
        #expect(workspace.family("settings-split")?.rollupNeedsYou == nil)
        #expect(workspace.family("settings-split")?.blocked == nil)
        let sections = workspace.sections(organization: .attention, hostFilter: nil, search: "")
        #expect(sections.first { $0.group == .running }?.threads.contains { $0.id == "settings-split" } == true)
    }

    @Test func stopAllInterruptsTheRunningAndBlockedSideChats() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.stopSideChats(of: "settings-split")
        #expect(workspace.thread("settings-tests")?.indicator == .idle)
        #expect(workspace.thread("settings-tests")?.pending == nil)
        #expect(workspace.thread("settings-rows")?.indicator == .idle)
        // Done stays done; the lead itself keeps running.
        #expect(workspace.thread("settings-docs")?.indicator == .completed)
        #expect(workspace.thread("settings-split")?.indicator == .working)
        #expect(workspace.family("settings-split")?.stopAll.isEmpty == true)
    }

    @Test func aSettledSideChatLeavesTheRollupAndNeverListsAsSettled() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.archive("settings-docs")
        #expect(workspace.family("settings-split")?.rollup == "2 side")
        #expect(workspace.settled(hostFilter: nil, search: "").isEmpty)
    }

    @Test func aSideChatOpensOnTopOfItsParent() {
        let app = AppModel(workspace: DemoBackend.makeWorkspace(speed: 0), wallpaper: WallpaperStore(directory: nil, sample: nil))
        app.openSideChat("settings-tests", parent: "settings-split")
        #expect(app.paths[.threads] == [.thread("settings-split"), .thread("settings-tests")])
        // From the parent's own screen, only the side chat is pushed.
        app.paths[.threads] = [.thread("settings-split")]
        app.openSideChat("settings-tests", parent: "settings-split")
        #expect(app.paths[.threads] == [.thread("settings-split"), .thread("settings-tests")])
    }
}
