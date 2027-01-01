package dev.halterio.android.model

import dev.halterio.android.link.bool
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import dev.halterio.android.link.str
import kotlinx.coroutines.delay
import kotlinx.serialization.json.JsonObject

// Adding a project from the phone (docs/design/mobile-app.md §4.5b):
// the project screen's rows, a computer's folders as it lists them
// (`ListFolders`, `ListDrives`), and what a typed clone address means. The
// computer may be a Mac, a Linux box or Windows: its paths are text here,
// never files of this phone. Port of the iOS `Model/ProjectAdding.swift`.

/** A path on a computer, in that computer's own notation. */
object RemotePath {
    private fun isSeparator(c: Char) = c == '/' || c == '\\'

    /** `D:\Git\app`, `\\wsl$\Ubuntu\home`: backslashes separate. */
    fun isWindows(path: String): Boolean {
        if (path.contains('\\')) return true
        return path.length >= 2 && path[1] == ':' && path[0].isLetter()
    }

    private fun separator(path: String): Char = if (isWindows(path)) '\\' else '/'

    /** Without the separators at its end; a root keeps its one (`/`, `D:\`). */
    fun trimmed(path: String): String {
        var out = path
        while (out.length > 1 && isSeparator(out.last())) {
            val root = out.length == 3 && out[1] == ':'
            if (root) break
            out = out.dropLast(1)
        }
        return out
    }

    private fun parts(path: String): List<String> = path.split('/', '\\').filter { it.isNotEmpty() }

    /** The folder's own name: `app` of `/code/app` and of `D:\Git\app`. A root is its own name. */
    fun name(path: String): String {
        val clean = trimmed(path)
        return parts(clean).lastOrNull() ?: clean
    }

    /** The folder above, or null at a root (`/`, `D:\`, `\\server\share`). */
    fun parent(path: String): String? {
        val clean = trimmed(path)
        val sep = separator(clean)
        if (clean.startsWith("\\\\")) {
            // `\\server\share` is the root of a network place.
            val parts = clean.drop(2).split('\\').filter { it.isNotEmpty() }
            if (parts.size <= 2) return null
            return "\\\\" + parts.dropLast(1).joinToString("\\")
        }
        val cut = clean.indexOfLast(::isSeparator)
        if (cut < 0) return null
        val head = clean.substring(0, cut)
        if (head.isEmpty()) return if (clean.length > 1) sep.toString() else null
        // `D:` alone means "the current folder of D": the root is `D:\`.
        if (head.length == 2 && head.last() == ':') return if (clean.length > 3) head + sep else null
        return head
    }

    fun join(path: String, name: String): String {
        val clean = trimmed(path)
        val sep = separator(clean).toString()
        return if (clean.endsWith(sep)) clean + name else clean + sep + name
    }

    /** The same folder, however it was written. Windows doesn't tell cases apart. */
    fun same(a: String, b: String): Boolean {
        val left = trimmed(a)
        val right = trimmed(b)
        if (isWindows(left) || isWindows(right)) {
            return left.replace('/', '\\').lowercase() == right.replace('/', '\\').lowercase()
        }
        return left == right
    }

    /**
     * The home folder a path is under, read off its shape (`/Users/x`,
     * `/home/x`, `C:\Users\x`), for shortening a path before the computer
     * said where home is.
     */
    fun homeGuess(path: String): String? {
        val parts = parts(path)
        if (isWindows(path)) {
            if (parts.size < 3 || !parts[0].endsWith(":") || parts[1].lowercase() != "users") return null
            return parts[0] + "\\" + parts[1] + "\\" + parts[2]
        }
        if (!path.startsWith("/") || parts.size < 2 || (parts[0] != "Users" && parts[0] != "home")) return null
        return "/" + parts[0] + "/" + parts[1]
    }

