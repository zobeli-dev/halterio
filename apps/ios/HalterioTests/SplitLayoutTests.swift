import CoreGraphics
import Testing
@testable import Halterio

/// The iPad's split layout (docs/design/mobile-app.md §3): when it shows, and
/// how both layouts read the same navigation state.
struct SplitLayoutTests {
    @Test func onlyARegularWideWindowSplits() {
        #expect(SplitLayout.isSplit(regularWidth: true, width: 1376))
        #expect(SplitLayout.isSplit(regularWidth: true, width: 744))
        // An iPad's half of a Split View in landscape is regular but narrow.
        #expect(!SplitLayout.isSplit(regularWidth: true, width: 678))
        // A phone, or an iPad's narrow Split View or Slide Over.
        #expect(!SplitLayout.isSplit(regularWidth: false, width: 1024))
        #expect(!SplitLayout.isSplit(regularWidth: false, width: 402))
    }

    @Test func theSidebarIsAboutAThirdAndNeverNarrowerThanAPhone() {
        #expect(SplitLayout.sidebarWidth(window: 744) == 320)
        #expect(SplitLayout.sidebarWidth(window: 1032) == 341)
        #expect(SplitLayout.sidebarWidth(window: 1376) == 400)
    }

    @Test func theDetailColumnIsThePathsFirstRouteWithTheRestOnTop() {
        let path: [AppModel.Route] = [.thread("parent"), .thread("side"), .pullRequest(url: "u", hostID: "h")]
        #expect(SplitLayout.head(path) == .thread("parent"))
        #expect(SplitLayout.tail(path) == [.thread("side"), .pullRequest(url: "u", hostID: "h")])
        #expect(SplitLayout.path(head: SplitLayout.head(path), tail: SplitLayout.tail(path)) == path)
        // Back in the detail column pops only what's on top.
        #expect(SplitLayout.path(head: .thread("parent"), tail: []) == [.thread("parent")])
        #expect(SplitLayout.head([]) == nil)
        #expect(SplitLayout.path(head: nil, tail: [.voice]) == [])
    }

    @Test func theListReplacesTheDetailColumnAndDetailScreensPushOntoIt() {
        let open: [AppModel.Route] = [.thread("a"), .pullRequest(url: "u", hostID: "h")]
        // In the split, what a list opens replaces what was open.
        #expect(SplitLayout.push(.thread("b"), onto: open, split: true) == [.thread("b")])
        #expect(SplitLayout.push(.computer("studio"), onto: [.computer("air")], split: true) == [.computer("studio")])
        #expect(SplitLayout.push(.voice, onto: [.appearance], split: true) == [.voice])
        // A pull request goes on top of its session.
        #expect(SplitLayout.push(.pullRequest(url: "u", hostID: "h"), onto: [.thread("a")], split: true) == open)
        // The phone's stack is unchanged: everything goes on top.
        #expect(SplitLayout.push(.thread("b"), onto: open, split: false) == open + [.thread("b")])
    }

    @Test func onlyTheSplitMarksTheOpenSession() {
        #expect(SplitLayout.selectedThread([.thread("a"), .thread("side")], split: true) == "a")
        #expect(SplitLayout.selectedThread([.thread("a")], split: false) == nil)
        #expect(SplitLayout.selectedThread([.pullRequest(url: "u", hostID: "h")], split: true) == nil)
        #expect(SplitLayout.selectedThread([], split: true) == nil)
    }

    @Test func aSessionIsOpenWhileAnyTabsPathHoldsIt() {
        let paths: [AppModel.Tab: [AppModel.Route]] = [
            .threads: [.thread("a", showChanges: true), .thread("side")],
            .computers: [.computer("studio")],
        ]
        #expect(SplitLayout.isOpen("a", in: paths))
        #expect(SplitLayout.isOpen("side", in: paths))
        #expect(!SplitLayout.isOpen("studio", in: paths))
        #expect(!SplitLayout.isOpen("b", in: [:]))
    }
}

/// `AppModel`'s navigation in both layouts.
@MainActor
struct SplitNavigationTests {
    private func makeApp() -> AppModel {
        AppModel(workspace: DemoBackend.makeWorkspace(speed: 0), wallpaper: WallpaperStore(directory: nil, sample: nil))
    }

    @Test func aResizeKeepsTheOpenSessionAndWhatsOnTopOfIt() {
        let app = makeApp()
        app.openSideChat("settings-tests", parent: "settings-split")
        let before = app.paths[.threads]
        app.isSplit = true
        #expect(app.paths[.threads] == before)
        #expect(app.selectedThreadID == "settings-split")
        #expect(app.detailPath(.threads).wrappedValue == [.thread("settings-tests")])
        // Back in the detail column.
        app.detailPath(.threads).wrappedValue = []
        #expect(app.paths[.threads] == [.thread("settings-split")])
        app.isSplit = false
        #expect(app.paths[.threads] == [.thread("settings-split")])
        #expect(app.selectedThreadID == nil)
    }

    @Test func inTheSplitOpeningASessionReplacesTheOpenOne() {
        let app = makeApp()
        app.isSplit = true
        app.openThread("fix-auth")
        app.push(.pullRequest(url: DemoData.pr54, hostID: "studio"))
        app.openThread("ios-app")
        #expect(app.paths[.threads] == [.thread("ios-app")])
        // The phone stacks it.
        app.isSplit = false
        app.openThread("fix-auth")
        #expect(app.paths[.threads] == [.thread("ios-app"), .thread("fix-auth")])
    }

    @Test func aDraftOutlivesARedrawAndBack() {
        let app = makeApp()
        app.openThread("fix-auth")
        app.drafts["fix-auth"] = "half a thought"
        // Back to the list: the draft waits for the session to open again.
        app.paths[.threads] = []
        app.openThread("fix-auth")
        #expect(app.drafts["fix-auth"] == "half a thought")
    }
}

/// Two screens can show one session for a moment (a resize draws the new
/// layout before the old one goes): it stays open until both are gone.
@MainActor
struct OpenSessionCountTests {
    @Test func aSessionStaysOpenUntilItsLastScreenCloses() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        workspace.open("fix-auth")
        workspace.open("fix-auth")
        workspace.close("fix-auth")
        #expect(workspace.openThreadID == "fix-auth")
        workspace.close("fix-auth")
        #expect(workspace.openThreadID == nil)
        // An extra close is harmless.
        workspace.close("fix-auth")
        workspace.open("fix-auth")
        #expect(workspace.openThreadID == "fix-auth")
    }
}
