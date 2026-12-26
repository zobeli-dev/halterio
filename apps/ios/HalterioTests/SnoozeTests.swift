import Foundation
import Testing
@testable import Halterio

/// Snooze on the phone (T21): the demo snoozes "Review PR #214" until
/// tomorrow morning. The rules are `crates/mobile-link`'s (tested in Rust);
/// these check that the screens' model uses them.
@MainActor
struct SnoozeTests {
    private func listed(_ workspace: Workspace) -> [String] {
        workspace.sections(organization: .attention, hostFilter: nil, search: "").flatMap(\.threads).map(\.id)
    }

    @Test func aSnoozedSessionWaitsOnTheShelfUntilWoken() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(!listed(workspace).contains("review-214"))
        #expect(workspace.snoozed(hostFilter: nil, search: "").map(\.id) == ["review-214"])

        workspace.snooze("ios-app", until: .now.addingTimeInterval(600))
        #expect(!listed(workspace).contains("ios-app"))
        // Soonest first.
        #expect(workspace.snoozed(hostFilter: nil, search: "").map(\.id) == ["ios-app", "review-214"])
        // The shelf follows the computer filter and the search.
        #expect(workspace.snoozed(hostFilter: "air", search: "").isEmpty)
        #expect(workspace.snoozed(hostFilter: nil, search: "ios").map(\.id) == ["ios-app"])

        workspace.wake("ios-app")
        #expect(listed(workspace).contains("ios-app"))
        #expect(workspace.snoozed(hostFilter: nil, search: "").map(\.id) == ["review-214"])
    }

    @Test func aSessionThatAsksComesBackEarly() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let needsYou = workspace.needsYouCount
        workspace.snooze("ios-tokens", until: .now.addingTimeInterval(3600))
        // Failed counts for Needs you; snoozed, it doesn't.
        #expect(workspace.needsYouCount == needsYou - 1)
        // Waiting on an answer: it stays in the list, snoozed or not.
        workspace.snooze("fix-auth", until: .now.addingTimeInterval(3600))
        #expect(listed(workspace).contains("fix-auth"))
        #expect(!workspace.snoozed(hostFilter: nil, search: "").map(\.id).contains("fix-auth"))
        // A side chat's question doesn't wake its parent (the desktop's rule).
        workspace.snooze("settings-split", until: .now.addingTimeInterval(3600))
        #expect(!listed(workspace).contains("settings-split"))
        #expect(workspace.snoozed(hostFilter: nil, search: "").map(\.id).contains("settings-split"))
    }

    /// A session on a device the phone reaches through a paired computer
    /// (here Studio's Cloud computer) can't be snoozed from the phone: the
    /// write would land where the phone never reads it back.
    @Test func aRelayedSessionIsNotOfferedSnooze() throws {
        // Signed in: Studio relays its stopped Cloud computer's session.
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        let relayed = try #require(workspace.thread("cloud-flaky"))
        #expect(!workspace.canSnooze(relayed))
        #expect(workspace.canSnooze(try #require(workspace.thread("ios-app"))))
        workspace.snooze("cloud-flaky", until: .now.addingTimeInterval(600))
        #expect(workspace.snoozes["cloud-flaky"] == nil)
        #expect(listed(workspace).contains("cloud-flaky"))
    }

    @Test func aSettledSessionIsOnlyOnTheSettledShelf() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.archive("review-214")
        #expect(workspace.snoozed(hostFilter: nil, search: "").isEmpty)
        #expect(workspace.settled(hostFilter: nil, search: "").map(\.id).contains("review-214"))
    }

    @Test func aWokenSessionComesBackNearTheTop() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let old = try #require(workspace.thread("docs-search")).updatedAt
        let woke = Date.now.addingTimeInterval(-5)
        workspace.snoozes["docs-search"] = Snooze.millis(woke)
        let row = try #require(workspace.sections(organization: .attention, hostFilter: nil, search: "")
            .flatMap(\.threads).first { $0.id == "docs-search" })
        #expect(row.updatedAt > old)
        #expect(abs(row.updatedAt.timeIntervalSince(woke)) < 0.01)
    }

    @Test func thePresetsAreTheDesktops() throws {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = try #require(TimeZone(identifier: "Europe/Zurich"))
        // Thursday 2026-11-19, 10:30 in Zurich.
        let now = try #require(calendar.date(from: DateComponents(year: 2026, month: 11, day: 19, hour: 10, minute: 30)))
        let choices = Snooze.choices(now: now, calendar: calendar)
        #expect(choices.map(\.title) == ["In 1 hour · 11:30", "This evening · 18:00", "Tomorrow · 9:00", "Next week · Mon 9:00"])
        let monday = try #require(calendar.date(from: DateComponents(year: 2026, month: 11, day: 23, hour: 9)))
        #expect(choices.last?.until == monday)
        #expect(Snooze.wakeLabel(monday, now: now, calendar: calendar) == "Mon 9:00")
    }
}