    /** `~/code/app` when it is under `home`, the path itself otherwise. */
    fun short(path: String, home: String?): String {
        val clean = trimmed(path)
        val base = home?.let(::trimmed)
        if (base == null || base.length <= 1) return clean
        if (same(clean, base)) return "~"
        val sep = separator(base)
        val prefix = base + sep
        if (clean.length <= prefix.length || !same(clean.take(prefix.length), prefix)) return clean
        return "~" + sep + clean.drop(prefix.length)
    }
}

/** One level of a computer's folders (`ListFolders`). */
data class FolderListing(
    /** The folder listed, absolute. */
    val path: String,
    val entries: List<Entry>,
    /** The computer stopped at its cap: there are more. */
    val truncated: Boolean = false,
) {
    data class Entry(val name: String, val isDir: Boolean = true, val isRepo: Boolean = false)

    /** The folders to show: no files, repositories and plain folders together by name, matching `query`. */
    fun folders(matching: String = ""): List<Entry> {
        val q = matching.trim().lowercase()
        return entries
            .filter { it.isDir && (q.isEmpty() || it.name.lowercase().contains(q)) }
            .sortedWith { a, b -> naturalCompare(a.name, b.name) }
    }

    companion object {
        /** The computer's reply; null when it isn't one. A field left out reads as false, like the engine's defaults. */
        fun decode(json: String): FolderListing? {
            val o = runCatching { parseJson(json) }.getOrNull() as? JsonObject ?: return null
            val path = o.str("path") ?: return null
            val entries = o.objects("entries").mapNotNull { entry ->
                entry.str("name")?.let { Entry(it, entry.bool("isDir", false), entry.bool("isRepo", false)) }
            }
            return FolderListing(path, entries, o.bool("truncated", false))
        }

        /** Names as a file browser orders them: case put aside, `file2` before `file10`. */
        internal fun naturalCompare(a: String, b: String): Int {
            var i = 0
            var j = 0
            while (i < a.length && j < b.length) {
                if (a[i].isDigit() && b[j].isDigit()) {
                    val endA = (i until a.length).firstOrNull { !a[it].isDigit() } ?: a.length
                    val endB = (j until b.length).firstOrNull { !b[it].isDigit() } ?: b.length
                    val left = a.substring(i, endA).trimStart('0')
                    val right = b.substring(j, endB).trimStart('0')
                    if (left.length != right.length) return left.length.compareTo(right.length)
                    left.compareTo(right).let { if (it != 0) return it }
                    i = endA
                    j = endB
                } else {
                    val order = a[i].lowercaseChar().compareTo(b[j].lowercaseChar())
                    if (order != 0) return order
                    i++
                    j++
                }
            }
            (a.length - i).compareTo(b.length - j).let { if (it != 0) return it }
            return a.compareTo(b)
        }
    }
}

/** A place to start browsing from besides home: a drive or a volume (`ListDrives`). */
data class RemoteDrive(val name: String, val path: String) {
    companion object {
        fun decode(json: String): List<RemoteDrive> {
            val o = runCatching { parseJson(json) }.getOrNull() as? JsonObject ?: return emptyList()
            return o.objects("drives").mapNotNull { drive ->
                val path = drive.str("path") ?: return@mapNotNull null
                RemoteDrive(drive.str("name") ?: path, path)
            }
        }
    }
}

