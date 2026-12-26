package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.AltRoute
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.FolderOff
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.Lock
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Storage
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.LocalPickerBack
import dev.halterio.android.design.Palette
import dev.halterio.android.design.PickerAccessory
import dev.halterio.android.design.PickerChips
import dev.halterio.android.design.PickerFooter
import dev.halterio.android.design.PickerHeader
import dev.halterio.android.design.PickerIconButton
import dev.halterio.android.design.PickerLabel
import dev.halterio.android.design.PickerLeading
import dev.halterio.android.design.PickerLine
import dev.halterio.android.design.PickerNote
import dev.halterio.android.design.PickerPages
import dev.halterio.android.design.PickerRow
import dev.halterio.android.design.PickerScreen
import dev.halterio.android.design.PickerSearchField
import dev.halterio.android.design.PickerSymbol
import dev.halterio.android.design.ProjectChip
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.CloneSource
import dev.halterio.android.model.FolderListing
import dev.halterio.android.model.GithubChoice
import dev.halterio.android.model.GithubRepoListing
import dev.halterio.android.model.GithubReposState
import dev.halterio.android.model.ProjectPicking
import dev.halterio.android.model.ProjectPlace
import dev.halterio.android.model.RemoteDrive
import dev.halterio.android.model.RemotePath
import dev.halterio.android.model.Scope
import dev.halterio.android.model.addProject
import dev.halterio.android.model.addProjectBlocker
import dev.halterio.android.model.checkProjectAccess
import dev.halterio.android.model.cloneProject
import dev.halterio.android.model.drives
import dev.halterio.android.model.folders
import dev.halterio.android.model.loadGithubRepos
import dev.halterio.android.model.signedIn
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch

// New session's project screen (docs/design/mobile-app.md §4.5b):
// the computer's projects with search, the account's GitHub repositories on a
// Cloud computer, and the way to add a project. It was a menu, which had no
// room for a path under a name, a search field or a way in to adding one.
// Port of the iOS `Screens/NewThread/ProjectPickerScreen.swift`.

/** The pages pushed inside the project screen. */
sealed interface ProjectRoute {
    data object Add : ProjectRoute
    data class Folders(val purpose: FolderPurpose) : ProjectRoute

    /** `prefill`: a repository picked from the GitHub list. */
    data class Clone(val prefill: String? = null) : ProjectRoute
    data object Github : ProjectRoute
}

/** What a folder is being picked for. */
enum class FolderPurpose {
    /** It becomes the project. */
    Project,

    /** A clone lands in it. */
    CloneDestination,
}

/** What the project screen's pages share while it is open. */
class ProjectFlow {
    var path by mutableStateOf(listOf<ProjectRoute>())

    /** Where a new project goes: the computer, or a WSL distro it relays. */
    var place by mutableStateOf<ProjectPlace?>(null)

    /** The folder a clone lands in; null: the computer's own folder for clones. */
    var cloneParent by mutableStateOf<String?>(null)

    /** Home there, once the computer said (`ListFolders` without a path). */
    var home by mutableStateOf<String?>(null)

    /** A project was picked or added: the screen closes on it. */
    var finish: (String) -> Unit = {}

    fun push(route: ProjectRoute) {
        path = path + route
    }

    /** Another place: its folders and home are its own. */
    fun choose(place: ProjectPlace) {
        this.place = place
        cloneParent = null
        home = null
    }
}

private val rowPadding = Modifier.padding(horizontal = 12.dp, vertical = 1.dp)

/**
 * The project screen: a page of its own on a phone, a dialog on a tablet.
 * `cloudRun`: Cloud is picked under Run on, so the session clones on a Cloud
 * computer, whatever computer places it there.
 */
@Composable
fun ProjectPickerScreen(
    hostId: String?,
    projectId: String?,
    cloudRun: Boolean,
    onHost: (String) -> Unit,
    onProject: (String?) -> Unit,
    onDismiss: () -> Unit,
) {
    PickerScreen(onDismiss) { close ->
        val flow = remember { ProjectFlow() }
        flow.finish = { id ->
            onProject(id)
            close()
        }
        PickerPages(
            flow.path, { flow.path = it },
            root = { ProjectList(flow, hostId, projectId, cloudRun, onHost) { onProject(it); close() } },
            page = { ProjectRoutePage(it, flow) },
        )
    }
}

