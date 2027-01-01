package dev.halterio.android

import dev.halterio.android.link.WireSpace
import dev.halterio.android.model.CloneSource
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoProjects
import dev.halterio.android.model.FolderListing
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.Project
import dev.halterio.android.model.ProjectErrors
import dev.halterio.android.model.ProjectPicking
import dev.halterio.android.model.ProjectPlace
import dev.halterio.android.model.RemoteDrive
import dev.halterio.android.model.RemotePath
import dev.halterio.android.model.Scope
import dev.halterio.android.model.ScopeSource
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.WorkspaceException
import dev.halterio.android.model.addProject
import dev.halterio.android.model.addProjectBlocker
import dev.halterio.android.model.checkProjectAccess
import dev.halterio.android.model.cloneProject
import dev.halterio.android.model.drives
import dev.halterio.android.model.folders
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * Adding a project from the phone (docs/design/mobile-app.md §4.5b):
 * a computer's paths as text, what a typed clone address means, the project
 * screen's rows, and the computer's reply to `ListFolders`.
 */
class ProjectAddingTests {
    // MARK: paths

    @Test fun posixPaths() {
        assertFalse(RemotePath.isWindows("/Users/dani/code/web-app"))
        assertEquals("web-app", RemotePath.name("/Users/dani/code/web-app"))
        assertEquals("web-app", RemotePath.name("/Users/dani/code/web-app/"))
        assertEquals("/", RemotePath.name("/"))
        assertEquals("/Users/dani/code", RemotePath.parent("/Users/dani/code/web-app"))
        assertEquals("/Users/dani/code", RemotePath.parent("/Users/dani/code/web-app//"))
        assertEquals("/", RemotePath.parent("/Users"))
        assertNull(RemotePath.parent("/"))
        assertEquals("/Users/dani/code", RemotePath.join("/Users/dani", "code"))
        assertEquals("/Users/dani/code", RemotePath.join("/Users/dani/", "code"))
        assertEquals("/srv", RemotePath.join("/", "srv"))
        assertEquals("/srv/code", RemotePath.trimmed("/srv/code///"))
        assertEquals("/", RemotePath.trimmed("/"))
        assertTrue(RemotePath.same("/srv/code/", "/srv/code"))
        // A Mac or a Linux box tells cases apart.
        assertFalse(RemotePath.same("/srv/Code", "/srv/code"))
    }

    @Test fun windowsPaths() {
        assertTrue(RemotePath.isWindows("D:\\Git\\game-site"))
        assertTrue(RemotePath.isWindows("C:/Users/dani"))
        assertTrue(RemotePath.isWindows("\\\\wsl$\\Ubuntu\\home"))
        assertEquals("game-site", RemotePath.name("D:\\Git\\game-site"))
        assertEquals("game-site", RemotePath.name("D:\\Git\\game-site\\"))
        // A drive is named without its separator, as on iOS.
        assertEquals("D:", RemotePath.name("D:\\"))
        assertEquals("D:\\Git", RemotePath.parent("D:\\Git\\game-site"))
        assertEquals("D:\\", RemotePath.parent("D:\\Git"))
        assertNull(RemotePath.parent("D:\\"))
        assertEquals("D:\\Git\\app", RemotePath.join("D:\\Git", "app"))
        assertEquals("D:\\Git", RemotePath.join("D:\\", "Git"))
        // A drive's root keeps its separator.
        assertEquals("D:\\", RemotePath.trimmed("D:\\"))
        assertEquals("D:\\Git", RemotePath.trimmed("D:\\Git\\\\"))
        // Windows doesn't tell cases or slashes apart.
        assertTrue(RemotePath.same("d:\\git\\Game-Site", "D:/Git/game-site/"))
        assertFalse(RemotePath.same("D:\\Git\\a", "D:\\Git\\b"))
    }

    @Test fun networkPlacesStopAtTheirShare() {
        assertNull(RemotePath.parent("\\\\wsl$\\Ubuntu"))
        assertEquals("\\\\wsl$\\Ubuntu", RemotePath.parent("\\\\wsl$\\Ubuntu\\home"))
        assertEquals("\\\\wsl$\\Ubuntu\\home", RemotePath.parent("\\\\wsl$\\Ubuntu\\home\\dani"))
        assertEquals("dani", RemotePath.name("\\\\wsl$\\Ubuntu\\home\\dani"))
    }

