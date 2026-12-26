package dev.halterio.android.model

/**
 * The demo's folders and its add-project calls: a small scripted tree per kind
 * of computer, so the project screens can be shown and tested without one.
 * Port of the iOS `Model/DemoProjects.swift`.
 */
object DemoProjects {
    /** Home on a demo computer: Windows computers answer in their own notation, a WSL distro and everything else in POSIX. */
    fun home(host: Host?, computerId: String?): String = when {
        computerId != null -> "/home/dani"
        host?.platform == "Windows" -> "C:\\Users\\dani"
        host?.kind == HostKind.Cloud -> "/home/halterio"
        else -> "/Users/dani"
    }

    /** `path`'s folders in the demo tree: `code` holds repositories, the rest are plain. */
    fun folders(path: String, home: String): List<FolderListing.Entry> {
        val code = listOf("web-app", "halterio", "docs-site", "playground", "design-tokens", "api")
        if (RemotePath.same(path, home)) {
            return listOf("code", "Desktop", "Documents", "Downloads", "Pictures").map { FolderListing.Entry(it) }
        }
        if (RemotePath.same(path, RemotePath.join(home, "code"))) {
            return code.map { FolderListing.Entry(it, isRepo = true) } + FolderListing.Entry("scratch")
        }
        val parent = RemotePath.parent(path)
        if (parent != null && RemotePath.same(parent, RemotePath.join(home, "code"))) {
            return listOf("docs", "scripts", "src").map { FolderListing.Entry(it) }
        }
        if (parent == null) {
            // A root: the way down to home.
            val first = home.split('/', '\\').filter { it.isNotEmpty() }.drop(if (RemotePath.isWindows(home)) 1 else 0).firstOrNull()
            return listOfNotNull(first?.let { FolderListing.Entry(it) })
        }
        val above = RemotePath.parent(home)
        if (above != null && RemotePath.same(path, above)) return listOf(FolderListing.Entry(RemotePath.name(home)))
        return emptyList()
    }

    fun listing(host: Host?, computerId: String?, path: String?): FolderListing {
        val home = home(host, computerId)
        val target = path?.let(RemotePath::trimmed) ?: home
        return FolderListing(target, folders(target, home))
    }

    fun drives(host: Host?, computerId: String?): List<RemoteDrive> {
        if (computerId != null || host?.platform != "Windows") return listOf(RemoteDrive("System", "/"))
        return listOf(RemoteDrive("Windows (C:)", "C:\\"), RemoteDrive("Data (D:)", "D:\\"))
    }

    /** The folder joins the computer's projects, once. Its id. */
    fun add(hostId: String, computerId: String?, path: String, workspace: Workspace): String {
        val host = workspace.host(hostId) ?: throw WorkspaceException.notFound
        val id = "added-" + RemotePath.name(path).lowercase() + (computerId?.let { "-$it" } ?: "")
        if (host.projects.none { it.id == id }) {
            val project = Project(
                id, RemotePath.name(path), listOf("main"),
                computerId = computerId, computerName = host.distros.firstOrNull { it.id == computerId }?.name, path = path,
            )
            workspace.hosts = workspace.hosts.map { if (it.id == hostId) it.copy(projects = it.projects + project) else it }
        }
        return id
    }

    /** A clone lands in `parent`, or in `code` under home, and is a project of its GitHub repository when it has one. */
    fun clone(hostId: String, computerId: String?, url: String, parent: String?, workspace: Workspace): String {
        val source = CloneSource.parse(url) ?: throw WorkspaceException("git couldn’t read that address.")
        val home = home(workspace.host(hostId), computerId)
        val path = RemotePath.join(parent ?: RemotePath.join(home, "code"), source.name)
        val id = add(hostId, computerId, path, workspace)
        if (source.label.contains("/")) {
            workspace.hosts = workspace.hosts.map { host ->
                if (host.id != hostId) host else host.copy(projects = host.projects.map { if (it.id == id) it.copy(githubRepo = source.label) else it })
            }
        }
        return id
    }
}