@Composable
private fun ProjectList(
    flow: ProjectFlow,
    hostId: String?,
    projectId: String?,
    cloudRun: Boolean,
    onHost: (String) -> Unit,
    pick: (String?) -> Unit,
) {
    val app = LocalApp.current
    val workspace = app.workspace
    var query by rememberSaveable { mutableStateOf("") }
    val host = hostId?.let { workspace.host(it) }
    val onCloud = workspace.signedIn && (host?.isCloudComputer == true || cloudRun)
    val listedRepos = ((workspace.githubRepos as? GithubReposState.Loaded)?.listing as? GithubRepoListing.Ok)?.repos.orEmpty()
    val githubRows = if (onCloud) GithubChoice.rows(listedRepos, host?.projects.orEmpty(), query) else emptyList()
    val githubNote: String? = if (!onCloud) null else when (val state = workspace.githubRepos) {
        GithubReposState.Idle, GithubReposState.Loading -> "Loading your GitHub repositories…"
        is GithubReposState.Failed -> "Couldn’t load your GitHub repositories. ${state.message}"
        is GithubReposState.Loaded -> (state.listing as? GithubRepoListing.NotConnected)?.message
    }
    val searching = query.isNotBlank()
    val sections = ProjectPicking.sections(host?.projects.orEmpty(), query)

    fun add() {
        val target = host ?: return
        // Where the picked project is, when it's a distro's: new ones go beside it.
        val distro = target.projects.firstOrNull { it.id == projectId }?.computerId
        val places = ProjectPlace.places(target)
        flow.choose(places.firstOrNull { it.computerId == distro } ?: places.first())
        flow.push(ProjectRoute.Add)
    }

    LaunchedEffect(onCloud) {
        if (onCloud) workspace.loadGithubRepos()
    }
    LaunchedEffect(host?.id) {
        // Captures open it at a page.
        val route = app.demoProjectRoute
        if (host != null && route.isNotEmpty()) {
            app.demoProjectRoute = emptyList()
            add()
            flow.path = route
        }
    }

    Column(Modifier.fillMaxSize()) {
        PickerHeader("Project", host?.let { "On ${it.name}" }, PickerLeading.Close) {
            PickerIconButton(Icons.Rounded.Add, "Add project") { add() }
        }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(bottom = 20.dp)) {
            if (workspace.hosts.size > 1) {
                item(key = "computers") {
                    PickerChips(
                        workspace.hosts, selected = { it.id == hostId }, title = { it.name }, icon = { it.kindIcon },
                        modifier = Modifier.padding(top = 8.dp), dimmed = { !it.link.isOnline },
                    ) { onHost(it.id) }
                }
            }
            item(key = "search") {
                PickerSearchField("Search projects", query, { query = it }, Modifier.padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 6.dp))
            }
            if (!searching) {
                item(key = "none") {
                    PickerRow(
                        "No project", { pick(null) }, rowPadding, detail = "Runs in the computer’s home folder",
                        selected = projectId == null, accessory = PickerAccessory.Check,
                    ) { PickerSymbol(Icons.Rounded.FolderOff) }
                }
            }
            for (section in sections) {
                section.title?.let { title -> item(key = "label/${section.computerId}") { PickerLabel(title, Modifier.padding(horizontal = 12.dp)) } }
                items(section.projects, key = { "project/${it.id}" }) { project ->
                    PickerRow(
                        project.name, { pick(project.id) }, rowPadding,
                        detail = ProjectPicking.detail(project, flow.home), path = project.path != null,
                        selected = projectId == project.id, accessory = PickerAccessory.Check,
                    ) {
                        if (section.computerId == null) ProjectChip(project, 32.dp) else PickerSymbol(Icons.Rounded.Terminal)
                    }
                }
            }
            if (onCloud && (githubRows.isNotEmpty() || (githubNote != null && !searching))) {
                item(key = "label/github") { PickerLabel("GitHub", Modifier.padding(horizontal = 12.dp)) }
                items(githubRows, key = { "github/${it.fullName}" }) { repo ->
                    val tag = GithubChoice.tag(repo.fullName)
                    PickerRow(
                        repo.fullName, { pick(tag) }, rowPadding,
                        detail = if (repo.isPrivate) "Private · cloned when the session starts" else "Cloned when the session starts",
                        selected = projectId == tag, accessory = PickerAccessory.Check,
                    ) { PickerSymbol(if (repo.isPrivate) Icons.Rounded.Lock else Icons.Rounded.Code) }
                }
                if (githubNote != null && !searching) {
                    item(key = "github/note") { PickerLine(githubNote, Modifier.padding(horizontal = 12.dp, vertical = 10.dp)) }
                }
            }
            if (searching && sections.isEmpty() && githubRows.isEmpty()) {
                item(key = "nothing") {
                    PickerNote(
                        Icons.Rounded.Search, "No project matches “${query.trim()}”",
                        detail = host?.let { "Add it from a folder on ${it.name}, or clone it." },
                    )
                }
            }
            if (host != null) {
                item(key = "add") {
                    PickerRow(
                        "Add a project", { add() }, rowPadding.padding(top = 10.dp),
                        detail = "A folder on the computer, or a clone", accessory = PickerAccessory.Chevron,
                    ) { PickerSymbol(Icons.Rounded.Add, Palette.text) }
                }
            }
        }
    }
}