    @Test fun pathsShortenUnderHome() {
        assertEquals("~/code/web-app", RemotePath.short("/Users/dani/code/web-app", "/Users/dani"))
        assertEquals("~", RemotePath.short("/Users/dani/", "/Users/dani"))
        assertEquals("/srv/code/api", RemotePath.short("/srv/code/api", "/Users/dani"))
        // `/Users/daniel` is not under `/Users/dani`.
        assertEquals("/Users/daniel/x", RemotePath.short("/Users/daniel/x", "/Users/dani"))
        assertEquals("~\\Git\\app", RemotePath.short("C:\\Users\\dani\\Git\\app", "c:\\users\\dani"))
        assertEquals("D:\\Git\\app", RemotePath.short("D:\\Git\\app", "C:\\Users\\dani"))
        assertEquals("/srv/code", RemotePath.short("/srv/code", null))
        // A home of `/` shortens nothing.
        assertEquals("/srv/code", RemotePath.short("/srv/code", "/"))
    }

    @Test fun homeIsReadOffAPathsShape() {
        assertEquals("/Users/dani", RemotePath.homeGuess("/Users/dani/code/web-app"))
        assertEquals("/home/halterio", RemotePath.homeGuess("/home/halterio/repos/billing"))
        assertEquals("C:\\Users\\dani", RemotePath.homeGuess("C:\\Users\\dani\\Git\\app"))
        assertNull(RemotePath.homeGuess("/srv/code/api"))
        assertNull(RemotePath.homeGuess("D:\\Git\\game-site"))
        assertNull(RemotePath.homeGuess("/Users"))
    }

    @Test fun aProjectWithoutANameIsItsFoldersOnWindowsToo() {
        fun space(path: String, name: String? = null) = WireSpace("s", "d", path, name, null, false)
        assertEquals("game-site", space("D:\\Git\\game-site").displayName)
        assertEquals("game-site", space("D:\\Git\\game-site\\").displayName)
        assertEquals("web-app", space("/Users/dani/code/web-app").displayName)
        assertEquals("Site", space("D:\\Git\\game-site", "Site").displayName)
        assertEquals("web-app", space("/Users/dani/code/web-app", "").displayName)
        assertEquals("D:", space("D:\\").displayName)
    }

    // MARK: clone addresses

    @Test fun cloneAddressesGitTakes() {
        assertEquals(
            CloneSource("https://github.com/acme/mobile-shell.git", "acme/mobile-shell", "mobile-shell"),
            CloneSource.parse("acme/mobile-shell"),
        )
        assertEquals(CloneSource.parse("acme/mobile-shell"), CloneSource.parse("  acme/mobile-shell.git \n"))
        assertEquals(CloneSource.parse("acme/mobile-shell"), CloneSource.parse("github.com/acme/mobile-shell"))
        assertEquals(CloneSource.parse("acme/mobile-shell"), CloneSource.parse("https://github.com/acme/mobile-shell/"))
        assertEquals(CloneSource.parse("acme/mobile-shell"), CloneSource.parse("https://www.github.com/acme/mobile-shell.git"))
        // A GitHub link to more than the repository is sent as written.
        assertEquals(
            CloneSource("https://github.com/acme/mobile-shell/tree/main", "main", "main"),
            CloneSource.parse("https://github.com/acme/mobile-shell/tree/main"),
        )
        assertEquals(
            CloneSource("git@github.com:acme/mobile-shell.git", "acme/mobile-shell", "mobile-shell"),
            CloneSource.parse("git@github.com:acme/mobile-shell.git"),
        )
        assertEquals(
            CloneSource("git@gitlab.example.com:team/tools/cli.git", "cli", "cli"),
            CloneSource.parse("git@gitlab.example.com:team/tools/cli.git"),
        )
        assertEquals(
            CloneSource("https://gitlab.example.com/team/cli.git", "cli", "cli"),
            CloneSource.parse("https://gitlab.example.com/team/cli.git"),
        )
        assertEquals(
            CloneSource("ssh://git@host.example:2222/srv/git/site.git", "site", "site"),
            CloneSource.parse("ssh://git@host.example:2222/srv/git/site.git"),
        )
        // ssh to GitHub stays ssh: the computer's key signs it, not a token.
        assertEquals("ssh://git@github.com/acme/mobile-shell.git", CloneSource.parse("ssh://git@github.com/acme/mobile-shell.git")?.url)
    }

