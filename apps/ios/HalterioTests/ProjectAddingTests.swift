import Foundation
import Testing
@testable import Halterio

/// Adding a project from the phone (docs/design/mobile-app.md §4.2
/// "Project"): paths in the computer's own notation, a typed clone address,
/// the project screen's rows, and the demo's folders.
@MainActor
struct ProjectAddingTests {
    @Test func aPathsNameAndParentFollowTheComputersNotation() {
        #expect(RemotePath.name("/Users/dani/code/web-app") == "web-app")
        #expect(RemotePath.name("/Users/dani/code/web-app/") == "web-app")
        #expect(RemotePath.name("D:\\GitSources\\alba") == "alba")
        #expect(RemotePath.name("D:\\") == "D:")
        #expect(RemotePath.name("/") == "/")

        #expect(RemotePath.parent("/Users/dani") == "/Users")
        #expect(RemotePath.parent("/Users") == "/")
        #expect(RemotePath.parent("/") == nil)
        #expect(RemotePath.parent("D:\\GitSources\\alba") == "D:\\GitSources")
        #expect(RemotePath.parent("D:\\GitSources") == "D:\\")
        #expect(RemotePath.parent("D:\\") == nil)
        #expect(RemotePath.parent("\\\\wsl$\\Ubuntu\\home") == "\\\\wsl$\\Ubuntu")
        #expect(RemotePath.parent("\\\\wsl$\\Ubuntu") == nil)

        #expect(RemotePath.join("/Users/dani", "code") == "/Users/dani/code")
        #expect(RemotePath.join("/", "srv") == "/srv")
        #expect(RemotePath.join("D:\\", "Git") == "D:\\Git")
        #expect(RemotePath.join("D:\\Git", "app") == "D:\\Git\\app")
    }

    @Test func theSameFolderIsFoundHoweverItWasWritten() {
        #expect(RemotePath.same("/srv/app/", "/srv/app"))
        #expect(!RemotePath.same("/srv/App", "/srv/app"))
        #expect(RemotePath.same("D:\\Git\\App", "d:/git/app\\"))
        #expect(!RemotePath.same("D:\\Git\\app", "D:\\Git\\api"))
    }

    @Test func aPathUnderHomeIsShortened() {
        #expect(RemotePath.short("/Users/dani/code/web-app", home: "/Users/dani") == "~/code/web-app")
        #expect(RemotePath.short("/Users/dani", home: "/Users/dani") == "~")
        #expect(RemotePath.short("/Users/daniel/code", home: "/Users/dani") == "/Users/daniel/code")
        #expect(RemotePath.short("C:\\Users\\dani\\code", home: "C:\\Users\\dani") == "~\\code")
        #expect(RemotePath.short("D:\\Git\\app", home: "C:\\Users\\dani") == "D:\\Git\\app")
        #expect(RemotePath.short("/srv/app", home: nil) == "/srv/app")
        // Before the computer said where home is, its shape is enough.
        #expect(RemotePath.homeGuess("/Users/dani/code/app") == "/Users/dani")
        #expect(RemotePath.homeGuess("/home/dani/engine") == "/home/dani")
        #expect(RemotePath.homeGuess("C:\\Users\\dani\\code") == "C:\\Users\\dani")
        #expect(RemotePath.homeGuess("D:\\Git\\app") == nil)
        #expect(RemotePath.homeGuess("/srv/code/api") == nil)
    }

    @Test func aProjectWithoutANameIsItsFoldersLastPartOnWindowsToo() {
        #expect(WireSpace(id: "a", deviceId: "pc", path: "D:\\GitSources\\alba").displayName == "alba")
        #expect(WireSpace(id: "b", deviceId: "mac", path: "/Users/dani/code/web-app").displayName == "web-app")
        #expect(WireSpace(id: "c", deviceId: "mac", path: "/x/y", name: "Site").displayName == "Site")
    }