/**
 * Add a project on one computer, opened from its page: the same pages,
 * starting at the choice of how. `added`: the project added.
 */
@Composable
fun AddProjectSheet(hostId: String, onDismiss: () -> Unit, added: (String) -> Unit = {}) {
    val workspace = LocalApp.current.workspace
    PickerScreen(onDismiss) { close ->
        val flow = remember { ProjectFlow() }
        if (flow.place == null) workspace.host(hostId)?.let { flow.place = ProjectPlace.places(it).first() }
        flow.finish = { id ->
            close()
            added(id)
        }
        PickerPages(
            flow.path, { flow.path = it },
            root = { AddProjectScreen(flow, PickerLeading.Close) },
            page = { ProjectRoutePage(it, flow) },
        )
    }
}

@Composable
private fun ProjectRoutePage(route: ProjectRoute, flow: ProjectFlow) {
    when (route) {
        ProjectRoute.Add -> AddProjectScreen(flow)
        is ProjectRoute.Folders -> FolderBrowserScreen(flow, route.purpose)
        is ProjectRoute.Clone -> CloneProjectScreen(flow, route.prefill)
        ProjectRoute.Github -> GithubReposScreen(flow)
    }
}

/** How to add one: a folder that is already on the computer, or a clone. */
@Composable
private fun AddProjectScreen(flow: ProjectFlow, leading: PickerLeading = PickerLeading.Back) {
    val workspace = LocalApp.current.workspace
    val host = flow.place?.let { workspace.host(it.hostId) }
    val blocker = host?.let { workspace.addProjectBlocker(it) }
    val name = flow.place?.name ?: "the computer"
    // The scopes kept from pairing say no: they may have changed on the computer since, so ask it.
    LaunchedEffect(host?.id) {
        if (host != null && host.link.isOnline && Scope.Workspace !in host.scopes) workspace.checkProjectAccess(host.id)
    }
    Column(Modifier.fillMaxSize()) {
        PickerHeader("Add project", "On $name", leading)
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 20.dp)) {
            val places = host?.let { ProjectPlace.places(it) }.orEmpty()
            if (host != null && places.size > 1) {
                PickerLabel("Where", Modifier.padding(horizontal = 12.dp))
                PickerChips(
                    places, selected = { it.id == flow.place?.id }, title = { it.name },
                    icon = { if (it.computerId == null) host.kindIcon else Icons.Rounded.Terminal },
                    modifier = Modifier.padding(bottom = 6.dp),
                ) { flow.choose(it) }
            }
            if (blocker != null) {
                Row(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.padding(start = 12.dp, end = 12.dp, top = 10.dp, bottom = 6.dp).fillMaxWidth()
                        .background(Color.White.copy(alpha = 0.05f), RoundedCornerShape(14.dp)).padding(14.dp),
                ) {
                    Icon(Icons.Rounded.Lock, null, tint = Palette.faint, modifier = Modifier.padding(top = 1.dp).size(17.dp))
                    Text(blocker, style = ui(13.5f), color = Palette.muted, modifier = Modifier.weight(1f))
                }
            }
            Column(Modifier.padding(top = 4.dp).alpha(if (blocker == null) 1f else 0.45f)) {
                val open = blocker == null
                PickerRow(
                    "Folder", { flow.push(ProjectRoute.Folders(FolderPurpose.Project)) }, rowPadding,
                    detail = "Pick a folder that is already on $name", accessory = PickerAccessory.Chevron, enabled = open,
                ) { PickerSymbol(Icons.Rounded.Folder, Palette.text) }
                PickerRow(
                    "Git address", { flow.push(ProjectRoute.Clone()) }, rowPadding,
                    detail = "Clone a repository from its URL", accessory = PickerAccessory.Chevron, enabled = open,
                ) { PickerSymbol(Icons.Rounded.Link, Palette.text) }
                // The account's repositories, as Cloud lists them.
                if (workspace.signedIn) {
                    PickerRow(
                        "GitHub", { flow.push(ProjectRoute.Github) }, rowPadding,
                        detail = "Clone one of your repositories", accessory = PickerAccessory.Chevron, enabled = open,
                    ) { PickerSymbol(Icons.Rounded.Code, Palette.text) }
                }
            }
        }
    }
}