    @Test fun whatIsntAnAddressLeavesTheButtonOff() {
        for (text in listOf(
            "", "   ", "mobile-shell", "acme/mobile shell", "acme/mobile-shell/extra", "acme/", "/mobile-shell",
            "acme/..", "acme/.git", "https://", "https://github.com", "https://github.com/", "git@github.com:",
            "ftp-ish text", "acme/mobile?shell",
        )) {
            assertNull("“$text”", CloneSource.parse(text))
        }
    }

    // MARK: the project screen's rows

    private fun project(id: String, path: String? = null, repo: String? = null, computer: String? = null, computerName: String? = null) =
        Project(id, id, listOf("main"), githubRepo = repo, computerId = computer, computerName = computerName, path = path)

    @Test fun projectsAreGroupedByWhereTheyAre() {
        val projects = listOf(
            project("engine", "/home/dani/engine", computer = "ubuntu", computerName = "Ubuntu"),
            project("site", "D:\\Git\\game-site"),
            project("dotfiles", "/home/dani/dotfiles", computer = "ubuntu", computerName = "Ubuntu"),
            project("tools", "D:\\Git\\tools"),
        )
        val sections = ProjectPicking.sections(projects)
        // The computer's own first, whatever came first; each group in the computer's order.
        assertEquals(listOf(null, "ubuntu"), sections.map { it.computerId })
        assertEquals(listOf(null, "Ubuntu"), sections.map { it.title })
        assertEquals(listOf("site", "tools"), sections[0].projects.map { it.id })
        assertEquals(listOf("engine", "dotfiles"), sections[1].projects.map { it.id })
        assertTrue(ProjectPicking.sections(emptyList()).isEmpty())
    }

    @Test fun searchReadsNamesPathsAndRepositories() {
        val projects = listOf(
            project("web-app", "/Users/dani/code/web-app", repo = "acme/web-app"),
            project("notes", "/Users/dani/notes"),
            project("engine", "/home/dani/engine", computer = "ubuntu", computerName = "Ubuntu"),
        )
        fun found(query: String) = ProjectPicking.sections(projects, query).flatMap { it.projects }.map { it.id }
        assertEquals(listOf("web-app", "notes", "engine"), found("  "))
        assertEquals(listOf("notes"), found("NOTES"))
        assertEquals(listOf("web-app"), found("/code/"))
        assertEquals(listOf("web-app"), found("acme"))
        assertEquals(emptyList<String>(), found("nothing-like-it"))
        // A group left empty is dropped, title and all.
        assertEquals(listOf<String?>("ubuntu"), ProjectPicking.sections(projects, "engine").map { it.computerId })
    }

    @Test fun aFolderThatIsAlreadyAProjectIsFound() {
        val projects = listOf(
            project("site", "D:\\Git\\game-site"),
            project("engine", "/home/dani/engine", computer = "ubuntu"),
            project("pathless"),
        )
        assertEquals("site", ProjectPicking.project("d:/git/game-site/", null, projects)?.id)
        assertEquals("engine", ProjectPicking.project("/home/dani/engine/", "ubuntu", projects)?.id)
        // The same path on the computer itself is another folder.
        assertNull(ProjectPicking.project("/home/dani/engine", null, projects))
        assertNull(ProjectPicking.project("D:\\Git\\other", null, projects))
    }

    @Test fun aRowSaysWhereItsProjectIs() {
        assertEquals("~/code/web-app", ProjectPicking.detail(project("a", "/Users/dani/code/web-app", repo = "acme/web-app")))
        assertEquals("/srv/code/api", ProjectPicking.detail(project("a", "/srv/code/api")))
        assertEquals("D:\\Git\\game-site", ProjectPicking.detail(project("a", "D:\\Git\\game-site")))
        assertEquals("~/repos/billing", ProjectPicking.detail(project("a", "/home/halterio/repos/billing"), "/home/halterio"))
        // No path (an older computer): the repository, or nothing.
        assertEquals("acme/web-app", ProjectPicking.detail(project("a", repo = "acme/web-app")))
        assertNull(ProjectPicking.detail(project("a")))
    }

    // MARK: the computer's folders