/** What a typed clone address means. */
data class CloneSource(
    /** What `git clone` gets. */
    val url: String,
    /** What the screens call it: `owner/name` on GitHub, else the repository's name. */
    val label: String,
    /** The folder name the clone lands in. */
    val name: String,
) {
    companion object {
        /**
         * `owner/name`, a github.com link without its scheme, or any address
         * git takes (`https://…`, `ssh://…`, `git@host:path`). null for anything
         * else, so the button stays off instead of sending git a guess.
         */
        fun parse(text: String): CloneSource? {
            val input = text.trim()
            if (input.isEmpty() || input.any { it.isWhitespace() }) return null
            val bare = input.removeSuffix("/")

            fun repoName(path: String): String? =
                path.split('/', ':').lastOrNull { it.isNotEmpty() }?.removeSuffix(".git")?.takeIf { it.isNotEmpty() }

            fun github(path: String): CloneSource? {
                val parts = path.split('/').filter { it.isNotEmpty() }
                if (parts.size != 2 || !parts.all(::isSlug)) return null
                val name = parts[1].removeSuffix(".git")
                if (name.isEmpty()) return null
                return CloneSource("https://github.com/${parts[0]}/$name.git", "${parts[0]}/$name", name)
            }

            val lower = bare.lowercase()
            for (scheme in listOf("https://", "http://", "ssh://", "git://")) {
                if (!lower.startsWith(scheme)) continue
                val rest = bare.drop(scheme.length)
                val slash = rest.indexOf('/')
                if (slash < 0 || slash + 1 >= rest.length) return null
                val host = rest.substring(0, slash).split('@').lastOrNull { it.isNotEmpty() }?.lowercase().orEmpty()
                val path = rest.substring(slash + 1)
                if ((host == "github.com" || host == "www.github.com") && scheme.startsWith("http")) github(path)?.let { return it }
                val name = repoName(path) ?: return null
                return CloneSource(bare, name, name)
            }
            // `git@github.com:owner/name.git`
            val at = bare.indexOf('@')
            val colon = if (at >= 0) bare.indexOf(':', at) else -1
            if (at >= 0 && colon >= 0 && !bare.contains("://")) {
                val path = bare.substring(colon + 1)
                val name = path.takeIf { it.isNotEmpty() }?.let(::repoName) ?: return null
                val host = bare.substring(at + 1, colon).lowercase()
                return CloneSource(bare, if (host == "github.com") path.removeSuffix(".git") else name, name)
            }
            if (lower.startsWith("github.com/")) return github(bare.drop("github.com/".length))
            return github(bare)
        }

        private fun isSlug(part: String): Boolean =
            part.isNotEmpty() && part != "." && part != ".." && part.all { it.isLetterOrDigit() || it in "-_." }
    }
}

/** The project screen's rows. */
object ProjectPicking {
    /** One titled group of projects: the computer's own (no title), then each WSL distro's under its name. */
    data class Section(
        /** The distro's device id; null for the computer's own. */
        val computerId: String?,
        val title: String?,
        val projects: List<Project>,
    )

    fun matches(project: Project, query: String): Boolean {
        val q = query.trim().lowercase()
        if (q.isEmpty()) return true
        return project.name.lowercase().contains(q) ||
            project.path?.lowercase()?.contains(q) == true ||
            project.githubRepo?.lowercase()?.contains(q) == true
    }

    /**
     * The computer's projects in the order it lists them, grouped by where
     * they are, matching `query`. Groups left empty are dropped.
     */
    fun sections(projects: List<Project>, query: String = ""): List<Section> {
        val sections = mutableListOf<Section>()
        for (project in projects) {
            if (!matches(project, query)) continue
            val at = sections.indexOfFirst { it.computerId == project.computerId }
            if (at >= 0) {
                sections[at] = sections[at].copy(projects = sections[at].projects + project)
            } else {
                sections += Section(project.computerId, project.computerName, listOf(project))
            }
        }
        // The computer's own first, whatever came first in the list.
        return sections.filter { it.computerId == null } + sections.filter { it.computerId != null }
    }

    /** The project already at `path` on `computerId` (null: the computer itself), so a folder isn't added twice. */
    fun project(at: String, computerId: String?, projects: List<Project>): Project? =
        projects.firstOrNull { it.computerId == computerId && it.path?.let { path -> RemotePath.same(path, at) } == true }

    /** What the row says under a project's name: where it is, shortened. */
    fun detail(project: Project, home: String? = null): String? {
        val path = project.path
        if (!path.isNullOrEmpty()) return RemotePath.short(path, home ?: RemotePath.homeGuess(path))
        return project.githubRepo
    }
}

