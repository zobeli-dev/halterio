package dev.halterio.android.model

import dev.halterio.android.link.bool
import dev.halterio.android.link.long
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import dev.halterio.android.link.str
import kotlinx.serialization.json.JsonObject

// The signed-in account's GitHub repositories in the new-session project
// picker on a Cloud computer (the web's new-session/logic.ts, PR #216): a
// repository no project covers yet is a choice of its own, and the session
// clones it on the Cloud computer. Port of the iOS `Model/GithubRepos.swift`.

/** One repository the account's GitHub connection reaches. */
data class GithubRepo(
    val fullName: String,
    val defaultBranch: String = "main",
    val isPrivate: Boolean = false,
    /** Unix ms of the last push. */
    val pushedAt: Long = 0,
) {
    /** The repository's name without its owner. */
    val name: String get() = fullName.substringAfterLast('/')

    companion object {
        fun decode(o: JsonObject): GithubRepo? = o.str("fullName")?.takeIf { it.isNotEmpty() }?.let {
            GithubRepo(it, o.str("defaultBranch")?.takeIf(String::isNotEmpty) ?: "main", o.bool("private", false), o.long("pushedAt") ?: 0)
        }
    }
}

/** What the account's GitHub connection answered. */
sealed interface GithubRepoListing {
    data class Ok(val repos: List<GithubRepo>) : GithubRepoListing

    /** No GitHub connection (or one to reconnect): the sentence to show. */
    data class NotConnected(val message: String) : GithubRepoListing

    companion object {
        /** mobile-link's `Account.githubRepos` reply. */
        fun decode(json: String): GithubRepoListing {
            val o = parseJson(json) as? JsonObject ?: return Ok(emptyList())
            if (o.str("status") == "notConnected") return NotConnected(o.str("message") ?: "GitHub isn’t connected for Cloud.")
            return Ok(o.objects("repos").mapNotNull(GithubRepo::decode))
        }
    }
}

/** The picker's GitHub section, as last asked. */
sealed interface GithubReposState {
    data object Idle : GithubReposState
    data object Loading : GithubReposState
    data class Loaded(val listing: GithubRepoListing) : GithubReposState
    data class Failed(val message: String) : GithubReposState
}

/** The project picker's GitHub rows and choices. */
object GithubChoice {
    /** The picked project id for a repository that is no project yet. */
    const val PREFIX = "github:"

    fun tag(fullName: String): String = PREFIX + fullName

    /** The repository a choice stands for, or null for a project (or none). */
    fun repo(choice: String?): String? = choice?.takeIf { it.startsWith(PREFIX) }?.removePrefix(PREFIX)?.takeIf { it.isNotEmpty() }

    /** The project that already covers `fullName` (case-insensitive), if any. */
    fun project(fullName: String, projects: List<Project>): Project? =
        projects.firstOrNull { it.githubRepo?.equals(fullName, ignoreCase = true) == true }

    /** The GitHub section: repositories no project covers yet, newest push first, matching `query`. */
    fun rows(repos: List<GithubRepo>, projects: List<Project>, query: String = ""): List<GithubRepo> {
        val covered = projects.mapNotNull { it.githubRepo?.lowercase() }.toSet()
        val q = query.trim().lowercase()
        return repos
            .filter { it.fullName.lowercase() !in covered && (q.isEmpty() || it.fullName.lowercase().contains(q)) }
            .sortedWith(compareByDescending<GithubRepo> { it.pushedAt }.thenBy { it.fullName })
    }

    /** The project a session on `repo` is in until the Cloud computer's own row shows. */
    fun placeholderProject(repo: GithubRepo): Project =
        Project(tag(repo.fullName), repo.name, listOf(repo.defaultBranch), githubRepo = repo.fullName)
}

/** Ask for the account's GitHub repositories, unless they are known or on their way (`force`: again anyway). */
suspend fun Workspace.loadGithubRepos(force: Boolean = false) {
    val backend = backend ?: return
    if (!signedIn) return
    when (githubRepos) {
        GithubReposState.Loading -> return
        is GithubReposState.Loaded -> if (!force) return
        else -> Unit
    }
    githubRepos = GithubReposState.Loading
    githubRepos = try {
        GithubReposState.Loaded(backend.githubRepos(this))
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        githubRepos = GithubReposState.Idle
        throw cancelled
    } catch (failure: Exception) {
        GithubReposState.Failed(failure.message ?: "Try again in a moment.")
    }
}

/**
 * A new session on a GitHub repository no project covers: cloned on the Cloud
 * computer, then run in a fresh worktree of it. `hostId` is the Cloud computer
 * itself, or a computer that places it there (`computerId`: which one, null
 * for the default).
 */
fun Workspace.createRepoThread(
    hostId: String,
    repo: GithubRepo,
    computerId: String?,
    model: ModelChoice,
    access: AccessMode,
    prompt: String,
    staging: Staging? = null,
): String = backend?.createRepoThread(hostId, repo, computerId, model, access, prompt, this, staging) ?: ""