/** One level of the computer's folders at a time. A tap goes in; the button at the bottom takes the folder on screen. */
@Composable
private fun FolderBrowserScreen(flow: ProjectFlow, purpose: FolderPurpose) {
    val workspace = LocalApp.current.workspace
    val back = LocalPickerBack.current
    val scope = rememberCoroutineScope()
    val place = flow.place
    /** The folder asked for; null: home. */
    var path by rememberSaveable { mutableStateOf<String?>(null) }
    var attempt by remember { mutableIntStateOf(0) }
    var listing by remember { mutableStateOf<FolderListing?>(null) }
    var loading by remember { mutableStateOf(true) }
    var failure by remember { mutableStateOf<String?>(null) }
    var drives by remember { mutableStateOf(listOf<RemoteDrive>()) }
    var query by remember { mutableStateOf("") }
    /** The folders tapped into that the computer marked as repositories. */
    var repos by rememberSaveable { mutableStateOf(listOf<String>()) }
    var working by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }

    val host = place?.let { workspace.host(it.hostId) }
    val shown = listing
    /** The project already at the folder on screen. */
    val known = if (shown != null && host != null) ProjectPicking.project(shown.path, place?.computerId, host.projects) else null

    fun go(next: String?) {
        query = ""
        problem = null
        path = next
    }

    LaunchedEffect(place) {
        if (place != null) drives = workspace.drives(place)
    }
    LaunchedEffect(place, path, attempt) {
        if (place == null) return@LaunchedEffect
        loading = true
        failure = null
        try {
            val result = workspace.folders(place, path)
            listing = result
            if (path == null) flow.home = result.path
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            failure = error.message.orEmpty()
        }
        loading = false
    }

    fun confirm() {
        val folder = listing ?: return
        val target = place ?: return
        when (purpose) {
            FolderPurpose.CloneDestination -> {
                flow.cloneParent = folder.path
                back()
            }
            FolderPurpose.Project -> {
                working = true
                problem = null
                scope.launch {
                    try {
                        flow.finish(workspace.addProject(target, folder.path, folder.path in repos))
                    } catch (cancelled: CancellationException) {
                        throw cancelled
                    } catch (error: Exception) {
                        problem = "Couldn’t add ${RemotePath.name(folder.path)}. ${error.message.orEmpty()}".trim()
                    }
                    working = false
                }
            }
        }
    }

    val confirmTitle = when {
        shown == null -> if (purpose == FolderPurpose.Project) "Add this folder" else "Clone here"
        purpose == FolderPurpose.CloneDestination -> "Clone into “${RemotePath.name(shown.path)}”"
        working -> "Adding ${RemotePath.name(shown.path)}…"
        known == null -> "Add “${RemotePath.name(shown.path)}”"
        else -> "Use “${known.name}”"
    }

    Column(Modifier.fillMaxSize()) {
        PickerHeader(
            if (purpose == FolderPurpose.Project) "Pick a folder" else "Clone into",
            // "Studio · ~/code": a bare "~" says little under the title.
            place?.let { place -> shown?.let { "${place.name} · ${RemotePath.short(it.path, flow.home)}" } ?: "On ${place.name}" },
        )
        LazyColumn(
            Modifier.weight(1f).fillMaxWidth().alpha(if (loading && shown != null) 0.5f else 1f),
            contentPadding = PaddingValues(bottom = 20.dp),
        ) {
            // Home and the computer's drives, then a filter for long folders.
            if (drives.isNotEmpty()) {
                item(key = "places") {
                    val home = RemoteDrive("Home", "")
                    val all = listOf(home) + drives
                    val current = shown?.let { currentDrive(all, it.path, flow.home) }
                    PickerChips(
                        all, selected = { it == current }, title = { it.name },
                        icon = { if (it.path.isEmpty()) Icons.Rounded.Home else Icons.Rounded.Storage },
                        modifier = Modifier.padding(top = 8.dp),
                    ) { go(it.path.ifEmpty { null }) }
                }
            }
            item(key = "filter") {
                PickerSearchField(
                    "Filter folders", query, { query = it }, Modifier.padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 6.dp),
                    icon = Icons.Rounded.FilterList,
                )
            }
            val broken = failure
            when {
                broken != null -> item(key = "failure") {
                    PickerNote(Icons.Rounded.WarningAmber, "Couldn’t open that folder", detail = broken) {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            CapsuleButton("Try again", { attempt += 1 }, kind = ButtonKind.Secondary)
                            if (path != null) CapsuleButton("Go home", { go(null) }, kind = ButtonKind.Ghost)
                        }
                    }
                }
                shown != null -> folderRows(shown, query, flow, onUp = { go(it) }) { entry ->
                    val inside = RemotePath.join(shown.path, entry.name)
                    if (entry.isRepo && inside !in repos) repos = repos + inside
                    go(inside)
                }
                else -> item(key = "loading") { PickerNote(null, "Loading folders…") }
            }
        }
        PickerFooter {
            problem?.let { Text(it, style = ui(12.5f), color = Palette.danger, modifier = Modifier.fillMaxWidth()) }
            val off = shown == null || failure != null
            CapsuleButton(
                confirmTitle, { if (!off && !loading && !working) confirm() }, Modifier.alpha(if (off) 0.5f else 1f),
                kind = ButtonKind.Primary, height = 46.dp, expand = true, busy = working,
            )
        }
    }
}