    @Test func aCloneAddressIsAGithubNameOrAnythingGitTakes() throws {
        let short = try #require(CloneSource.parse(" acme/web-app "))
        #expect(short == CloneSource(url: "https://github.com/acme/web-app.git", label: "acme/web-app", name: "web-app"))
        #expect(CloneSource.parse("github.com/acme/web-app") == short)
        #expect(CloneSource.parse("https://github.com/acme/web-app") == short)
        #expect(CloneSource.parse("https://github.com/acme/web-app.git/") == short)

        let ssh = try #require(CloneSource.parse("git@github.com:acme/web-app.git"))
        #expect(ssh == CloneSource(url: "git@github.com:acme/web-app.git", label: "acme/web-app", name: "web-app"))

        let other = try #require(CloneSource.parse("https://gitlab.example.com/team/tools/cli.git"))
        #expect(other == CloneSource(url: "https://gitlab.example.com/team/tools/cli.git", label: "cli", name: "cli"))
        #expect(CloneSource.parse("ssh://git@host.example:2222/team/cli")?.name == "cli")

        for bad in ["", "   ", "web-app", "acme/web app", "acme/web-app/extra", "https://", "https://github.com", "../etc", "acme/.."] {
            #expect(CloneSource.parse(bad) == nil, "\(bad)")
        }
    }

    @Test func aFolderListingDecodesAndListsOnlyFolders() throws {
        let json = #"{"path":"/Users/dani/code","entries":[{"name":"web-app","isDir":true,"isRepo":true},{"name":"notes.txt","isDir":false,"isRepo":false},{"name":"Scratch","isDir":true},{"name":"api10","isDir":true,"isRepo":true},{"name":"api9","isDir":true,"isRepo":true}],"truncated":true}"#
        let listing = try JSONDecoder().decode(FolderListing.self, from: Data(json.utf8))
        #expect(listing.path == "/Users/dani/code")
        #expect(listing.truncated)
        #expect(listing.folders().map(\.name) == ["api9", "api10", "Scratch", "web-app"])
        #expect(listing.folders().first { $0.name == "Scratch" }?.isRepo == false)
        #expect(listing.folders(matching: " API ").map(\.name) == ["api9", "api10"])
        #expect(RemoteDrive.decode(#"{"drives":[{"name":"Data (D:)","path":"D:\\"}]}"#) == [RemoteDrive(name: "Data (D:)", path: "D:\\")])
        #expect(RemoteDrive.decode("nonsense").isEmpty)
    }

    @Test func theProjectScreenGroupsByDistroAndSearchesNamesPathsAndRepositories() {
        let site = Project(id: "s", name: "game-site", branches: ["main"], path: "D:\\Git\\game-site")
        let engine = Project(
            id: "e", name: "engine", branches: ["main"], githubRepo: "acme/engine",
            computerID: "wsl", computerName: "Ubuntu (WSL)", path: "/home/dani/engine"
        )
        let tools = Project(id: "t", name: "tools", branches: ["main"], path: "D:\\Git\\tools")
        // The computer's own first, wherever they came in the list.
        let sections = ProjectPicking.sections([engine, site, tools])
        #expect(sections.map(\.title) == [nil, "Ubuntu (WSL)"])
        #expect(sections.map { $0.projects.map(\.id) } == [["s", "t"], ["e"]])
        #expect(ProjectPicking.sections([engine, site, tools], query: "ACME").map { $0.projects.map(\.id) } == [["e"]])
        #expect(ProjectPicking.sections([engine, site, tools], query: "git\\tools").map { $0.projects.map(\.id) } == [["t"]])
        #expect(ProjectPicking.sections([engine, site, tools], query: "nothing").isEmpty)

        #expect(ProjectPicking.detail(site) == "D:\\Git\\game-site")
        #expect(ProjectPicking.detail(engine) == "~/engine")
        #expect(ProjectPicking.detail(Project(id: "g", name: "x", branches: [], githubRepo: "acme/x")) == "acme/x")

        // A folder that is a project already, on the same computer only.
        #expect(ProjectPicking.project(at: "d:\\git\\tools\\", computerID: nil, in: [engine, site, tools])?.id == "t")
        #expect(ProjectPicking.project(at: "/home/dani/engine", computerID: "wsl", in: [engine, site, tools])?.id == "e")
        #expect(ProjectPicking.project(at: "/home/dani/engine", computerID: nil, in: [engine, site, tools]) == nil)
    }

    @Test func aRoundTripReadsInPlainDigits() {
        #expect(Formatting.latency(milliseconds: 6) == "6 ms")
        #expect(Formatting.latency(milliseconds: 999) == "999 ms")
        // Never "1.518 ms": that reads as a millisecond and a half.
        #expect(Formatting.latency(milliseconds: 1518) == "1.5 s")
        #expect(Formatting.latency(milliseconds: 2000) == "2 s")
        #expect(Formatting.latency(milliseconds: 1960) == "2 s")
        #expect(Formatting.latency(milliseconds: 12_345) == "12 s")
    }