    @Test fun aFolderListingIsRead() {
        val listing = FolderListing.decode(
            """{"path":"/Users/dani/code","entries":[
                {"name":"web-app","isDir":true,"isRepo":true},
                {"name":"scratch","isDir":true},
                {"name":"notes.txt","isDir":false},
                {"isDir":true}
            ],"truncated":true}""",
        )!!
        assertEquals("/Users/dani/code", listing.path)
        assertTrue(listing.truncated)
        assertEquals(
            listOf(
                FolderListing.Entry("web-app", isDir = true, isRepo = true),
                FolderListing.Entry("scratch", isDir = true, isRepo = false),
                FolderListing.Entry("notes.txt", isDir = false, isRepo = false),
            ),
            listing.entries,
        )
        // Fields left out read as the engine's defaults.
        assertEquals(FolderListing("D:\\", emptyList(), false), FolderListing.decode("""{"path":"D:\\"}"""))
        assertNull(FolderListing.decode("""{"entries":[]}"""))
        assertNull(FolderListing.decode("not json"))
        assertNull(FolderListing.decode("[]"))
    }

    @Test fun foldersAreShownByNameWithoutFiles() {
        val listing = FolderListing(
            "/code",
            listOf(
                FolderListing.Entry("web10"), FolderListing.Entry("Zeta"), FolderListing.Entry("web2", isRepo = true),
                FolderListing.Entry("alpha"), FolderListing.Entry("README.md", isDir = false), FolderListing.Entry("Beta"),
            ),
        )
        // Case put aside, `web2` before `web10`, repositories among the rest.
        assertEquals(listOf("alpha", "Beta", "web2", "web10", "Zeta"), listing.folders().map { it.name })
        assertEquals(listOf("web2", "web10"), listing.folders(" WEB ").map { it.name })
        assertTrue(listing.folders("readme").isEmpty())
    }

    @Test fun drivesAreRead() {
        assertEquals(
            listOf(RemoteDrive("Windows (C:)", "C:\\"), RemoteDrive("D:\\", "D:\\")),
            RemoteDrive.decode("""{"drives":[{"name":"Windows (C:)","path":"C:\\"},{"path":"D:\\"},{"name":"no path"}]}"""),
        )
        assertTrue(RemoteDrive.decode("{}").isEmpty())
        assertTrue(RemoteDrive.decode("nope").isEmpty())
    }

    // MARK: status lines

    @Test fun aRoundTripReadsShort() {
        assertEquals("0 ms", Formatting.latency(0))
        assertEquals("0 ms", Formatting.latency(-4))
        assertEquals("18 ms", Formatting.latency(18))
        assertEquals("999 ms", Formatting.latency(999))
        assertEquals("1 s", Formatting.latency(1000))
        assertEquals("1.2 s", Formatting.latency(1240))
        assertEquals("1.3 s", Formatting.latency(1250))
        assertEquals("2 s", Formatting.latency(1960))
        assertEquals("9.9 s", Formatting.latency(9940))
        // Past ten seconds a tenth says nothing.
        assertEquals("10 s", Formatting.latency(10_040))
        assertEquals("12 s", Formatting.latency(12_400))
    }
}

