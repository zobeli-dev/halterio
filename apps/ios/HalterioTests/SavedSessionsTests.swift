import Foundation
import Testing
@testable import Halterio

extension LiveBackend {
    /// Local test accounts can have the same organization id as a previous
    /// run. Keep both stores in the individual test's temporary directory.
    static func makeWorkspace(in directory: URL) -> (Workspace, LiveBackend) {
        makeWorkspace(
            store: PairedHostStore(directory: directory),
            saved: SavedSessions(directory: directory.path(percentEncoded: false))
        )
    }
}

/// What the last launch knew, at the next one (`mobile-link`'s `saved`).
@MainActor
struct SavedSessionsTests {
    private let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)

    @Test func aCustomStoreOnlyLoadsItsOwnSavedSessions() throws {
        defer { try? FileManager.default.removeItem(at: directory) }
        _ = try launch()
        let (_, empty) = LiveBackend.makeWorkspace(store: PairedHostStore(directory: nil))
        #expect(empty.saved == nil)
        let (_, first) = LiveBackend.makeWorkspace(in: directory)
        let (_, second) = LiveBackend.makeWorkspace(in: directory.appending(path: "other"))
        #expect(first.saved?.computer(id: "mac") != nil)
        let other = try #require(second.saved)
        #expect(other.computer(id: "mac") == nil)
    }

    private func launch() throws -> (Workspace, LiveBackend) {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let file = directory.appending(path: "sessions.json")
        if !FileManager.default.fileExists(atPath: file.path) {
            try Data(#"""
            {"computers":{"mac":{
              "devices":[{"id":"mac","name":"Studio","platform":"macos"}],
              "spaces":[{"id":"s","deviceId":"mac","path":"/code/app"}],
              "chats":[{"id":"c","deviceId":"mac","spaceId":"s","title":"Fix the build","lastMessageAt":"2026-12-31T10:00:00Z"}],
              "preferences":{}}}}
            """#.utf8).write(to: file)
        }
        let store = PairedHostStore(directory: nil)
        store.upsert(PairedHost(id: "mac", name: "Mac", hostKey: Data(count: 32), fingerprint: "", addresses: [], scopes: [], pairedAt: .now))
        let workspace = Workspace(isDemo: false)
        let backend = LiveBackend(store: store, saved: SavedSessions(directory: directory.path))
        backend.workspace = workspace
        workspace.backend = backend
        backend.start()
        backend.rebuild()
        return (workspace, backend)
    }

    @Test func theListIsThereBeforeAnyComputerAnswers() throws {
        let (workspace, _) = try launch()
        let thread = try #require(workspace.thread("c"))
        #expect(thread.title == "Fix the build")
        #expect(thread.project.name == "app")
        #expect(thread.saved && thread.indicator == .idle)
        #expect(workspace.hosts.first?.name == "Studio")
        #expect(workspace.isUpdating(nil) && workspace.isUpdating("mac") && !workspace.isUpdating("other"))
    }

    @Test func aForgottenComputerIsGoneAtTheNextLaunch() throws {
        let (_, backend) = try launch()
        backend.forget("mac")
        #expect(SavedSessions(directory: directory.path).computer(id: "mac") == nil)
    }

    @Test func whatTheListTurnsIntoIsNotNews() {
        func row(_ indicator: ChatIndicator, saved: Bool) -> NotificationRules.Snapshot {
            var row = NotificationRules.Snapshot(id: "c", hostID: "mac", title: "Fix", indicator: indicator)
            row.saved = saved
            return row
        }
        let context = NotificationRules.Context(
            preferences: NotificationPreferences(categories: Set(NotificationCategory.allCases)), onScreen: nil, snoozed: [], computerNames: [:]
        )
        for now in [ChatIndicator.completed, .errored, .awaitingInput] {
            #expect(NotificationRules.plan(old: [row(.idle, saved: true)], new: [row(now, saved: false)], context: context).deliver.isEmpty)
            #expect(NotificationRules.plan(old: [row(.idle, saved: false)], new: [row(now, saved: false)], context: context).deliver.count == 1)
        }
    }

    @Test func anAnswerWaitsForTheComputersOwnRow() throws {
        let (workspace, _) = try launch()
        #expect(NotificationRules.answer(requestID: "r", thread: workspace.thread("c"), online: true) == .wait)
    }
}