private fun LazyListScope.folderRows(
    listing: FolderListing,
    query: String,
    flow: ProjectFlow,
    onUp: (String) -> Unit,
    onOpen: (FolderListing.Entry) -> Unit,
) {
    val folders = listing.folders(query)
    RemotePath.parent(listing.path)?.let { parent ->
        item(key = "up") {
            PickerRow(
                "Up", { onUp(parent) }, rowPadding, detail = RemotePath.short(parent, flow.home), path = true,
                label = "Up to ${RemotePath.name(parent)}",
            ) { PickerSymbol(Icons.Rounded.ArrowUpward) }
        }
    }
    items(folders, key = { "folder/${it.name}" }) { entry ->
        PickerRow(
            entry.name, { onOpen(entry) }, rowPadding, detail = if (entry.isRepo) "Git repository" else null,
            accessory = PickerAccessory.Chevron,
        ) {
            PickerSymbol(
                if (entry.isRepo) Icons.AutoMirrored.Rounded.AltRoute else Icons.Rounded.Folder,
                if (entry.isRepo) Palette.text else Palette.muted,
            )
        }
    }
    if (folders.isEmpty()) {
        item(key = "empty") {
            PickerLine(
                if (query.isBlank()) "No folders in here." else "No folder here matches “$query”.",
                Modifier.padding(horizontal = 12.dp, vertical = 12.dp),
            )
        }
    }
    if (listing.truncated) {
        item(key = "truncated") {
            PickerLine(
                "This folder has more than ${flow.place?.name ?: "the computer"} lists at once. Filter, or open a folder inside it.",
                Modifier.padding(start = 12.dp, end = 12.dp, top = 8.dp), style = ui(12.5f),
            )
        }
    }
}

