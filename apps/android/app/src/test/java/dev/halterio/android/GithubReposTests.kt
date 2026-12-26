package dev.halterio.android

import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoData
import dev.halterio.android.model.GithubChoice
import dev.halterio.android.model.GithubRepo
import dev.halterio.android.model.GithubRepoListing
import dev.halterio.android.model.GithubReposState
import dev.halterio.android.model.Harness
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Project
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.createRepoThread
import dev.halterio.android.model.loadGithubRepos
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

private fun demoResource(name: String): String? = File("../../ios/Halterio/Resources/Demo/$name").takeIf(File::exists)?.readText()

/**
 * The account's GitHub repositories in a Cloud session's project picker
 * (apps/web/src/ui/new-session/logic.test.ts, "GitHub repositories"). Mirrors
 * the iOS `GithubReposTests`.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class GithubReposTests {
    private val dispatcher = StandardTestDispatcher()
    private val opus = ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high")
    private val repos = listOf(
        GithubRepo("fennel/old", pushedAt = 1),
        GithubRepo("fennel/kestrel", pushedAt = 50),
        GithubRepo("fennel/heron", pushedAt = 30),
        GithubRepo("fennel/docs", pushedAt = 30),
    )
    private val kestrel = Project("k", "kestrel", listOf("main"), githubRepo = "Fennel/Kestrel")

    private fun demo(reachesCloud: Boolean = true): Workspace = DemoBackend.makeWorkspace(
        speed = 0.0, resource = ::demoResource, scope = CoroutineScope(dispatcher), signedIn = true, reachesCloud = reachesCloud,
    )

    @Test fun theSectionListsRepositoriesNoProjectCoversNewestPushFirst() {
        assertEquals(listOf("fennel/docs", "fennel/heron", "fennel/old"), GithubChoice.rows(repos, listOf(kestrel)).map { it.fullName })
        assertEquals(listOf("fennel/heron"), GithubChoice.rows(repos, listOf(kestrel), " HER ").map { it.fullName })
        assertEquals("fennel/kestrel", GithubChoice.rows(repos, emptyList()).first().fullName)
    }

    @Test fun aRepositoryChoiceRoundTripsAndFindsItsProject() {
        assertEquals("github:fennel/heron", GithubChoice.tag("fennel/heron"))
        assertEquals("fennel/heron", GithubChoice.repo("github:fennel/heron"))
        assertNull(GithubChoice.repo("kestrel"))
        assertNull(GithubChoice.repo(null))
        assertNull(GithubChoice.repo("github:"))
        assertEquals("k", GithubChoice.project("fennel/kestrel", listOf(kestrel))?.id)
        assertNull(GithubChoice.project("fennel/heron", listOf(kestrel)))
    }

    @Test fun mobileLinksReplyDecodes() {
        val ok = GithubRepoListing.decode("""{"status":"ok","repos":[{"fullName":"a/b","private":true,"pushedAt":5,"cloneUrl":"x"},{"fullName":"a/c"},{"name":"x"}]}""")
        assertEquals(GithubRepoListing.Ok(listOf(GithubRepo("a/b", isPrivate = true, pushedAt = 5), GithubRepo("a/c"))), ok)
        assertEquals(
            GithubRepoListing.NotConnected("Connect GitHub."),
            GithubRepoListing.decode("""{"status":"notConnected","message":"Connect GitHub."}"""),
        )
    }

    @Test fun signedInTheDemoListsRepositoriesAndClonesOneOnTheCloudComputer() {
        val workspace = demo()
        runBlocking { workspace.loadGithubRepos() }
        val listed = ((workspace.githubRepos as GithubReposState.Loaded).listing as GithubRepoListing.Ok).repos
        // `billing` is a project on the Cloud computer already.
        val cloud = workspace.host("cloud-1")!!
        assertEquals(listOf("acme/mobile-shell", "acme/infra"), GithubChoice.rows(listed, cloud.projects).map { it.fullName })

        val repo = listed.first { it.fullName == "acme/infra" }
        val id = workspace.createRepoThread("cloud-1", repo, null, opus, AccessMode.AcceptEdits, "Bump the base image")
        val thread = workspace.thread(id)!!
        assertEquals("cloud-1", thread.hostId)
        assertEquals("acme/infra", thread.project.githubRepo)
        assertEquals("infra", thread.project.name)
        assertEquals("Cloning acme/infra…", thread.activity)
    }

    @Test fun throughStudioARepositoryRunsOnACloudComputer() {
        val workspace = demo(reachesCloud = false)
        val repo = DemoData.githubRepos[1]
        val id = workspace.createRepoThread("studio", repo, null, opus, AccessMode.AcceptEdits, "Fix the splash screen")
        val thread = workspace.thread(id)!!
        assertTrue(thread.onCloudComputer)
        assertEquals(repo.fullName, thread.project.githubRepo)
    }

    @Test fun signingOutForgetsTheRepositories() {
        val workspace = demo()
        runBlocking { workspace.loadGithubRepos() }
        assertTrue(workspace.githubRepos is GithubReposState.Loaded)
        workspace.accountCloud = null
        assertEquals(GithubReposState.Idle, workspace.githubRepos)
        // Signed out, nothing is asked.
        runBlocking { workspace.loadGithubRepos() }
        assertEquals(GithubReposState.Idle, workspace.githubRepos)
    }
}
