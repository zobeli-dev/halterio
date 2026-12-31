import Foundation
import Testing
@testable import Halterio

/// A session continued on another computer (DAN-130), on the demo's pair:
/// "Search results page layout" on Studio went on on Air. The words and the
/// rules are `crates/mobile-link`'s `continuationLines` (tested in Rust).
@MainActor
struct ContinuationTests {
    @Test func bothEndsOpenTheOtherAndTheNewOneSaysFromWhere() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let original = try #require(workspace.continuation("docs-search"))
        #expect(original.from == nil)
        #expect(original.open == [ContinuationOpen(chatId: "docs-search-air", label: "Open “Search results page layout (continued)” on Air")])
        let next = try #require(workspace.continuation("docs-search-air"))
        #expect(next.from == "Continued from Studio")
        #expect(next.open == [ContinuationOpen(chatId: "docs-search", label: "Open “Search results page layout” on Studio")])
        #expect(workspace.continuation("fix-auth") == nil)
    }

    @Test func anOriginalThatIsGoneIsNamedButNotOpened() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.threads.removeAll { $0.id == "docs-search" }
        let next = try #require(workspace.continuation("docs-search-air"))
        #expect(next.from == "Continued from Studio")
        #expect(next.open.isEmpty)
    }
}