/** The chip of the place the folder on screen is in: Home (the first), else the longest drive it is under. */
private fun currentDrive(drives: List<RemoteDrive>, path: String, home: String?): RemoteDrive? {
    if (home != null && (RemotePath.same(path, home) || RemotePath.short(path, home).startsWith("~"))) return drives.firstOrNull()
    return drives.drop(1)
        .filter { path.lowercase().startsWith(RemotePath.trimmed(it.path).lowercase()) }
        .maxByOrNull { it.path.length }
}

/** A repository's address, where it lands, and Clone. */
@Composable
private fun CloneProjectScreen(flow: ProjectFlow, prefill: String?) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    val focusManager = LocalFocusManager.current
    var address by rememberSaveable { mutableStateOf(prefill.orEmpty()) }
    var cloning by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    val typing = remember { FocusRequester() }
    val source = CloneSource.parse(address)
    val placeName = flow.place?.name ?: "the computer"

    fun clone() {
        val from = source ?: return
        val place = flow.place ?: return
        if (cloning) return
        focusManager.clearFocus()
        cloning = true
        problem = null
        scope.launch {
            try {
                flow.finish(workspace.cloneProject(place, from, flow.cloneParent))
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                problem = "Couldn’t clone ${from.label}. ${error.message.orEmpty()}".trim()
            }
            cloning = false
        }
    }

    LaunchedEffect(Unit) {
        if (address.isEmpty()) runCatching { typing.requestFocus() }
    }

    val summary = if (source == null) {
        if (address.isBlank()) {
            "A GitHub repository as owner/name, or any address git can clone (https or ssh). $placeName clones it with its own git sign-in."
        } else {
            "That isn’t a repository address yet."
        }
    } else {
        val folder = flow.cloneParent?.let { RemotePath.short(RemotePath.join(it, source.name), flow.home) }
        "Clones ${source.label} ${folder?.let { "into $it" } ?: "into Halterio’s folder"} on $placeName, then adds it as a project."
    }

    Column(Modifier.fillMaxSize()) {
        PickerHeader("Clone a repository", "On $placeName")
        Column(Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 20.dp)) {
            PickerLabel("Repository", Modifier.padding(horizontal = 12.dp))
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(horizontal = 12.dp).fillMaxWidth().height(46.dp)
                    .background(Palette.input, RoundedCornerShape(12.dp)).padding(horizontal = 12.dp),
            ) {
                Icon(Icons.Rounded.Link, null, tint = Palette.faint, modifier = Modifier.size(17.dp))
                Box(Modifier.weight(1f)) {
                    if (address.isEmpty()) Text("owner/name or a Git address", style = uiMono(14f), color = Palette.faint, maxLines = 1)
                    BasicTextField(
                        address, { address = it }, singleLine = true, textStyle = uiMono(14f).copy(color = Palette.text),
                        cursorBrush = SolidColor(Palette.accent),
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
                            keyboardType = KeyboardType.Uri, imeAction = ImeAction.Go,
                        ),
                        keyboardActions = KeyboardActions(onGo = { clone() }),
                        modifier = Modifier.fillMaxWidth().focusRequester(typing).semantics { contentDescription = "Repository address" },
                    )
                }
            }

            PickerLabel("Clone into", Modifier.padding(horizontal = 12.dp))
            PickerRow(
                flow.cloneParent?.let { RemotePath.short(it, flow.home) } ?: "Halterio’s folder for clones",
                { flow.push(ProjectRoute.Folders(FolderPurpose.CloneDestination)) }, rowPadding,
                detail = if (flow.cloneParent == null) "Tap to pick another folder on $placeName" else "On $placeName",
                accessory = PickerAccessory.Chevron,
            ) { PickerSymbol(Icons.Rounded.Folder, Palette.text) }

            PickerLine(summary, Modifier.padding(start = 12.dp, end = 12.dp, top = 10.dp), style = ui(13f))
            problem?.let { PickerLine(it, Modifier.padding(start = 12.dp, end = 12.dp, top = 8.dp), style = ui(13f), color = Palette.danger) }
        }
        PickerFooter {
            CapsuleButton(
                if (cloning) "Cloning ${source?.label.orEmpty()}…" else "Clone", { if (source != null && !cloning) clone() },
                Modifier.alpha(if (source == null) 0.5f else 1f),
                kind = ButtonKind.Primary, height = 46.dp, expand = true, busy = cloning,
            )
        }
    }
}