/** Where a new project goes: a computer, or a WSL distro it relays. */
data class ProjectPlace(
    val hostId: String,
    /** The distro's device id; null for the computer itself. */
    val computerId: String?,
    val name: String,
) {
    val id: String get() = computerId ?: hostId

    companion object {
        /** The computer first, then its distros. */
        fun places(host: Host): List<ProjectPlace> =
            listOf(ProjectPlace(host.id, null, host.name)) + host.distros.map { ProjectPlace(host.id, it.id, it.name) }
    }
}

/** What adding a project can fail with besides the computer's own words. */
object ProjectErrors {
    fun notAllowed(name: String) =
        "This device isn’t allowed to change projects on $name. Turn on Workspace for it there: Settings → Remote access."

    fun unreachable(name: String) = "Couldn’t reach $name."

    /** The computer refused for want of the `workspace` scope ("forbidden: ListFolders needs the workspace scope"). */
    fun isRefusal(error: Throwable): Boolean = error.message?.contains("needs the workspace scope") == true
}

/**
 * Why this phone can't add a project on `host`, or null when it can: the
 * computer is away, or it doesn't let the phone change its folders. The
 * computer's last answer counts over the scopes kept from pairing, which go
 * stale when they are changed there.
 */
fun Workspace.addProjectBlocker(host: Host): String? {
    if (!host.link.isOnline) return "${host.name} is offline. Projects are added while it’s connected."
    val allowed = confirmedScope(host, Scope.Workspace) ?: (Scope.Workspace in host.scopes)
    return if (allowed) null else ProjectErrors.notAllowed(host.name)
}

/** Ask the computer whether this phone may add projects now (one folder listing). Add project asks when it opens. */
suspend fun Workspace.checkProjectAccess(hostId: String) {
    val host = host(hostId)?.takeIf { it.link.isOnline } ?: return
    if (host.scopeSource == ScopeSource.Host) return
    try {
        folders(ProjectPlace(host.id, null, host.name), null)
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        // `folders` kept the answer.
    }
}

suspend fun Workspace.folders(place: ProjectPlace, path: String?): FolderListing =
    answered(place) { it.folders(place.hostId, place.computerId, path, this) }

suspend fun Workspace.drives(place: ProjectPlace): List<RemoteDrive> {
    val backend = backend ?: return emptyList()
    return try {
        backend.drives(place.hostId, place.computerId, this)
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        emptyList()
    }
}

/** Make the folder at `path` a project there. The project's id, once the computer lists it. */
suspend fun Workspace.addProject(place: ProjectPlace, path: String, isRepo: Boolean): String {
    host(place.hostId)?.let { host -> ProjectPicking.project(path, place.computerId, host.projects)?.let { return it.id } }
    val id = answered(place) { it.addProject(place.hostId, place.computerId, path, isRepo, this) }
    listed(id, place.hostId)
    return id
}

/** Clone `source` there (into `parent`, or the computer's own folder for clones), then make it a project. */
suspend fun Workspace.cloneProject(place: ProjectPlace, source: CloneSource, parent: String?): String {
    val id = answered(place) { it.cloneProject(place.hostId, place.computerId, source.url, parent, this) }
    listed(id, place.hostId)
    return id
}

/**
 * Run a call that needs `workspace`, and keep what the computer's answer says
 * about it: any answer but a refusal means it is granted.
 */
private suspend fun <T> Workspace.answered(place: ProjectPlace, call: suspend (WorkspaceBackend) -> T): T {
    val name = host(place.hostId)?.name ?: place.name
    val backend = backend ?: throw WorkspaceException(ProjectErrors.unreachable(name))
    try {
        val value = call(backend)
        if (projectAccess[place.hostId] != true) projectAccess = projectAccess + (place.hostId to true)
        return value
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        if (!ProjectErrors.isRefusal(error)) throw error
        projectAccess = projectAccess + (place.hostId to false)
        throw WorkspaceException(ProjectErrors.notAllowed(name))
    }
}

/** Wait (a few seconds at most) until the computer's list has the project, so the screen that picks it finds it. */
private suspend fun Workspace.listed(projectId: String, hostId: String) {
    repeat(40) {
        if (host(hostId)?.projects?.any { it.id == projectId } == true) return
        delay(150)
    }
}
