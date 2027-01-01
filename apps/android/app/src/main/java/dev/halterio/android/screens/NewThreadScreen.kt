package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.AltRoute
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.Code
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material.icons.rounded.DesktopMac
import androidx.compose.material.icons.rounded.Dns
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.FolderOff
import androidx.compose.material.icons.rounded.Home
import androidx.compose.material.icons.rounded.LaptopMac
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.runtime.rememberCoroutineScope
import dev.halterio.android.model.cloudComputerNeed
import dev.halterio.android.model.refreshCloud
import kotlinx.coroutines.launch
import dev.halterio.android.model.Attachments
import dev.halterio.android.model.SlashPlace
import dev.halterio.android.model.Staging
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.Adaptive
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Chevron
import dev.halterio.android.design.GlassIconButton
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuDivider
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.MenuSection
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.centredMaxWidth
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.signedIn
import dev.halterio.android.model.CloudComputer
import dev.halterio.android.model.GithubChoice
import dev.halterio.android.model.GithubRepoListing
import dev.halterio.android.model.GithubReposState
import dev.halterio.android.model.Harness
import dev.halterio.android.model.Host
import dev.halterio.android.model.HostKind
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.Project
import dev.halterio.android.model.cloud
import dev.halterio.android.model.cloudUnavailableLine
import dev.halterio.android.model.createCloudThread
import dev.halterio.android.model.createRepoThread
import dev.halterio.android.model.defaultCloudComputer
import dev.halterio.android.model.loadGithubRepos
import dev.halterio.android.wallpaper.Hero
import dev.halterio.android.wallpaper.HeroScrim
import dev.halterio.android.wallpaper.WallpaperHero
import dev.halterio.android.voice.DictationButton
import dev.halterio.android.voice.DictationFold
import dev.halterio.android.voice.DictationHoldLayer
import dev.halterio.android.voice.DictationNotice
import dev.halterio.android.voice.DictationText
import dev.halterio.android.voice.hiddenWhileDictating
import dev.halterio.android.voice.rememberDictation

val Host?.kindIcon: ImageVector
    get() = when (this?.kind) {
        HostKind.Laptop -> Icons.Rounded.LaptopMac
        HostKind.Server -> Icons.Rounded.Dns
        HostKind.Cloud -> Icons.Rounded.Cloud
        else -> Icons.Rounded.DesktopMac
    }