/** The account's GitHub repositories no project on the computer covers yet. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun GithubReposScreen(flow: ProjectFlow) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    var query by rememberSaveable { mutableStateOf("") }
    var refreshing by remember { mutableStateOf(false) }
    val host = flow.place?.let { workspace.host(it.hostId) }

    fun reload() {
        scope.launch { workspace.loadGithubRepos(force = true) }
    }
    LaunchedEffect(Unit) { workspace.loadGithubRepos() }

    Column(Modifier.fillMaxSize()) {
        PickerHeader("GitHub", flow.place?.let { "Clone on ${it.name}" })
        PullToRefreshBox(
            refreshing,
            {
                scope.launch {
                    refreshing = true
                    try {
                        workspace.loadGithubRepos(force = true)
                    } finally {
                        refreshing = false
                    }
                }
            },
            Modifier.weight(1f).fillMaxWidth(),
        ) {
            LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 20.dp)) {
                item(key = "search") {
                    PickerSearchField(
                        "Search repositories", query, { query = it }, Modifier.padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 6.dp),
                    )
                }
                when (val state = workspace.githubRepos) {
                    GithubReposState.Idle, GithubReposState.Loading -> item(key = "loading") { PickerNote(null, "Loading your repositories…") }
                    is GithubReposState.Failed -> item(key = "failed") {
                        PickerNote(Icons.Rounded.WarningAmber, "Couldn’t load your repositories", detail = state.message) {
                            CapsuleButton("Try again", { reload() }, kind = ButtonKind.Secondary)
                        }
                    }
                    is GithubReposState.Loaded -> when (val answer = state.listing) {
                        is GithubRepoListing.NotConnected -> item(key = "unconnected") {
                            PickerNote(Icons.Rounded.Link, "GitHub isn’t connected", detail = answer.message)
                        }
                        is GithubRepoListing.Ok -> {
                            val rows = GithubChoice.rows(
                                answer.repos, host?.projects.orEmpty().filter { it.computerId == flow.place?.computerId }, query,
                            )
                            items(rows, key = { "repo/${it.fullName}" }) { repo ->
                                PickerRow(
                                    repo.fullName, { flow.push(ProjectRoute.Clone(repo.fullName)) }, rowPadding,
                                    detail = if (repo.isPrivate) "Private" else null, accessory = PickerAccessory.Chevron,
                                ) { PickerSymbol(if (repo.isPrivate) Icons.Rounded.Lock else Icons.Rounded.Code) }
                            }
                            if (rows.isEmpty()) {
                                item(key = "nothing") {
                                    PickerNote(
                                        Icons.Rounded.Search,
                                        if (query.isBlank()) "Every repository is a project here already" else "No repository matches “$query”",
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