/** The demo's folders and its add-project calls, through the workspace the screens use. */
@OptIn(ExperimentalCoroutinesApi::class)
class ProjectAddingDemoTests {
    private val dispatcher = StandardTestDispatcher()
    private fun demo(signedIn: Boolean = false, wslDistro: Boolean = false): Workspace =
        DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(dispatcher), signedIn = signedIn, wslDistro = wslDistro)

    private fun place(workspace: Workspace, hostId: String, computerId: String? = null): ProjectPlace =
        ProjectPlace.places(workspace.host(hostId)!!).first { it.computerId == computerId }

    @Test fun theDemosProjectsSayWhereTheyAre() {
        val workspace = demo(signedIn = true, wslDistro = true)
        assertEquals("/Users/dani/code/web-app", workspace.host("studio")!!.projects.first { it.id == "web-app" }.path)
        assertEquals("D:\\Git\\game-site", workspace.host("gaming-pc")!!.projects.first { it.id == "pc-site" }.path)
        assertEquals("/home/halterio/repos/billing", workspace.host("cloud-1")!!.projects.first { it.id == "billing" }.path)
        // A Windows computer's projects, then its distro's.
        val sections = ProjectPicking.sections(workspace.host("gaming-pc")!!.projects)
        assertEquals(2, sections.size)
        assertNull(sections[0].computerId)
        assertNotNull(sections[1].computerId)
        assertEquals(listOf("wsl-engine", "wsl-dotfiles"), sections[1].projects.map { it.id })
    }

    @Test fun onlyAComputerThatAllowsItTakesProjects() {
        val workspace = demo()
        assertNull(workspace.addProjectBlocker(workspace.host("studio")!!))
        // Air is paired without Workspace.
        assertEquals(
            "This device isn’t allowed to change projects on ${workspace.host("air")!!.name}. Turn on Workspace for it there: Settings → Remote access.",
            workspace.addProjectBlocker(workspace.host("air")!!),
        )
        val away = workspace.hosts.first { !it.link.isOnline }
        assertEquals("${away.name} is offline. Projects are added while it’s connected.", workspace.addProjectBlocker(away))
    }

    /** The scopes kept from pairing go stale: what the computer answers decides, both ways. */
    @Test fun theComputersAnswerOutranksTheScopesKeptFromPairing() = runBlocking {
        val workspace = demo()
        val air = workspace.host("air")!!
        val place = ProjectPlace.places(air).first()
        // Refused: the computer's words become ours, and the answer is kept.
        try {
            workspace.folders(place, null)
            fail("Air has no Workspace scope")
        } catch (error: WorkspaceException) {
            assertEquals(ProjectErrors.notAllowed("Air"), error.message)
        }
        assertEquals(false, workspace.projectAccess["air"])
        assertNotNull(workspace.addProjectBlocker(air))

        // Workspace was turned on for the phone on the computer since: a later answer, while the kept scopes still lack it.
        workspace.projectAccess = workspace.projectAccess + ("air" to true)
        assertFalse(Scope.Workspace in air.scopes)
        assertNull(workspace.addProjectBlocker(air))

        // And taken away on one that had it: the next call says so.
        assertNull(workspace.addProjectBlocker(workspace.host("studio")!!))
        workspace.hosts = workspace.hosts.map { if (it.id == "studio") it.copy(scopes = it.scopes - Scope.Workspace) else it }
        workspace.checkProjectAccess("studio")
        assertEquals(false, workspace.projectAccess["studio"])
        assertTrue(workspace.addProjectBlocker(workspace.host("studio")!!)!!.contains("Workspace"))
        assertTrue(ProjectErrors.isRefusal(Exception("forbidden: ListFolders needs the workspace scope")))
        assertFalse(ProjectErrors.isRefusal(Exception("No such folder.")))
    }

    @Test fun aReportedGrantSupersedesFolderProbesFromPreviousConnections() = runBlocking {
        val workspace = demo()
        val air = workspace.host("air")!!.copy(scopeSource = ScopeSource.Host, scopes = emptyList())
        workspace.hosts = listOf(air)
        workspace.projectAccess = mapOf(air.id to true)
        assertNotNull(workspace.addProjectBlocker(air))
        workspace.checkProjectAccess(air.id)
        assertEquals(true, workspace.projectAccess[air.id]) // Did not ask ListFolders again.
        workspace.projectAccess = mapOf(air.id to false)
        assertNull(workspace.addProjectBlocker(air.copy(scopes = listOf(Scope.Workspace))))
    }

    @Test fun aPlaceIsTheComputerOrOneOfItsDistros() {
        val workspace = demo(wslDistro = true)
        assertEquals(listOf(ProjectPlace("studio", null, workspace.host("studio")!!.name)), ProjectPlace.places(workspace.host("studio")!!))
        val pc = workspace.host("gaming-pc")!!
        val places = ProjectPlace.places(pc)
        assertEquals(listOf<String?>(null) + pc.distros.map { it.id }, places.map { it.computerId })
        assertEquals("gaming-pc", places[0].id)
        assertEquals(pc.distros[0].id, places[1].id)
    }

    @Test fun theDemoListsFoldersInTheComputersNotation() = runBlocking {
        val workspace = demo(wslDistro = true)
        val studio = place(workspace, "studio")
        val home = workspace.folders(studio, null)
        assertEquals("/Users/dani", home.path)
        assertEquals(listOf("code", "Desktop", "Documents", "Downloads", "Pictures"), home.folders().map { it.name })
        val code = workspace.folders(studio, "/Users/dani/code/")
        assertEquals("/Users/dani/code", code.path)
        assertTrue(code.folders().first { it.name == "web-app" }.isRepo)
        assertFalse(code.folders().first { it.name == "scratch" }.isRepo)
        // Up from home leads back down to it.
        assertEquals(listOf("dani"), workspace.folders(studio, "/Users").folders().map { it.name })
        assertEquals(listOf("Users"), workspace.folders(studio, "/").folders().map { it.name })
        assertEquals(listOf(RemoteDrive("System", "/")), workspace.drives(studio))

        // Windows answers in its own notation; its distro in POSIX.
        val pc = place(workspace, "gaming-pc")
        assertEquals("C:\\Users\\dani", workspace.folders(pc, null).path)
        assertEquals(listOf("C:\\", "D:\\"), workspace.drives(pc).map { it.path })
        assertEquals(listOf("Users"), workspace.folders(pc, "C:\\").folders().map { it.name })
        val distro = place(workspace, "gaming-pc", workspace.host("gaming-pc")!!.distros[0].id)
        assertEquals("/home/dani", workspace.folders(distro, null).path)
        assertEquals(listOf(RemoteDrive("System", "/")), workspace.drives(distro))
    }

    @Test fun addingAFolderMakesItAProjectOnce() = runBlocking {
        val workspace = demo()
        val studio = place(workspace, "studio")
        val before = workspace.host("studio")!!.projects.size
        val id = workspace.addProject(studio, "/Users/dani/code/playground", isRepo = true)
        val added = workspace.host("studio")!!.projects.last()
        assertEquals(id, added.id)
        assertEquals("playground", added.name)
        assertEquals("/Users/dani/code/playground", added.path)
        assertNull(added.computerId)
        // Again, however the path is written: the project it already is.
        assertEquals(id, workspace.addProject(studio, "/Users/dani/code/playground/", isRepo = true))
        assertEquals(before + 1, workspace.host("studio")!!.projects.size)
        // A folder that was a project all along is picked, not added.
        assertEquals("web-app", workspace.addProject(studio, "/Users/dani/code/web-app", isRepo = true))
        assertEquals(before + 1, workspace.host("studio")!!.projects.size)
    }

    @Test fun addingOnADistroPutsTheProjectUnderIt() = runBlocking {
        val workspace = demo(wslDistro = true)
        val distro = workspace.host("gaming-pc")!!.distros[0]
        val id = workspace.addProject(place(workspace, "gaming-pc", distro.id), "/home/dani/code/api", isRepo = true)
        val added = workspace.host("gaming-pc")!!.projects.first { it.id == id }
        assertEquals(distro.id, added.computerId)
        assertEquals(distro.name, added.computerName)
        assertEquals(id, ProjectPicking.sections(workspace.host("gaming-pc")!!.projects).first { it.computerId == distro.id }.projects.last().id)
    }

    @Test fun aCloneLandsWhereItWasSentAndKeepsItsRepository() = runBlocking {
        val workspace = demo()
        val studio = place(workspace, "studio")
        // No folder chosen: the computer's own place for clones.
        val id = workspace.cloneProject(studio, CloneSource.parse("acme/mobile-shell")!!, null)
        val cloned = workspace.host("studio")!!.projects.first { it.id == id }
        assertEquals("mobile-shell", cloned.name)
        assertEquals("/Users/dani/code/mobile-shell", cloned.path)
        assertEquals("acme/mobile-shell", cloned.githubRepo)

        val elsewhere = workspace.cloneProject(studio, CloneSource.parse("https://gitlab.example.com/team/cli.git")!!, "/Users/dani/Documents")
        val other = workspace.host("studio")!!.projects.first { it.id == elsewhere }
        assertEquals("/Users/dani/Documents/cli", other.path)
        // Not GitHub's: no repository to open pull requests on.
        assertNull(other.githubRepo)
    }

    @Test fun aCloneGitCantReadSaysSo() {
        val workspace = demo()
        try {
            DemoProjects.clone("studio", null, "not an address", null, workspace)
            fail("the clone should have failed")
        } catch (error: WorkspaceException) {
            assertEquals("git couldn’t read that address.", error.message)
        }
    }
}