/**
 * The desktop's new-session canvas: the wallpaper over 72% of the screen with
 * a soft cutout behind the composer, project and computer above it, branch
 * and checkout below.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun NewThreadScreen(request: AppModel.NewThreadRequest) {
    val app = LocalApp.current
    val workspace = app.workspace
    val focusManager = LocalFocusManager.current

    var hostId by rememberSaveable(request.id) { mutableStateOf<String?>(null) }
    var projectId by rememberSaveable(request.id) { mutableStateOf<String?>(null) }
    var branch by rememberSaveable(request.id) { mutableStateOf("main") }
    var runOn by rememberSaveable(request.id) { mutableStateOf(RunOn.NewWorktree) }
    /** The Cloud computer picked for a Cloud session (device id); null: the default, as on the desktop (HC11). */
    var computerId by rememberSaveable(request.id) { mutableStateOf<String?>(null) }
    var model by remember(request.id) { mutableStateOf(ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high")) }
    val key = DictationText.NEW_SESSION
    val files = workspace.attachments[key].orEmpty()
    val uploading = workspace.uploads[key] != null
    val scope = rememberCoroutineScope()
    val focus = remember { FocusRequester() }
    var focusWanted by remember { mutableStateOf(false) }
    var access by remember(request.id) { mutableStateOf(AccessMode.AcceptEdits) }
    var prompt by rememberSaveable(request.id) { mutableStateOf("") }
    var composer by remember { mutableStateOf<Rect?>(null) }
    /** Where the canvas starts: beside the sidebar in split view, so the cutout is moved into its pixels. */
    var origin by remember { mutableStateOf(Offset.Zero) }
    var focused by remember { mutableStateOf(false) }
    var applied by rememberSaveable(request.id) { mutableStateOf(false) }

    val host = hostId?.let { workspace.host(it) }
    /** null with `projectId` null: a project-less session (runs in `~`). */
    val project = host?.projects?.firstOrNull { it.id == projectId }
    val cloudComputers: List<CloudComputer> = host?.let { h -> workspace.cloud(h.id).computers.filter { it.deviceId != null } }.orEmpty()
    /** Where a Cloud session goes: the one picked, else the default. */
    val cloudComputer: CloudComputer? = host?.takeIf { workspace.cloud(it.id).access.isAvailable }?.let { h ->
        cloudComputers.firstOrNull { it.deviceId == computerId } ?: workspace.defaultCloudComputer(h.id, project)
    }
    /** The session runs on a Cloud computer: the computer is one, or Cloud is picked. Only signed in: Cloud is the account's. */
    val onCloud = workspace.signedIn && (host?.isCloudComputer == true || runOn == RunOn.Cloud)
    val listedRepos = ((workspace.githubRepos as? GithubReposState.Loaded)?.listing as? GithubRepoListing.Ok)?.repos.orEmpty()
    /** The GitHub repository picked, which no project covers: the Cloud computer clones it. */
    val githubRepo = GithubChoice.repo(projectId)?.takeIf { onCloud }?.let { name ->
        listedRepos.firstOrNull { it.fullName.equals(name, ignoreCase = true) }
    }
    fun canSend(text: String) = host?.link?.isOnline == true && (projectId == null || project != null || githubRepo != null) &&
        (text.isNotBlank() || files.isNotEmpty()) && !uploading && (runOn != RunOn.Cloud || cloudComputer != null)

    /** Cloud is picked and nothing connected can make a computer for it. The prompt stays while the person connects one that can. */
    val providerNeed = if (runOn == RunOn.Cloud && cloudComputer == null) workspace.cloudComputerNeed else null
    var connectingProvider by remember(request.id) { mutableStateOf(false) }
    LaunchedEffect(providerNeed) {
        // Connected just now: ask the computer about Cloud again.
        if (providerNeed == null && runOn == RunOn.Cloud) hostId?.let { workspace.refreshCloud(it) }
    }

    LaunchedEffect(onCloud) {
        if (onCloud) {
            workspace.loadGithubRepos()
        } else if (GithubChoice.repo(projectId) != null) {
            // A repository only on GitHub runs on a Cloud computer only.
            projectId = host?.projects?.firstOrNull()?.id
        }
    }

    LaunchedEffect(request.id) {
        if (applied) return@LaunchedEffect
        applied = true
        val first = request.hostId?.let { workspace.host(it) } ?: workspace.hosts.firstOrNull { it.link.isOnline } ?: workspace.hosts.firstOrNull()
        hostId = first?.id
        projectId = request.projectId ?: first?.projects?.firstOrNull()?.id
        branch = first?.projects?.firstOrNull { it.id == projectId }?.branches?.firstOrNull() ?: "main"
        if (request.cloud && workspace.signedIn && first?.isCloudComputer != true) runOn = RunOn.Cloud
        // The last choices used on that computer.
        workspace.threads.filter { it.hostId == hostId }.maxByOrNull { it.updatedAt }?.let {
            model = it.model
            access = it.access
        }
    }

    fun selectHost(id: String) {
        hostId = id
        // Each computer lists its account's Cloud computers: start from its default.
        computerId = null
        // Projects belong to a computer: start from the new one's first.
        val next = workspace.host(id) ?: return
        // A Cloud computer is where it runs already.
        if (next.isCloudComputer && runOn == RunOn.Cloud) runOn = RunOn.NewWorktree
        if (next.projects.none { it.id == projectId }) {
            projectId = next.projects.firstOrNull()?.id
            branch = next.projects.firstOrNull()?.branches?.firstOrNull() ?: "main"
        }
    }

    fun selectProject(id: String?) {
        projectId = id
        // Without a project there's no checkout: the home folder.
        if (id == null && runOn == RunOn.CurrentCheckout) runOn = RunOn.NewWorktree
        // The computer as it is now: a project just added from the project screen is in its list.
        val p = hostId?.let { workspace.host(it) }?.projects?.firstOrNull { it.id == id } ?: return
        if (branch !in p.branches) branch = p.branches.firstOrNull() ?: "main"
    }

    fun send() {
        val target = host ?: return
        if (!canSend(prompt)) return
        // Files: the chat is made, they go up to where it runs, then the first run.
        // New session stays (with the draft) until that worked.
        val staging = files.takeIf { it.isNotEmpty() }?.let { list -> Staging(list) { workspace.uploads = workspace.uploads + (key to it) } }
        val text = prompt.ifBlank { Attachments.placeholder(files.map { it.name }) }
        val id = if (githubRepo != null) {
            workspace.createRepoThread(
                target.id, githubRepo, if (runOn == RunOn.Cloud) cloudComputer?.deviceId else null, model, access, text, staging,
            )
        } else if (runOn == RunOn.Cloud) {
            workspace.createCloudThread(target.id, project, branch, cloudComputer?.deviceId, model, access, text, staging)
        } else {
            workspace.createThread(target.id, project, branch, runOn == RunOn.NewWorktree, model, access, text, staging)
        }
        if (staging == null) {
            app.newThread = null
            app.showNewThread(id)
            return
        }
        if (id.isEmpty()) {
            workspace.notice(key, "Couldn’t start the session. ${target.name} isn’t connected.")
            return
        }
        workspace.notice(key, null)
        workspace.uploads = workspace.uploads + (key to 0f)
        scope.launch {
            try {
                staging.done.await()
                workspace.attachments = workspace.attachments - key
                app.newThread = null
                app.showNewThread(id)
            } catch (failure: Exception) {
                if (failure is kotlinx.coroutines.CancellationException) throw failure
                workspace.notice(key, failure.message?.takeIf { it.startsWith("Couldn’t") } ?: "Couldn’t start the session. ${failure.message.orEmpty()}".trim())
            } finally {
                workspace.uploads = workspace.uploads - key
            }
        }
    }

    // One message starts the session, so a second recording never overlaps the first.
    val dictation = rememberDictation(key, prompt, { prompt = it }, takesAnother = false) { text, _ ->
        val ready = canSend(text)
        if (ready) {
            prompt = text
            send()
        }
        ready
    }

    BoxWithConstraints(Modifier.fillMaxSize().background(Palette.canvas).onGloballyPositioned { origin = it.positionInRoot() }) {
        val top = WindowInsets.statusBars.asPaddingValues().calculateTopPadding()
        val screenHeight = maxHeight
        // A tap anywhere off the composer puts the keyboard away.
        Box(
            Modifier.fillMaxSize().clickable(remember { MutableInteractionSource() }, null) { focusManager.clearFocus() },
        )
        WallpaperHero(screenHeight * Hero.CANVAS_RATIO, cutout = composer?.translate(-origin))
        HeroScrim(top + 70.dp)

        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding().imePadding()) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                GlassIconButton(Icons.Rounded.Close, "Close") { app.newThread = null }
                Spacer(Modifier.weight(1f))
                AccessMenu(
                    access,
                    enforcesSandbox = workspace.catalogFor(hostId).agent(model.wireHarness)?.enforcesSandbox ?: false,
                ) { access = it }
            }
            Spacer(Modifier.weight(1f).heightIn(min = 12.dp))
            if (workspace.hosts.isEmpty()) {
                NoComputers()
            } else {
                Column(Modifier.centredMaxWidth(Adaptive.FORM_DP.dp).padding(horizontal = 14.dp)) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                        modifier = Modifier.fillMaxWidth().padding(start = 4.dp, end = 4.dp, bottom = 6.dp),
                    ) {
                        // Its own screen, not a menu: a path under each name, search,
                        // GitHub repositories on a Cloud computer, and adding one.
                        var choosingProject by remember(request.id) { mutableStateOf(false) }
                        LaunchedEffect(request.id) {
                            // Captures open the project screen over the composer.
                            if (app.demoProjectPicker) {
                                app.demoProjectPicker = false
                                choosingProject = true
                            }
                        }
                        val projectIcon = when {
                            project != null -> Icons.Rounded.Folder
                            githubRepo != null -> Icons.Rounded.Code
                            else -> Icons.Rounded.FolderOff
                        }
                        // A distro's project says where it is (W7c).
                        val projectTitle = project?.let { p -> p.computerName?.let { "${p.name} · $it" } ?: p.name }
                        CanvasLink(projectIcon, projectTitle ?: githubRepo?.fullName ?: "No project", "Project") { choosingProject = true }
                        if (choosingProject) {
                            ProjectPickerScreen(
                                hostId, projectId, cloudRun = runOn == RunOn.Cloud,
                                onHost = ::selectHost, onProject = ::selectProject, onDismiss = { choosingProject = false },
                            )
                        }
                        var hostMenu by remember { mutableStateOf(false) }
                        Box {
                            CanvasLink(host.kindIcon, host?.name ?: "Computer", "Computer") { hostMenu = true }
                            HalterioMenu(hostMenu, { hostMenu = false }) {
                                for (h in workspace.hosts) {
                                    MenuItem(if (h.link.isOnline) h.name else "${h.name} (offline)", checked = h.id == hostId) {
                                        hostMenu = false; selectHost(h.id)
                                    }
                                }
                            }
                        }
                    }

                    val slashPlace = host?.takeIf { it.link.isOnline }?.let { SlashPlace(it.id, model.wireHarness, spaceId = project?.id) }
                    Box(Modifier.padding(bottom = 6.dp)) { SlashSuggestions(prompt, slashPlace) { prompt = it; focusWanted = true } }
                    Box {
                        Column(
                            modifier = Modifier.fillMaxWidth()
                                .onGloballyPositioned { composer = it.boundsInRoot() }
                                .matteGlass(GlassTint.OverArt, RoundedCornerShape(Metrics.composerRadius))
                                .padding(start = 16.dp, end = 10.dp, top = 14.dp, bottom = 8.dp),
                        ) {
                            DictationFold(dictation) {
                                AttachmentStrip(key, enabled = !uploading)
                                ComposerField(
                                    prompt, { prompt = it }, "Describe a task for your agent…", minLines = 3, maxLines = 8,
                                    Modifier.onFocusChanged { focused = it.isFocused }, focusRequester = focus,
                                    onSubmit = { if (!dictation.isUp) send() },
                                )
                                FocusOnRequest(focusWanted, focus) { focusWanted = false }
                                DictationNotice(key)
                                ComposerStatus(key)
                            }
                            ComposerControls(dictation, newSession = true, add = {
                                AttachButton(key, cancel = dictation.cancel) {
                                    if (!prompt.startsWith("/")) prompt = "/$prompt"
                                    focusWanted = true
                                }
                            }, settings = {
                                if (host != null && !host.link.isOnline) {
                                    Icon(Icons.Rounded.WifiOff, null, tint = Palette.muted, modifier = Modifier.size(14.dp))
                                    Text(
                                        "${host.name} is offline", style = ui(12.5f, FontWeight.Medium), color = Palette.muted,
                                        maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                                    )
                                }
                                ModelMenu(
                                    model, workspace.catalogFor(hostId), hostId, prominent = true,
                                    wraps = true, startOpen = app.pickerOpenFor == key,
                                ) { model = it }
                            }) {
                                DictationButton(dictation)
                                Box(Modifier.hiddenWhileDictating(dictation)) { SendButton(canSend(prompt), ::send) }
                            }
                        }
                        DictationHoldLayer(dictation)
                    }

                    // While typing the composer rides the keyboard; the rows under
                    // it come back when the keyboard goes.
                    if (!focused) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            modifier = Modifier.fillMaxWidth().padding(start = 6.dp, end = 6.dp, top = 4.dp),
                        ) {
                            if (project != null && githubRepo == null) {
                                var branchMenu by remember { mutableStateOf(false) }
                                Box {
                                    CanvasLink(Icons.AutoMirrored.Rounded.AltRoute, branch, "Branch", mono = true) { branchMenu = true }
                                    HalterioMenu(branchMenu, { branchMenu = false }) {
                                        for (b in project.branches.ifEmpty { listOf("main") }) {
                                            MenuItem(b, checked = b == branch) { branchMenu = false; branch = b }
                                        }
                                    }
                                }
                            }
                            var runOnMenu by remember { mutableStateOf(false) }
                            // Run on's label: for Cloud, the Cloud computer when there's a choice.
                            val runOnTitle = cloudComputer?.takeIf { runOn == RunOn.Cloud && cloudComputers.size > 1 }?.name
                                ?: if (githubRepo != null && runOn != RunOn.Cloud) "New worktree" else runOn.title(project)
                            Box {
                                CanvasLink(runOn.icon(project), runOnTitle, "Run on") { runOnMenu = true }
                                HalterioMenu(runOnMenu, { runOnMenu = false }) {
                                    if (githubRepo != null) {
                                        // Only on GitHub: cloned on the Cloud computer.
                                        if (host?.isCloudComputer == true) {
                                            MenuItem("New worktree", Icons.Rounded.CreateNewFolder, checked = runOn == RunOn.NewWorktree) { runOnMenu = false; runOn = RunOn.NewWorktree }
                                        }
                                    } else if (project != null) {
                                        MenuItem("New worktree", Icons.Rounded.CreateNewFolder, checked = runOn == RunOn.NewWorktree) { runOnMenu = false; runOn = RunOn.NewWorktree }
                                        MenuItem("Current checkout", Icons.Rounded.Folder, checked = runOn == RunOn.CurrentCheckout) { runOnMenu = false; runOn = RunOn.CurrentCheckout }
                                    } else {
                                        MenuItem("Home folder", Icons.Rounded.Home, checked = runOn != RunOn.Cloud) { runOnMenu = false; runOn = RunOn.NewWorktree }
                                    }
                                    // Cloud is the signed-in account's; and a Cloud
                                    // computer is where it runs already.
                                    if (workspace.signedIn && host?.isCloudComputer != true) {
                                        MenuItem("Cloud", Icons.Rounded.Cloud, checked = runOn == RunOn.Cloud) { runOnMenu = false; runOn = RunOn.Cloud }
                                    }
                                    // With several Cloud computers, which one (MC1).
                                    if (runOn == RunOn.Cloud && cloudComputers.size > 1) {
                                        MenuDivider()
                                        MenuSection("Cloud computer")
                                        for (computer in cloudComputers) {
                                            MenuItem(
                                                computer.name, checked = computer.deviceId == cloudComputer?.deviceId, subtitle = computer.status.label,
                                            ) { runOnMenu = false; computerId = computer.deviceId }
                                        }
                                    }
                                }
                            }
                        }
                        // The line under Run on: why Cloud can't be used, where it will run, or the home folder note.
                        val note = when (runOn) {
                            RunOn.Cloud -> providerNeed?.text ?: workspace.cloudUnavailableLine(host) ?: cloudComputer?.let { computer ->
                                if (githubRepo != null) {
                                    return@let if (computer.status.running) {
                                        "Clones ${githubRepo.fullName} on ${computer.name}, then runs in a new worktree."
                                    } else {
                                        "Starts ${computer.name}, clones ${githubRepo.fullName} there, then runs in a new worktree."
                                    }
                                }
                                val place = if (project == null) "its home folder" else "a new worktree"
                                if (computer.status.running) "Runs on ${computer.name} in $place." else "Starts ${computer.name}, then runs there in $place."
                            }
                            else -> if (githubRepo != null) {
                                "Clones ${githubRepo.fullName} here, then runs in a new worktree."
                            } else if (project == null) "Runs in the computer’s home folder, outside any project." else null
                        }
                        if (note != null) {
                            Text(
                                note, style = ui(13f), color = Palette.muted,
                                modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, top = 8.dp),
                            )
                        }
                        if (providerNeed != null) {
                            CapsuleButton(
                                providerNeed.button, { connectingProvider = true }, Modifier.padding(start = 8.dp, top = 8.dp), kind = ButtonKind.Primary,
                            )
                        }
                    }
                }
            }
            if (connectingProvider) {
                val start = remember { listOfNotNull(providerNeed?.provider?.let(ProviderRoute::Connect)) }
                CloudProviderSheet(start) { connectingProvider = false }
            }
            Spacer(Modifier.height(if (focused) 12.dp else maxOf(120.dp, screenHeight * 0.30f)))
        }
    }
}

