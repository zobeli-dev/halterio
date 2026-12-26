import Foundation
import Testing
@testable import Halterio

/// The Changes sheet without files: loading, then the error, then empty.
@MainActor
struct ChangesStateTests {
    @Test func loadingThenErrorThenEmpty() {
        let workspace = Workspace(isDemo: false)
        #expect(workspace.changesState("s") == .empty)
        workspace.diffsLoading.insert("s")
        workspace.diffErrors["s"] = "Couldn’t load the changes. The connection closed."
        #expect(workspace.changesState("s") == .loading)
        workspace.diffsLoading.remove("s")
        #expect(workspace.changesState("s") == .failed("Couldn’t load the changes. The connection closed."))
        workspace.diffErrors["s"] = nil
        workspace.diffs["s"] = []
        #expect(workspace.changesState("s") == .empty)
        // A refresh over files already here keeps showing them.
        workspace.diffs["s"] = [DiffFile(path: "a.swift", additions: 1, deletions: 0, lines: [])]
        workspace.diffsLoading.insert("s")
        #expect(workspace.changesState("s") == .files)
    }
}