    @Test func aPhoneAddsProjectsOnlyWhereItMayAndWhileTheComputerIsOn() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.addProjectBlocker(try #require(workspace.host("studio"))) == nil)
        #expect(workspace.addProjectBlocker(try #require(workspace.host("air")))?.contains("Workspace") == true)
        #expect(workspace.addProjectBlocker(try #require(workspace.host("build-box")))?.contains("offline") == true)
    }

    /// The scopes kept from pairing go stale: what the computer answers
    /// decides, both ways.
    @Test func theComputersAnswerOutranksTheScopesKeptFromPairing() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let air = try #require(workspace.host("air"))
        let place = try #require(ProjectPlace.places(air).first)
        // Refused: the computer's words become ours, and the answer is kept.
        await #expect(throws: ProjectError.notAllowed("Air")) { try await workspace.folders(place, path: nil) }
        #expect(workspace.projectAccess["air"] == false)
        #expect(workspace.addProjectBlocker(air) != nil)

        // Workspace was turned on for the phone on the computer since: a
        // later answer, while the kept scopes still lack it.
        workspace.projectAccess["air"] = true
        #expect(!air.scopes.contains(.workspace))
        #expect(workspace.addProjectBlocker(air) == nil)

        // And taken away on one that had it: the next call says so.
        let studio = try #require(workspace.hosts.firstIndex { $0.id == "studio" })
        #expect(workspace.addProjectBlocker(workspace.hosts[studio]) == nil)
        workspace.hosts[studio].scopes.removeAll { $0 == .workspace }
        await workspace.checkProjectAccess("studio")
        #expect(workspace.projectAccess["studio"] == false)
        #expect(workspace.addProjectBlocker(workspace.hosts[studio])?.contains("Workspace") == true)
        #expect(ProjectError.isRefusal(LiveError("forbidden: ListFolders needs the workspace scope")))
        #expect(!ProjectError.isRefusal(LiveError("No such folder.")))
    }

    @Test func theDemoBrowsesAddsAFolderOnceAndClonesARepository() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let studio = try #require(workspace.host("studio"))
        let place = try #require(ProjectPlace.places(studio).first)
        #expect(ProjectPlace.places(studio).count == 1)

        let home = try await workspace.folders(place, path: nil)
        #expect(home.path == "/Users/dani")
        let code = try await workspace.folders(place, path: RemotePath.join(home.path, "code"))
        #expect(code.folders().contains { $0.name == "playground" && $0.isRepo })

        let before = studio.projects.count
        let added = try await workspace.addProject(place, path: "/Users/dani/code/playground", isRepo: true)
        #expect(workspace.host("studio")?.projects.first { $0.id == added }?.name == "playground")
        // The same folder again is the same project, and one that is
        // listed already is itself.
        #expect(try await workspace.addProject(place, path: "/Users/dani/code/playground/", isRepo: true) == added)
        #expect(try await workspace.addProject(place, path: "/Users/dani/code/web-app", isRepo: true) == "web-app")
        #expect(workspace.host("studio")?.projects.count == before + 1)

        let source = try #require(CloneSource.parse("acme/mobile-shell"))
        let cloned = try await workspace.cloneProject(place, source: source, parent: "/Users/dani/Desktop")
        let project = try #require(workspace.host("studio")?.projects.first { $0.id == cloned })
        #expect(project.path == "/Users/dani/Desktop/mobile-shell")
        #expect(project.githubRepo == "acme/mobile-shell")
    }

    @Test func aWindowsComputerOffersItsDistroAndAnswersInItsOwnPaths() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, wslDistro: true)
        let pc = try #require(workspace.host("gaming-pc"))
        let places = ProjectPlace.places(pc)
        #expect(places.map(\.name) == ["Gaming PC", "Ubuntu (WSL)"])
        #expect(try await workspace.folders(places[0], path: nil).path == "C:\\Users\\dani")
        #expect(try await workspace.folders(places[1], path: nil).path == "/home/dani")
        #expect(await workspace.drives(places[0]).map(\.path) == ["C:\\", "D:\\"])
    }
}