/** Where a new session runs (the desktop's Run on). */
enum class RunOn {
    NewWorktree,
    CurrentCheckout,
    Cloud;

    fun icon(project: Project?): ImageVector = when (this) {
        NewWorktree -> if (project == null) Icons.Rounded.Home else Icons.Rounded.CreateNewFolder
        CurrentCheckout -> Icons.Rounded.Folder
        Cloud -> Icons.Rounded.Cloud
    }

    fun title(project: Project?): String = when (this) {
        NewWorktree -> if (project == null) "Home folder" else "New worktree"
        CurrentCheckout -> "Current checkout"
        Cloud -> "Cloud"
    }
}

/** The menus around the composer, as matte pills (desktop: icon + label, no chip). */
@Composable
private fun CanvasLink(icon: ImageVector, title: String, label: String, mono: Boolean = false, onClick: () -> Unit) {
    val shape = RoundedCornerShape(17.dp)
    Box(
        Modifier.heightIn(min = Metrics.touchTarget).clip(shape).clickable(role = Role.Button, onClickLabel = "$label: $title", onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.heightIn(min = 34.dp).matteGlass(GlassTint.OverArt, shape).padding(horizontal = 12.dp, vertical = 4.dp),
        ) {
            Icon(icon, null, tint = Palette.text, modifier = Modifier.size(15.dp))
            Text(
                title, style = if (mono) uiMono(13.5f, FontWeight.Medium) else ui(13.5f, FontWeight.Medium),
                color = Palette.text, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
            )
            Chevron()
        }
    }
}

@Composable
private fun NoComputers() {
    val app = LocalApp.current
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.padding(horizontal = 20.dp).fillMaxWidth()
            .matteGlass(GlassTint.OverArt, RoundedCornerShape(Metrics.composerRadius)).padding(24.dp),
    ) {
        Text("Pair a computer first", style = ui(20f, FontWeight.SemiBold), color = Palette.text)
        Text(
            "Sessions run on your computers. Pair one, or sign in to the Halterio account they use.",
            style = ui(15f), color = Palette.muted, textAlign = TextAlign.Center,
        )
        CapsuleButton("Pair a computer", {
            app.newThread = null
            app.pairing = AppModel.PairingRequest()
        }, kind = ButtonKind.Primary, height = 46.dp)
        SignInButton()
    }
}
