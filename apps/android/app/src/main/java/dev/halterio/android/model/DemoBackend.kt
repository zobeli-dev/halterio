package dev.halterio.android.model

import dev.halterio.android.link.ffi.AccountProviders
import dev.halterio.android.link.ffi.CloudAgentUse
import dev.halterio.android.link.ffi.CloudUseSetting
import dev.halterio.android.link.ffi.CloudConnection
import dev.halterio.android.link.ffi.CloudDisconnect
import dev.halterio.android.link.ffi.CloudMachineUse
import dev.halterio.android.link.ffi.CloudProviderSignIn
import dev.halterio.android.link.ffi.CloudProviderSignInStep
import dev.halterio.android.link.ffi.ContinuationLink
import dev.halterio.android.link.ffi.HiveFileContent
import dev.halterio.android.link.ffi.HiveFileKind
import dev.halterio.android.link.ffi.HiveHome
import dev.halterio.android.link.ffi.HiveHomeFile
import dev.halterio.android.link.ffi.HiveMember
import dev.halterio.android.link.ffi.HiveMemberThread
import dev.halterio.android.link.ffi.HiveTidy
import dev.halterio.android.link.ffi.parseHiveFile
import dev.halterio.android.link.Wire
import dev.halterio.android.link.WireCloudComputers
import dev.halterio.android.link.ffi.CloudUnavailable
import dev.halterio.android.link.ffi.cloudWakingText
import dev.halterio.android.link.parseJson
import dev.halterio.android.link.str
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.time.Instant
import java.time.ZoneId
import java.time.ZonedDateTime
import java.util.UUID

/**
 * A scripted workspace: three computers, a handful of sessions, and agents
 * that answer, ask for permission and stream. For captures and tests.
 * `speed` scales every delay; tests run at 0. `resource` reads the bundled
 * `GetChangeRequest` replies (`demo/change-request-<repo>-<number>.json`).
 */
class DemoBackend(
    private val speed: Double = 1.0,
    private val resource: (String) -> String? = { null },
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate),
    providers: DemoProviders.State = DemoProviders.State.Connected,
    use: DemoCloudUse.State = DemoCloudUse.State.Usual,
) : WorkspaceBackend {
    private val providers = DemoProviders(providers, resource)
    private val runs = mutableMapOf<String, Job>()

    /**
     * How agents use Cloud; what its machines do is said again after each change
     * ([DemoCloudUse.publish]). An edge from before cloud providers is from before the setting too.
     */
    val cloudUse = DemoCloudUse(if (providers == DemoProviders.State.Old) DemoCloudUse.State.Old else use)

    /** The demo's Cloud sandboxes (`DemoSandbox.kt`). */
    override val sandboxes: SandboxBackend by lazy { DemoSandboxes(speed, scope, cloudUse) }

    override fun sent(text: String, threadId: String, steer: Boolean, workspace: Workspace) {
        run(threadId) {
            // A session on an asleep Cloud computer wakes it first (MC1).
            val thread = workspace.thread(threadId)
            val computer = thread?.let { workspace.cloudComputer(it) }
            if (thread != null && computer != null && !computer.status.running) {
                workspace.update(threadId) { it.copy(activity = cloudWakingText(computer.name)) }
                if (computer.state != "starting") workspace.cloudComputer(CloudAction.Start, computer.id, thread.hostId)
                pause(2.6)
            }
            workspace.update(threadId) { it.copy(activity = "Thinking…") }
            pause(0.9)
            val reading = ToolLine(UUID.randomUUID().toString(), ToolLine.Verb.Read, "3 files")
            workspace.append(TranscriptEntry.Tools(UUID.randomUUID().toString(), listOf(reading)), threadId)
            stream(
                if (steer) {
                    "Got it, switching to that now. I'll keep the changes so far and pick up from there."
                } else {
                    "On it. I'll look through the relevant code first, then make the change and run the tests that cover it."
                },
                threadId, workspace,
            )
            workspace.finishTurn(threadId)
        }
    }

    override fun respond(
        threadId: String, decision: Workspace.Decision, requestId: String, workspace: Workspace, complete: (Boolean) -> Unit,
    ): Job? {
        if (requestId == "demo-failed") {
            complete(false)
            return null
        }
        complete(true)
        run(threadId) {
            when (decision) {
                Workspace.Decision.Deny -> stream(
                    "Okay, I won't run that. I'll stub the request in the test with a small fake fetch instead.", threadId, workspace,
                )
                is Workspace.Decision.Answer -> stream("Going with “${decision.label}”.", threadId, workspace)
                is Workspace.Decision.Answers -> {
                    val labels = decision.items.flatMap { it.labels }.joinToString(", ")
                    stream("Going with “$labels”.", threadId, workspace)
                }
                Workspace.Decision.Allow, Workspace.Decision.AllowForThread -> {
                    workspace.update(threadId) { it.copy(activity = "$ pnpm add -D msw@2") }
                    pause(1.2)
                    val ran = ToolLine(UUID.randomUUID().toString(), ToolLine.Verb.Ran, "pnpm add -D msw@2", "+ msw 2.6.4")
                    val test = ToolLine(UUID.randomUUID().toString(), ToolLine.Verb.Ran, "pnpm test --filter auth", "12 passed")
                    workspace.append(TranscriptEntry.Tools(UUID.randomUUID().toString(), listOf(ran, test)), threadId)
                    workspace.update(threadId) { it.copy(additions = it.additions + 49, deletions = it.deletions + 2) }
                    stream(
                        "All 12 auth tests pass, including the new retry case: a 401 now rotates the refresh token once and " +
                            "replays the queued requests with the new access token.",
                        threadId, workspace,
                    )
                }
            }
            workspace.finishTurn(threadId)
        }
        return null
    }

    override fun stopped(threadId: String, workspace: Workspace) {
        runs.remove(threadId)?.cancel()
    }

    /**
     * Bundled `GetChangeRequest` replies (two recorded from a real engine),
     * fetched "through" the host, so an offline host fails like the real path.
     */
    override suspend fun changeRequest(url: String, hostId: String, refresh: Boolean, workspace: Workspace): ChangeRequestDetail {
        pause(0.5)
        workspace.host(hostId)?.takeIf { !it.link.isOnline }?.let { throw WorkspaceException.offline(it.name) }
        return DemoData.changeRequest(url, resource) ?: throw WorkspaceException.notFound
    }

    override suspend fun postComment(url: String, body: String, hostId: String, workspace: Workspace): ChangeRequestComment {
        pause(0.4)
        workspace.host(hostId)?.takeIf { !it.link.isOnline }?.let { throw WorkspaceException.offline(it.name) }
        val login = workspace.changeRequests[url]?.detail?.viewerLogin ?: "you"
        return ChangeRequestComment(
            id = UUID.randomUUID().toString(), author = login, body = body, createdAt = Instant.now().toString(), viewerDidAuthor = true,
        )
    }

    // Cloud (MC1)

    /** Start or stop: the step, then its end, like the edge. The demo's computers answer from what [DemoData] put in the store. */
    override suspend fun cloudComputer(action: CloudAction, computerId: String, hostId: String, workspace: Workspace) {
        if (!workspace.cloud(hostId).access.isAvailable) throw WorkspaceException.notFound
        scope.launch {
            pause(2.5)
            val state = workspace.cloudStates[hostId] ?: return@launch
            val target = state.computers.firstOrNull { it.id == computerId } ?: return@launch
            val done = target.copy(state = if (action == CloudAction.Start) "ready" else "stopped", failedAction = null)
            workspace.cloudStates = workspace.cloudStates + (hostId to state.copy(computers = state.computers.map { if (it.id == computerId) done else it }))
            // A session waiting on the computer goes on once it runs.
            val device = done.deviceId
            if (action != CloudAction.Start || device == null) return@launch
            val waiting = cloudWakingText(done.name)
            for (thread in workspace.threads) {
                if (thread.computerId == device && thread.activity == waiting) workspace.update(thread.id) { it.copy(activity = "Thinking…") }
            }
        }
    }

    /** A Cloud session: placed on the default (or picked) Cloud computer, which starts first when it is asleep, then runs like any other. */
    override fun createCloudThread(
        hostId: String, project: Project?, branch: String, computerId: String?,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging?,
    ): String {
        staging?.done?.complete(Unit)
        val computer = workspace.cloud(hostId).computers.firstOrNull { it.deviceId == computerId }
            ?: workspace.defaultCloudComputer(hostId, project)
            ?: return ""
        val id = UUID.randomUUID().toString()
        val title = Workspace.title(prompt)
        workspace.threads = workspace.threads + ThreadSummary(
            id = id, hostId = hostId, project = project ?: Project.None, title = title,
            branch = if (project == null) null else "halterio/${Workspace.slug(title)}", additions = 0, deletions = 0,
            model = model, access = access, indicator = ChatIndicator.Working,
            activity = if (computer.status.running) "Starting…" else cloudWakingText(computer.name),
            updatedAt = Instant.now(), computerId = computer.deviceId, computerName = computer.name,
            onCloudComputer = true,
        )
        workspace.transcripts = workspace.transcripts + (id to listOf(TranscriptEntry.User(UUID.randomUUID().toString(), prompt)))
        run(id) {
            if (!computer.status.running) {
                workspace.cloudComputer(CloudAction.Start, computer.id, hostId)
                pause(2.6)
            }
            workspace.update(id) { it.copy(activity = "Cloning ${project?.name ?: "the project"}…") }
            pause(1.2)
            stream(
                "Running on ${computer.name} in a fresh worktree. I'll make the change there and push the branch when it's done.",
                id, workspace,
            )
            workspace.finishTurn(id)
        }
        return id
    }

    // GitHub repositories (Cloud)

    override suspend fun githubRepos(workspace: Workspace): GithubRepoListing {
        pause(0.6)
        return GithubRepoListing.Ok(DemoData.githubRepos)
    }

    /** A session on a repository that is only on GitHub: cloned on the Cloud computer (the host itself, or the one `hostId` places it on). */
    override fun createRepoThread(
        hostId: String, repo: GithubRepo, computerId: String?,
        model: ModelChoice, access: AccessMode, prompt: String, workspace: Workspace, staging: Staging?,
    ): String {
        staging?.done?.complete(Unit)
        val project = GithubChoice.placeholderProject(repo)
        if (workspace.host(hostId)?.isCloudComputer != true) {
            return createCloudThread(hostId, project, repo.defaultBranch, computerId, model, access, prompt, workspace)
        }
        val id = UUID.randomUUID().toString()
        val title = Workspace.title(prompt)
        workspace.threads = workspace.threads + ThreadSummary(
            id = id, hostId = hostId, project = project, title = title,
            branch = "halterio/${Workspace.slug(title)}", additions = 0, deletions = 0,
            model = model, access = access, indicator = ChatIndicator.Working, activity = "Cloning ${repo.fullName}…",
            updatedAt = Instant.now(),
        )
        workspace.transcripts = workspace.transcripts + (id to listOf(TranscriptEntry.User(UUID.randomUUID().toString(), prompt)))
        run(id) {
            pause(1.2)
            stream(
                "Cloned ${repo.fullName} and started from ${repo.defaultBranch} in a fresh worktree. I'll make the change there.",
                id, workspace,
            )
            workspace.finishTurn(id)
        }
        return id
    }

    // Adding a project (`DemoProjects.kt`)

    /** What a computer answers a phone it gave no `workspace` scope. */
    private fun allowed(method: String, hostId: String, workspace: Workspace) {
        if (workspace.host(hostId)?.scopes?.contains(Scope.Workspace) == false) {
            throw WorkspaceException("forbidden: $method needs the workspace scope")
        }
    }

    override suspend fun folders(hostId: String, computerId: String?, path: String?, workspace: Workspace): FolderListing {
        pause(0.35)
        allowed("ListFolders", hostId, workspace)
        return DemoProjects.listing(workspace.host(hostId), computerId, path)
    }

    override suspend fun drives(hostId: String, computerId: String?, workspace: Workspace): List<RemoteDrive> =
        DemoProjects.drives(workspace.host(hostId), computerId)

    override suspend fun addProject(hostId: String, computerId: String?, path: String, isRepo: Boolean, workspace: Workspace): String {
        pause(0.4)
        allowed("Mutate", hostId, workspace)
        return DemoProjects.add(hostId, computerId, path, workspace)
    }

    override suspend fun cloneProject(hostId: String, computerId: String?, url: String, parent: String?, workspace: Workspace): String {
        pause(1.4)
        allowed("CloneRepo", hostId, workspace)
        return DemoProjects.clone(hostId, computerId, url, parent, workspace)
    }

    // Halterio account (MC2)

    /** Nothing is asked: only what runs now is counted again. */
    override suspend fun refreshAccount(workspace: Workspace) = cloudUse.publish(workspace)

    override suspend fun setCloudUse(was: CloudAgentUse, setting: CloudUseSetting, value: UInt?, workspace: Workspace): CloudAgentUse {
        pause(0.4)
        return cloudUse.set(setting, value, workspace) ?: was
    }

    /** Start or stop one of the account's Cloud computers: the step, then its end. */
    override suspend fun accountCloudComputer(action: CloudAction, computerId: String, workspace: Workspace) {
        scope.launch {
            pause(2.5)
            val cloud = workspace.accountCloud ?: return@launch
            if (cloud.computers.none { it.id == computerId }) return@launch
            val state = if (action == CloudAction.Start) "ready" else "stopped"
            workspace.accountCloud = cloud.copy(computers = cloud.computers.map { if (it.id == computerId) it.copy(state = state) else it })
            // The phone reaches a running one itself.
            val link = if (action == CloudAction.Start) LinkState.Connected(LinkPath.Internet, 64) else LinkState.Offline(Instant.now())
            workspace.hosts = workspace.hosts.map { if (it.cloudComputerId == computerId) it.copy(link = link) else it }
            cloudUse.publish(workspace)
        }
    }

    /** A new Cloud computer: set up, then running. */
    override suspend fun addCloudComputer(machine: String?, workspace: Workspace) {
        val cloud = workspace.accountCloud ?: return
        val count = cloud.computers.size
        val computer = CloudComputer(
            id = "cc-demo-${count + 1}", deviceId = null, name = if (count == 0) "Cloud computer" else "Cloud computer ${count + 1}",
            machine = machine ?: "default", state = "provisioning",
        )
        workspace.accountCloud = cloud.copy(computers = cloud.computers + computer)
        scope.launch {
            pause(4.0)
            val now = workspace.accountCloud ?: return@launch
            workspace.accountCloud = now.copy(computers = now.computers.map { if (it.id == computer.id) it.copy(state = "ready") else it })
        }
    }

    // Cloud providers

    override suspend fun connectCloudProvider(provider: String, key: String, workspace: Workspace): AccountProviders {
        pause(0.9)
        providers.connect(provider, key)
        return connected(workspace)
    }

    override suspend fun startCloudProviderSignIn(provider: String, workspace: Workspace): CloudProviderSignIn {
        pause(0.4)
        return providers.startSignIn(provider)
    }

    override suspend fun cloudProviderSignInStep(signIn: CloudProviderSignIn, workspace: Workspace): CloudProviderSignInStep {
        val step = providers.step(signIn)
        if (step is CloudProviderSignInStep.Connected) {
            val now = connected(workspace)
            workspace.accountCloud = workspace.accountCloud?.copy(providers = now)
        }
        return step
    }

    override suspend fun setCloudMachinePlace(what: CloudMachineUse, connectionId: String, workspace: Workspace): AccountProviders {
        pause(0.3)
        providers.setPlace(what, connectionId)
        return providers.read(workspace)
    }

    override suspend fun disconnectCloudProvider(connection: CloudConnection, forget: Boolean, workspace: Workspace): CloudDisconnect {
        pause(0.5)
        if (connection.hasMachines) {
            if (!forget) return CloudDisconnect.MachinesLeft(connection.disconnectText)
            // Halterio forgets them.
            DemoData.withoutCloudComputers(workspace)
        }
        providers.disconnect(connection)
        return CloudDisconnect.Done(connected(workspace))
    }

    /** Cloud is there while a provider is connected. */
    private fun connected(workspace: Workspace): AccountProviders {
        val read = providers.read(workspace)
        workspace.accountCloud = workspace.accountCloud?.copy(available = read.connections.isNotEmpty())
        return read
    }

    /** The demo's Cloud computer has Claude Code signed in and Codex not. */
    private val signedInAgents = mutableSetOf(Harness.ClaudeCode)

    override suspend fun agentAccounts(hostId: String, workspace: Workspace): List<AgentAccountRow> =
        signedInAgents.sortedBy { it.wireId }.map { harness ->
            AgentAccountRow(
                id = harness.wireId, harness = harness,
                label = if (harness == Harness.ClaudeCode) "dani@halterio-demo.dev · Max" else "dani@halterio-demo.dev · Plus", active = true,
            )
        }

    override suspend fun startAgentLogin(hostId: String, harness: Harness, workspace: Workspace): AgentLogin {
        pause(0.6)
        // Claude Code shows a code to paste back; Codex takes one typed in.
        return AgentLogin("login-${harness.wireId}", "https://halterio.com", if (harness == Harness.Codex) "ABCD-1234" else null)
    }

    override suspend fun completeAgentLogin(hostId: String, loginId: String, code: String, workspace: Workspace) {
        pause(0.8)
        signedInAgents += Harness.ClaudeCode
    }

    override suspend fun agentLoginFinished(hostId: String, loginId: String, workspace: Workspace): Boolean {
        pause(3.0)
        signedInAgents += Harness.Codex
        return true
    }

    // Scripting

    // Attachments and slash commands

    /** Where the demo's computers keep uploads, as an engine's `UploadCommit` answers. */
    private fun uploadPath(name: String) = "/Users/demo/.halterio/uploads/${UUID.randomUUID().toString().take(8)}-$name"

    /** "Upload" the files (a short progress run), keeping their bytes so the transcript's thumbnails show. */
    private suspend fun stage(files: List<DraftAttachment>, workspace: Workspace, progress: (Float) -> Unit): List<String> {
        val paths = mutableListOf<String>()
        files.forEachIndexed { index, file ->
            for (step in 1..4) {
                pause(0.15)
                progress((index + step / 4f) / files.size)
            }
            val path = uploadPath(file.name)
            if (file.isImage) workspace.attachmentImages = workspace.attachmentImages + (path to file.bytes)
            paths += path
        }
        return paths
    }

    override suspend fun sendFiles(
        text: String, threadId: String, files: List<DraftAttachment>, queue: Boolean, workspace: Workspace, progress: (Float) -> Unit,
    ): String {
        val paths = stage(files, workspace, progress)
        val shown = Attachments.split(Attachments.withAttachments(text, paths)).text
        if (queue) {
            workspace.queued = workspace.queued + (threadId to workspace.queued[threadId].orEmpty() + shown)
            return shown
        }
        workspace.append(TranscriptEntry.User(UUID.randomUUID().toString(), shown, paths), threadId)
        workspace.update(threadId) { it.copy(indicator = ChatIndicator.Working, updatedAt = Instant.now()) }
        sent(shown, threadId, false, workspace)
        return shown
    }

    override fun stageDemo(threadId: String, prompt: String, staging: Staging, workspace: Workspace) {
        scope.launch {
            val paths = stage(staging.files, workspace, staging.progress)
            val shown = Attachments.split(Attachments.withAttachments(prompt, paths)).text
            workspace.append(TranscriptEntry.User(UUID.randomUUID().toString(), shown, paths), threadId)
            workspace.update(threadId) { it.copy(indicator = ChatIndicator.Working, updatedAt = Instant.now()) }
            staging.done.complete(Unit)
            sent(shown, threadId, false, workspace)
        }
    }

    override suspend fun attachmentBytes(threadId: String, path: String, workspace: Workspace): ByteArray? = workspace.attachmentImages[path]

    override suspend fun slashCommands(place: SlashPlace, workspace: Workspace): List<SlashRow> {
        pause(0.2)
        return if (place.harness == Harness.Codex.wireId) DemoData.codexCommands else DemoData.claudeCommands
    }

    private fun run(threadId: String, body: suspend () -> Unit) {
        runs.remove(threadId)?.cancel()
        runs[threadId] = scope.launch { body() }
    }

    private suspend fun pause(seconds: Double) {
        if (speed <= 0) return
        delay((seconds * speed * 1000).toLong())
    }

    /** Stream a reply a few words at a time, like coalesced token frames. */
    private suspend fun stream(text: String, threadId: String, workspace: Workspace) {
        val entryId = UUID.randomUUID().toString()
        val shown = StringBuilder()
        for (word in text.split(" ")) {
            if (shown.isNotEmpty()) shown.append(' ')
            shown.append(word)
            workspace.setStreamingText(shown.toString(), entryId, threadId)
            pause(0.045)
        }
    }

    // The Hive

    override suspend fun hiveHome(threadId: String, workspace: Workspace): HiveHome =
        workspace.hiveHomes[threadId] ?: HiveHome("", emptyList())

    override suspend fun hiveFile(threadId: String, name: String, workspace: Workspace): HiveFileContent {
        val content = DemoData.hiveFiles[name] ?: throw WorkspaceException.notFound
        // Read as the live reply is (a playbook without its front matter).
        return parseHiveFile(Wire.json("name" to name, "content" to content))
    }

    /** Timers switched in the demo's Schedule, by automation id. */
    private val timersEnabled = mutableMapOf<String, Boolean>()

    /** The row changes in the store (`Workspace.setHivePaused`). */
    override suspend fun hivePaused(threadId: String, paused: Boolean, workspace: Workspace) = pause(0.4)

    /** The answer arrives as the person's message, queued while it runs. The demo's queue has no rows: the reply names none, as an older computer's does. */
    override suspend fun hiveAnswered(text: String, threadId: String, workspace: Workspace): String {
        pause(0.3)
        workspace.send(text, threadId)
        return "{}"
    }

    /** Scout's timers (`demo/hive-timers.json`, read by the shared rules' tests too), dated from now; nobody else has any. */
    override suspend fun hiveTimers(threadId: String, workspace: Workspace): String {
        pause(0.4)
        if (threadId != "hive-scout") return """{"automations":[]}"""
        return DemoData.hiveTimers(Instant.now(), timersEnabled, resource)
    }

    override suspend fun hiveTimer(automationId: String, enabled: Boolean, threadId: String, workspace: Workspace) {
        pause(0.4)
        timersEnabled[automationId] = enabled
    }

    companion object {
        /**
         * `signedIn`: with the demo's Halterio account ([DemoData.signIn]), and
         * with it Cloud. `reachesCloud` false keeps the running Cloud computer
         * behind Studio, which relays it, instead of the phone reaching it
         * itself. Signed out, the demo has no Cloud at all.
         */
        fun makeWorkspace(
            speed: Double = 1.0,
            now: Instant = Instant.now(),
            resource: (String) -> String? = { null },
            scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate),
            signedIn: Boolean = false,
            reachesCloud: Boolean = true,
            /** Add a Windows computer that relays a WSL distro (W7c). */
            wslDistro: Boolean = false,
            /** The cloud providers the account has connected. */
            providers: DemoProviders.State = DemoProviders.State.Connected,
            /** How it lets agents use Cloud. */
            use: DemoCloudUse.State = DemoCloudUse.State.Usual,
        ): Workspace {
            val workspace = Workspace(isDemo = true)
            val backend = DemoBackend(speed, resource, scope, providers, use)
            workspace.backend = backend
            DemoData.fill(workspace, now, resource)
            if (wslDistro) DemoData.withWslDistro(workspace, now)
            if (signedIn) {
                DemoData.signIn(workspace, resource, reachesCloud)
                if (providers.withoutComputers) {
                    // A computer has nothing to say of Cloud where none is offered.
                    val unoffered = providers == DemoProviders.State.Unoffered
                    DemoData.withoutCloudComputers(workspace, if (unoffered) CloudUnavailable.NOT_SIGNED_IN else CloudUnavailable.NO_CLOUD_COMPUTER)
                    workspace.accountCloud = workspace.accountCloud?.copy(available = providers == DemoProviders.State.Sandboxes)
                }
                workspace.accountCloud = workspace.accountCloud?.copy(providers = backend.providers.read(workspace))
                backend.cloudUse.publish(workspace)
            } else {
                DemoData.withoutCloud(workspace)
            }
            return workspace
        }
    }
}

object DemoData {
    private fun toggle(id: String, label: String) =
        ModelOption(id, label, listOf(OptionChoice("off", "Off"), OptionChoice("on", "On")), "off")

    private val contextWindow = ModelOption("contextWindow", "Context window", listOf(OptionChoice("200k", "200K"), OptionChoice("1m", "1M")), "200k")
    private val serviceTier = ModelOption("serviceTier", "Service tier", listOf(OptionChoice("default", "Standard"), OptionChoice("fast", "Fast")), "default")
    private val claudeLadder = listOf("low", "medium", "high", "xhigh", "max", "ultrathink")
    private val codexLadder = listOf("minimal", "low", "medium", "high", "xhigh")

    /** The demo computers' agents and models, shaped like the engine's catalogs (claude/catalog.rs, codex/catalog.rs). */
    val catalog = AgentCatalog(
        agents = listOf(
            AgentInfo("claude-code", "Claude Code", claudeLadder, enforcesSandbox = true),
            AgentInfo("codex", "Codex", codexLadder, enforcesSandbox = true),
            AgentInfo("opencode", "OpenCode"),
            AgentInfo("pi", "Pi"),
            AgentInfo("cursor", "Cursor", installed = false),
        ),
        models = mapOf(
            "claude-code" to listOf(
                CatalogModel("claude-opus-5-5", "Opus 5.5", "Most capable for complex work", claudeLadder, listOf(toggle("fastMode", "Fast Mode"), contextWindow, toggle("ultracode", "Ultracode"))),
                CatalogModel("claude-fable-5-2", "Fable 5.2", "Long-horizon agentic work", claudeLadder, listOf(contextWindow, toggle("ultracode", "Ultracode"))),
                CatalogModel("claude-sonnet-5-5", "Sonnet 5.5", "Fast and capable for everyday tasks", claudeLadder.dropLast(2), listOf(toggle("fastMode", "Fast Mode"), contextWindow)),
                CatalogModel("claude-haiku-5-5", "Haiku 5.5", "Fastest for quick answers", listOf("low", "medium", "high")),
                CatalogModel("claude-opus-4-6", "Opus 4.6", "Previous generation", listOf("low", "medium", "high", "max")),
            ),
            "codex" to listOf(
                CatalogModel("gpt-5.5", "GPT-5.5", "Frontier agentic coding", codexLadder, listOf(serviceTier)),
                CatalogModel("gpt-5.5-mini", "GPT-5.5 mini", "Smaller and faster", codexLadder.drop(1).dropLast(1)),
            ),
            "opencode" to listOf(
                CatalogModel("openrouter/kimi-k2", "Kimi K2", "OpenRouter"),
                CatalogModel("groq/kimi-k2", "Kimi K2", "Groq"),
                CatalogModel("anthropic/claude-sonnet-5-5", "Claude Sonnet 5.5", "Anthropic"),
            ),
            "pi" to listOf(CatalogModel("default", "Default")),
        ),
    )

    /** What the demo's "/" list offers. */
    val claudeCommands = listOf(
        SlashRow("compact", "Clear the conversation but keep a summary in context", "instructions"),
        SlashRow("review", "Review a pull request", "pr number"),
        SlashRow("init", "Write a CLAUDE.md with notes on this codebase", null),
        SlashRow("cost", "Show what this session has used", null),
        SlashRow("context", "Show what fills the context window", null),
        SlashRow("release-notes", "Draft release notes from merged PRs", null, isSkill = true),
    )
    val codexCommands = listOf(
        SlashRow("compact", "Summarize the conversation to free up context", null),
        SlashRow("review", "Review the current changes", null),
        SlashRow("init", "Create an AGENTS.md file", null),
    )

    /**
     * The Hive (H5): Scout leads a crew of five, one of which needs the
     * person, and its digest asks for one more thing; Quill is alone and quiet; Lumen was just made and is setting up.
     */
    fun hive(workspace: Workspace, now: Instant, webApp: Project, halterio: Project, docs: Project, opus: ModelChoice, codex: ModelChoice) {
        val haiku = ModelChoice(Harness.ClaudeCode, "Haiku 5.5", "medium", modelId = "claude-haiku-5-5")
        fun bug(
            id: String, title: String, project: Project, model: ModelChoice, indicator: ChatIndicator, ago: Long,
            activity: String? = null, preview: String? = null, parent: String? = null, branch: String? = null,
            pending: PendingRequest? = null, archived: Boolean = false, pullRequest: Int? = null,
        ) = ThreadSummary(
            id = id, hostId = "studio", project = project, title = title, branch = branch ?: project.branches.firstOrNull(),
            additions = 0, deletions = 0, model = model, access = AccessMode.AcceptEdits, indicator = indicator, activity = activity,
            updatedAt = now.minusSeconds(ago), pending = pending,
            pullRequest = pullRequest, pullRequestUrl = pullRequest?.let { "https://github.com/acme/web-app/pull/$it" },
            archived = archived, parentId = parent, preview = preview,
        )
        workspace.threads = workspace.threads + listOf(
            bug(
                "hive-scout", "Scout", webApp, opus, ChatIndicator.Working, 60, activity = "Reading 3 crew reports",
                preview = "Two crew sessions are done; the checkout one needs you.",
            ),
            bug(
                "scout-checkout", "Fix the flaky checkout test", webApp, haiku, ChatIndicator.AwaitingInput, 3 * 60,
                parent = "hive-scout", branch = "halterio/still-pond",
                pending = PendingRequest(
                    "req-scout", Harness.ClaudeCode,
                    PendingRequest.Kind.Question("Pin the clock in the test, or fix the debounce in the cart?", listOf("Pin the clock", "Fix the debounce")),
                    options = listOf("Pin the clock", "Fix the debounce"),
                ),
            ),
            bug("scout-deps", "Update the date library", webApp, codex, ChatIndicator.Working, 2 * 60, activity = "$ pnpm test", parent = "hive-scout", branch = "halterio/brisk-fern"),
            bug("scout-a11y", "Audit the forms for labels", webApp, haiku, ChatIndicator.Working, 4 * 60, activity = "Reading src/forms/…", parent = "hive-scout"),
            bug("scout-readme", "Refresh the README", webApp, haiku, ChatIndicator.Completed, 25 * 60, parent = "hive-scout"),
            bug("scout-bench", "Benchmark the list view", webApp, codex, ChatIndicator.Idle, 3 * 3600, parent = "hive-scout"),
            // Settled crew with the reports they left (H9).
            bug("scout-coupon", "Coupon codes ignore case", webApp, haiku, ChatIndicator.Idle, 5 * 3600, parent = "hive-scout", archived = true, pullRequest = 412),
            bug("scout-tax", "Round the tax to cents", webApp, haiku, ChatIndicator.Idle, 26 * 3600, parent = "hive-scout", archived = true),
            // Scout's other conversation (H13).
            bug("scout-morning", "Morning check", webApp, opus, ChatIndicator.Idle, 40 * 60, preview = "Nothing is stuck this morning."),
            bug("hive-quill", "Quill", docs, haiku, ChatIndicator.Idle, 2 * 3600, preview = "The changelog for 0.7 is drafted in NOTES.md."),
            bug("hive-lumen", "Lumen", halterio, opus, ChatIndicator.Working, 20),
        )
        workspace.transcripts = workspace.transcripts + mapOf(
            "hive-scout" to listOf(
                TranscriptEntry.Kickoff("k0"),
                TranscriptEntry.Assistant("a0", "Hi, I’m Scout. I plan the work, keep the notes and run a crew of sessions that build, review and research; you steer. What am I for, and what should I start on?"),
                TranscriptEntry.User("u1", "Keep web-app healthy: flaky tests, stale dependencies, accessibility. Start with all three."),
                TranscriptEntry.Assistant("a1", "Saved that as my purpose. Started four crew sessions: the flaky checkout test, the date library, a forms audit and the README. I’ll tell you what needs you."),
                // It proposes a bug of its own (§7): the phone shows it only.
                TranscriptEntry.HiveProposal(
                    "p0/hp",
                    HiveProposal(
                        "Docs keeper", "Keep the docs in step with every release.", "moth",
                        listOf("web-app", "space-elsewhere"), listOf("acme/site"),
                    ),
                ),
            ),
            "hive-quill" to listOf(
                TranscriptEntry.Kickoff("k0"),
                TranscriptEntry.Assistant("a0", "Hi, I’m Quill. What am I for?"),
                TranscriptEntry.User("u1", "Write the release notes for every version."),
                TranscriptEntry.Assistant("a1", "The changelog for 0.7 is drafted in NOTES.md."),
            ),
            "hive-lumen" to listOf(TranscriptEntry.Kickoff("k0")),
            "scout-checkout" to listOf(
                TranscriptEntry.User("u1", "Find why the checkout test fails one run in ten."),
                TranscriptEntry.Assistant("a1", "It races the cart’s debounce. Pin the clock in the test, or fix the debounce in the cart?"),
            ),
        )
        val created = now.minusSeconds(9 * 86400).toEpochMilli()
        workspace.hive = listOf(
            // Its digest's "Needs you" (H3b): one line names a crew session
            // and stands for it, one is the lead's own.
            // One offers answers to tap (H10); one is its other conversation's (H13).
            HiveMember(
                sessionId = "hive-scout", species = "ladybug", createdAtMs = created, spaceIds = emptyList(), githubRepos = emptyList(),
                needs = listOf(
                    "Pick how to fix Fix the flaky checkout test: pin the clock or fix the debounce",
                    "Move the date library to its next major version? [Move it now | After the release]",
                    "Pick a time for the morning check",
                ),
                needsFrom = listOf("hive-scout", "hive-scout", "scout-morning"),
                needsAtMs = now.toEpochMilli() - 600_000,
                purpose = "Keep web-app healthy: flaky tests, stale dependencies, accessibility.",
                paused = false, held = 0u,
                threads = listOf(HiveMemberThread("scout-morning", now.toEpochMilli() - 3_600_000)),
            ),
            // Paused, with two reports waiting on its computer (H11).
            HiveMember(
                sessionId = "hive-quill", species = "moth", createdAtMs = created + 1000, spaceIds = emptyList(), githubRepos = emptyList(),
                needs = emptyList(), needsFrom = emptyList(), needsAtMs = null, purpose = "Release notes for every version.", paused = true, held = 2u,
                threads = emptyList(),
            ),
            HiveMember(
                sessionId = "hive-lumen", species = "firefly", createdAtMs = now.toEpochMilli() - 30_000, spaceIds = emptyList(),
                githubRepos = emptyList(), needs = emptyList(), needsFrom = emptyList(), needsAtMs = null, purpose = null, paused = false, held = 0u,
                threads = emptyList(),
            ),
        )
        workspace.hiveHomes = workspace.hiveHomes + ("hive-scout" to hiveHome(now))
    }

    fun hiveHome(now: Instant): HiveHome {
        fun at(ago: Long) = now.minusSeconds(ago).toEpochMilli()
        return HiveHome(
            "~/.local/share/halterio/hive/hive-scout",
            listOf(
                HiveHomeFile(
                    "reports/scout-readme.md", "scout-readme", 412u, at(25 * 60),
                    "# Refresh the README\nDone: install steps for pnpm 10, the new env vars, and a screenshot of the dashboard.",
                    HiveFileKind.REPORT, null,
                ),
                // Tidied last night (H14).
                HiveHomeFile(
                    "NOTES.md", "Notes", 7uL * 1024u, at(30 * 60),
                    "# Scout\nFor: keeping web-app healthy. 2026-11-18: the person wants small PRs, one per fix.",
                    HiveFileKind.OWN, HiveTidy(at(10 * 3600), 18uL * 1024u, 7uL * 1024u),
                ),
                HiveHomeFile(
                    "CREW.md", "Crew rules", 96u, at(50 * 60),
                    "- One pull request per fix, under 300 lines.\n- Run the whole test suite before reporting.", HiveFileKind.OWN, null,
                ),
                HiveHomeFile(
                    "RULES.md", "Rules", 120u, at(55 * 60),
                    "- Ask before touching the payment code.\n- Report in the morning, not at night.", HiveFileKind.OWN, null,
                ),
                HiveHomeFile(
                    "reports/coupon-codes-scoutcou.md", "coupon-codes-scoutcou", 380u, at(5 * 3600),
                    "# Coupon codes ignore case\n\nIts result: done\n- Codes are case-insensitive now, with a test for each path.\nPull request: https://github.com/acme/web-app/pull/412\n",
                    HiveFileKind.REPORT, null,
                ),
                HiveHomeFile(
                    "reports/tax-scouttax.md", "tax-scouttax", 220u, at(26 * 3600),
                    "# Round the tax to cents\n\nRounded half-even at the line, not the total.\n", HiveFileKind.REPORT, null,
                ),
                // Its own playbook (H17).
                HiveHomeFile(
                    "playbooks/release/SKILL.md", "release", 300u, at(2 * 86400),
                    "# Release\n1. Tag main. 2. Draft the notes from NOTES.md.", HiveFileKind.PLAYBOOK, null,
                ),
            ),
        )
    }

    val hiveFiles = mapOf(
        "NOTES.md" to "# Scout\n\nFor: keeping web-app healthy (flaky tests, stale dependencies, accessibility).\n\n## Decisions\n\n- 2026-11-18: small pull requests, one per fix.\n\n## Crew\n\n- Fix the flaky checkout test: needs a call on the clock.\n- Update the date library: running.\n- Audit the forms for labels: running.\n- Refresh the README: done.\n",
        "CREW.md" to "- One pull request per fix, under 300 lines.\n- Run the whole test suite before reporting.\n",
        "RULES.md" to "- Ask before touching the payment code.\n- Report in the morning, not at night.\n",
        "playbooks/release/SKILL.md" to "---\nname: release\ndescription: Cut a release of web-app\n---\n\n# Release\n\n1. Tag main.\n2. Draft the notes from NOTES.md.\n",
        "reports/scout-readme.md" to "# Refresh the README\n\nDone: install steps for pnpm 10, the new env vars, and a screenshot of the dashboard.\n\nNeeds: nothing.\n\nNext time: the screenshot script lives in scripts/shots.sh.\n",
    )

    /**
     * A bug on build-box, which is offline, with a crew report waiting on
     * another computer: its row says so (docs/design/hive.md §4). Added for
     * the `hiveAway` screen only.
     */
    fun withAwayBug(workspace: Workspace, now: Instant) {
        val api = workspace.host("build-box")?.projects?.firstOrNull() ?: Project.None
        val model = ModelChoice(Harness.ClaudeCode, "Opus 4.6", "high", modelId = "claude-opus-4-6")
        workspace.threads = workspace.threads + listOf(
            ThreadSummary(
                id = "hive-nightly", hostId = "build-box", project = api, title = "Nightly", branch = "main",
                additions = 0, deletions = 0, model = model, access = AccessMode.AcceptEdits, indicator = ChatIndicator.Idle, activity = null,
                updatedAt = now.minusSeconds(3 * 3600), preview = "Last night’s build was green.",
            ),
            ThreadSummary(
                id = "nightly-flake", hostId = "studio", project = api, title = "Chase the flaky rate-limit test", branch = "main",
                additions = 0, deletions = 0, model = model, access = AccessMode.AcceptEdits, indicator = ChatIndicator.Completed, activity = null,
                updatedAt = now.minusSeconds(20 * 60), parentId = "hive-nightly",
            ),
        )
        workspace.hive = workspace.hive + HiveMember(
            sessionId = "hive-nightly", species = "beetle", createdAtMs = now.toEpochMilli() - 86_400_000, spaceIds = emptyList(),
            githubRepos = emptyList(), needs = emptyList(), needsFrom = emptyList(), needsAtMs = null, purpose = "Keep main building every night.",
            paused = false, held = 0u, threads = emptyList(),
        )
    }

    /**
     * `demo/hive-timers.json`, a `ListAutomations` reply shared with the Rust
     * and iOS tests, with its next run moved to tomorrow 09:00 and the
     * switches the demo flipped.
     */
    fun hiveTimers(now: Instant, enabled: Map<String, Boolean>, resource: (String) -> String?): String {
        val empty = """{"automations":[]}"""
        val snapshot = resource("hive-timers.json")?.let { runCatching { parseJson(it) }.getOrNull() } as? JsonObject ?: return empty
        val tomorrow = ZonedDateTime.ofInstant(now, ZoneId.systemDefault()).plusDays(1)
            .withHour(9).withMinute(0).withSecond(0).withNano(0).toInstant()
        val automations = (snapshot["automations"] as? JsonArray).orEmpty().map { item ->
            val entry = item as? JsonObject ?: return@map item
            val automation = entry["automation"] as? JsonObject
            val id = automation?.str("id")
            val fields = entry.toMutableMap()
            if (automation != null && id != null && id in enabled) {
                fields["automation"] = JsonObject(automation + ("enabled" to JsonPrimitive(enabled.getValue(id))))
            }
            if (entry.containsKey("nextRunAt")) fields["nextRunAt"] = JsonPrimitive(tomorrow.toString())
            JsonObject(fields)
        }
        return JsonObject(snapshot + ("automations" to JsonArray(automations))).toString()
    }

    /** The demo account's GitHub repositories (`billing` is a project on the Cloud computer already). */
    val githubRepos = listOf(
        GithubRepo("acme/billing", pushedAt = 1_763_200_000_000),
        GithubRepo("acme/mobile-shell", isPrivate = true, pushedAt = 1_763_100_000_000),
        GithubRepo("acme/infra", defaultBranch = "trunk", isPrivate = true, pushedAt = 1_762_900_000_000),
    )

    const val PR54 = "https://github.com/zobeli-dev/halterio/pull/54"
    const val PR51 = "https://github.com/zobeli-dev/halterio/pull/51"
    const val PR214 = "https://github.com/acme/web-app/pull/214"
    const val PR219 = "https://github.com/acme/api/pull/219"

    /** `demo/cloud-computers.json`: a `CloudComputers` reply, shared with the iOS demo. */
    fun cloudComputers(resource: (String) -> String?): List<CloudComputer> {
        val json = resource("cloud-computers.json") ?: return emptyList()
        val o = runCatching { parseJson(json) }.getOrNull() as? JsonObject ?: return emptyList()
        return WireCloudComputers.decode(o).computers.map { it.model }
    }

    /** `demo/change-request-<repo>-<number>.json`. */
    fun changeRequest(url: String, resource: (String) -> String?): ChangeRequestDetail? {
        val parts = url.split("/")
        if (parts.size < 3) return null
        val json = resource("change-request-${parts[parts.size - 3]}-${parts.last()}.json") ?: return null
        return (runCatching { parseJson(json) }.getOrNull() as? JsonObject)?.let(ChangeRequestDetail::decode)
    }

    /** The demo's Halterio account, for the screens that show one. */
    val account = AccountInfo(
        userId = "user_demo", email = "dani@halterio-demo.dev", name = "Dani Demo",
        workspaceId = "org_demo", workspaceName = "Halterio Demo",
    )

    /**
     * The demo account's devices (Settings → Account → Devices): this phone,
     * Studio, the Mac mini, a browser and the Cloud computer; `waiting` adds a
     * computer asking to join.
     */
    fun accountMembers(waiting: Boolean): List<dev.halterio.android.account.AccountMember> {
        val approved = dev.halterio.android.account.AccountMember.Status.Approved
        val members = listOf(
            dev.halterio.android.account.AccountMember("phone-demo", "Pixel 9", "phone", "android", isThisDevice = true, status = approved),
            dev.halterio.android.account.AccountMember("studio", "Studio", "computer", "macos", status = approved),
            dev.halterio.android.account.AccountMember("mini", "Mac mini", "computer", "macos", status = approved),
            dev.halterio.android.account.AccountMember("browser-1", "Chrome on macOS", "browser", "web", status = approved),
            dev.halterio.android.account.AccountMember("cloud-1", "billing-box", "cloud", "linux", status = approved),
        )
        if (!waiting) return members
        return members + dev.halterio.android.account.AccountMember(
            "mac-7f3a", "macbook-pro-14", "computer", "macos", status = dev.halterio.android.account.AccountMember.Status.Waiting,
        )
    }

    /**
     * A phone that only paired: no Cloud. [fill] writes the whole demo, Cloud
     * included; this takes it back out.
     */
    /**
     * A Windows computer that relays its WSL distro (W7c): its own project
     * and the distro's, and a session running in the distro. Added for the
     * `wsl…` screens only, so the rest of the demo stays as it was.
     */
    fun withWslDistro(workspace: Workspace, now: Instant) {
        val site = Project("pc-site", "game-site", listOf("main"), path = "D:\\Git\\game-site")
        val engine = Project(
            "wsl-engine", "engine", listOf("main", "feat/linux-build"),
            computerId = "wsl-ubuntu", computerName = "Ubuntu (WSL)", path = "/home/dani/engine",
        )
        val dots = Project(
            "wsl-dotfiles", "dotfiles", listOf("main"), computerId = "wsl-ubuntu", computerName = "Ubuntu (WSL)", path = "/home/dani/dotfiles",
        )
        workspace.hosts = workspace.hosts + Host(
            "gaming-pc", "Gaming PC", HostKind.Desktop, "Windows", LinkState.Connected(LinkPath.Lan, 9),
            listOf(Scope.Observe, Scope.Drive, Scope.Review, Scope.Workspace), listOf(site, engine, dots), listOf("192.168.1.40:28655"), "5a0c-91e2-33bd-7f48",
            distros = listOf(RelayedComputer("wsl-ubuntu", "Ubuntu (WSL)")),
        )
        workspace.threads = workspace.threads + ThreadSummary(
            id = "wsl-build", hostId = "gaming-pc", project = engine, title = "Make the engine build on Linux",
            branch = "feat/linux-build", additions = 41, deletions = 6,
            model = ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high", modelId = "claude-opus-5-5"), access = AccessMode.AcceptEdits,
            indicator = ChatIndicator.Working, activity = "$ cargo build --release", updatedAt = now.minusSeconds(90),
            computerId = "wsl-ubuntu", computerName = dev.halterio.android.link.ffi.relayedDeviceName("Ubuntu (WSL)", "Gaming PC"),
        )
    }

    fun withoutCloud(workspace: Workspace) {
        val cloud = workspace.threads.filter { it.onCloudComputer }.map { it.id }.toSet()
        workspace.transcripts = workspace.transcripts - cloud
        workspace.threads = workspace.threads.filter { it.id !in cloud }
        workspace.cloudStates = emptyMap()
        workspace.hosts = workspace.hosts.map { host -> host.copy(scopes = host.scopes.filter { it != Scope.Cloud }) }
    }

    /**
     * Signed in with no Cloud computer (no cloud provider connected yet, or
     * one disconnected with its machines left there): what ran on them goes.
     * `answer`: what a computer says of Cloud then.
     */
    fun withoutCloudComputers(workspace: Workspace, answer: CloudUnavailable = CloudUnavailable.NO_CLOUD_COMPUTER) {
        val gone = workspace.threads.filter { it.onCloudComputer }.map { it.id }.toSet()
        workspace.transcripts = workspace.transcripts - gone
        workspace.threads = workspace.threads.filter { it.id !in gone }
        workspace.hosts = workspace.hosts.filter { !it.isCloudComputer }
        workspace.cloudStates = workspace.cloudStates.mapValues { (_, state) ->
            if (state.access.isAvailable) CloudState(CloudAccess.Unavailable(answer)) else state
        }
        workspace.accountCloud = workspace.accountCloud?.copy(computers = emptyList(), available = false)
        workspace.sandbox = workspace.sandbox.copy(records = workspace.sandbox.records - gone, account = null)
    }

    /**
     * Sign the demo in: Studio is also one of the account's computers, a Mac
     * mini is reached only through the account, and the phone reaches the
     * running Cloud computer itself (MC2), unless `reachesCloud` is false:
     * then it stays behind Studio, which relays it (MC1).
     */
    fun signIn(workspace: Workspace, resource: (String) -> String?, reachesCloud: Boolean = true) {
        val notes = Project("notes", "notes", listOf("main"), path = "/Users/dani/notes")
        val billing = Project(
            "billing", "billing", listOf("main", "feat/invoices"), githubRepo = "acme/billing", path = "/home/halterio/repos/billing",
        )
        val computers = cloudComputers(resource)
        workspace.accountCloud = AccountCloud(
            available = true, loaded = true, computers = computers, limit = 4,
            machines = listOf(CloudMachine("default", 4, 8), CloudMachine("large", 8, 16)),
        )
        workspace.hosts = workspace.hosts.map { if (it.id == "studio") it.copy(onAccount = true) else it } + listOf(
            Host(
                "mini", "Mac mini", HostKind.Desktop, "macOS", LinkState.Connected(LinkPath.Relay, 92),
                Scope.phoneDefaults, listOf(notes), emptyList(), "", paired = false, onAccount = true,
            ),
        )
        if (!reachesCloud) return
        workspace.hosts = workspace.hosts + listOf(
            Host(
                "cloud-1", computers.firstOrNull()?.name ?: "Cloud computer", HostKind.Cloud, "Linux",
                LinkState.Connected(LinkPath.Internet, 64), listOf(Scope.Observe, Scope.Drive, Scope.Review, Scope.Workspace), listOf(billing),
                listOf("wss://m-6f1d2a90-28655.on.boat.dev"), "c1d0-88a2-4be7-93f5",
                paired = true, onAccount = false, cloudComputerId = computers.firstOrNull()?.id, scopeSource = ScopeSource.Host,
            ),
        )
        // Its sessions are the Cloud computer's own now, not Studio's relay.
        workspace.threads = workspace.threads.map { if (it.computerId == "cloud-1") it.copy(hostId = "cloud-1", computerId = null) else it }
    }

    fun fill(workspace: Workspace, now: Instant, resource: (String) -> String?) {
        val webApp = Project("web-app", "web-app", listOf("main", "fix/token-refresh", "feat/dark-mode"), path = "/Users/dani/code/web-app")
        val tokens = Project("design-tokens", "design-tokens", listOf("main", "feat/ios-tokens"), path = "/Users/dani/code/design-tokens")
        val api = Project("api", "api", listOf("main", "feat/rate-limit"), path = "/srv/code/api")
        val docs = Project("docs-site", "docs-site", listOf("main"), path = "/Users/dani/code/docs-site")
        val halterio = Project("halterio", "halterio", listOf("main", "feat/ios-app"), path = "/Users/dani/code/halterio")
        fun ago(seconds: Long) = now.minusSeconds(seconds)

        workspace.hosts = listOf(
            Host(
                "studio", "Studio", HostKind.Desktop, "macOS", LinkState.Connected(LinkPath.Tailnet, 18),
                // Studio lets the phone add projects; Air doesn't.
                listOf(Scope.Observe, Scope.Drive, Scope.Review, Scope.Workspace, Scope.Cloud), listOf(webApp, halterio, docs),
                listOf("100.96.31.50:28655", "studio.tail1234.ts.net:28655"), "43e3-ee79-7d20-fc3d",
            ),
            Host(
                "air", "Air", HostKind.Laptop, "macOS", LinkState.Connected(LinkPath.Lan, 6),
                listOf(Scope.Observe, Scope.Drive, Scope.Review), listOf(tokens),
                listOf("192.168.1.24:28655"), "9b1c-04aa-e270-5d83",
            ),
            Host(
                "build-box", "build-box", HostKind.Server, "Linux", LinkState.Offline(ago(2 * 3600)),
                listOf(Scope.Observe, Scope.Drive), listOf(api),
                listOf("build-box.tail1234.ts.net:28655"), "77d0-3f12-a9c4-0e6b",
            ),
        )

        // Cloud through a paired computer (MC1): Studio may use it, Air
        // hasn't been given the scope, build-box is offline.
        workspace.phoneName = "Pixel"
        workspace.cloudStates = mapOf(
            "studio" to CloudState(CloudAccess.Available, cloudComputers(resource)),
            "air" to CloudState(CloudAccess.Unavailable(CloudUnavailable.MISSING_SCOPE)),
        )

        val opus = ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high", modelId = "claude-opus-5-5")
        val codex = ModelChoice(Harness.Codex, "GPT-5.5", "medium", modelId = "gpt-5.5")
        workspace.catalog = DemoData.catalog
        workspace.catalogs = workspace.hosts.associate { it.id to DemoData.catalog }

        workspace.threads = listOf(
            ThreadSummary(
                "fix-auth", "studio", webApp, "Fix auth token refresh", "fix/token-refresh", 100, 8, opus, AccessMode.AcceptEdits,
                ChatIndicator.AwaitingInput, null, ago(40),
                pending = PendingRequest("req-1", Harness.ClaudeCode, PendingRequest.Kind.Permission("pnpm add -D msw@2")),
            ),
            ThreadSummary(
                "ios-tokens", "air", tokens, "Sync color tokens to iOS", "feat/ios-tokens", 12, 0, codex, AccessMode.AcceptEdits,
                ChatIndicator.Errored, null, ago(6 * 60),
            ),
            ThreadSummary(
                "dark-mode", "studio", webApp, "Add dark mode toggle", "feat/dark-mode", 23, 4, codex, AccessMode.AcceptEdits,
                ChatIndicator.Working, "Editing src/theme/toggle.tsx…", ago(4 * 60),
            ),
            ThreadSummary(
                "rate-limit", "build-box", api, "Rate limiter for /v2 endpoints", "feat/rate-limit", 210, 31, opus,
                AccessMode.AcceptEdits, ChatIndicator.Working, "$ cargo test -p limiter", ago(11 * 60),
                pullRequest = 219, pullRequestUrl = PR219,
            ),
            ThreadSummary(
                "review-214", "studio", webApp, "Review PR #214", "main", 0, 0, opus, AccessMode.ReadOnly,
                ChatIndicator.Idle, null, ago(26 * 3600), pullRequest = 214, pullRequestUrl = PR214,
            ),
            ThreadSummary(
                "ios-app", "studio", halterio, "Build the iOS app", "feat/ios-app", 0, 0, opus, AccessMode.AcceptEdits,
                ChatIndicator.Idle, null, ago(7 * 60), pullRequest = 54, pullRequestUrl = PR54,
            ),
            ThreadSummary(
                "docs-search", "studio", docs, "Search results page layout", "main", 0, 0,
                ModelChoice(Harness.Pi, "Default", "medium"), AccessMode.AcceptEdits, ChatIndicator.Idle, null, ago(3 * 86400),
                continuedTo = ContinuationLink("docs-search-air", "Air", "Search results page layout (continued)", ago(2 * 86400).toEpochMilli(), false),
            ),
            // The same work, continued on Air (DAN-130).
            ThreadSummary(
                "docs-search-air", "air", docs, "Search results page layout (continued)", "halterio/still-lark", 0, 0,
                ModelChoice(Harness.Pi, "Default", "medium"), AccessMode.AcceptEdits, ChatIndicator.Idle, null, ago(2 * 86400),
                continuedFrom = ContinuationLink("docs-search", "Studio", "Search results page layout", ago(2 * 86400).toEpochMilli(), false),
            ),
            // Side chats the iOS app session started (Phase 7 O4): one asks, one runs, one is done.
            ThreadSummary(
                "ios-snapshots", "studio", halterio, "Write snapshot tests", "halterio/snapshot-tests", 64, 0,
                ModelChoice(Harness.ClaudeCode, "Haiku 5.5", "low", modelId = "claude-haiku-5-5"), AccessMode.AcceptEdits, ChatIndicator.AwaitingInput, null, ago(3 * 60),
                pending = PendingRequest(
                    "req-2", Harness.ClaudeCode,
                    PendingRequest.Kind.Question("Record new snapshots, or keep the old ones?", listOf("Record new", "Keep old")),
                    questionId = "q-1", options = listOf("Record new", "Keep old"),
                ),
                parentId = "ios-app",
            ),
            ThreadSummary(
                "ios-icons", "studio", halterio, "Export the app icon set", "feat/ios-app", 0, 0, codex, AccessMode.AcceptEdits,
                ChatIndicator.Working, "Editing Assets.xcassets…", ago(60), parentId = "ios-app",
            ),
            ThreadSummary(
                "ios-readme", "studio", halterio, "Update the README", "halterio/readme", 18, 3,
                ModelChoice(Harness.ClaudeCode, "Haiku 5.5", "low", modelId = "claude-haiku-5-5"), AccessMode.AcceptEdits, ChatIndicator.Completed, null, ago(5 * 60),
                parentId = "ios-app",
            ),
            // Sessions on Studio's Cloud computers (MC1): one running, one on
            // the computer that is asleep.
            ThreadSummary(
                "cloud-billing", "studio", api, "Migrate the billing webhooks", "halterio/amber-fjord", 74, 19, opus,
                AccessMode.AcceptEdits, ChatIndicator.Working, "$ cargo test -p billing", ago(3 * 60),
                computerId = "cloud-1", computerName = "Cloud computer", onCloudComputer = true,
            ),
            ThreadSummary(
                "cloud-flaky", "studio", webApp, "Find the flaky checkout test", "halterio/quiet-dune", 6, 2, codex,
                AccessMode.AcceptEdits, ChatIndicator.Idle, null, ago(5 * 3600),
                computerId = "cloud-2", computerName = "Cloud computer 2", onCloudComputer = true,
            ),
        )

        workspace.pullRequests = listOf(
            PullRequestListing(PR54, "studio", 54, "iOS app, phase iOS-1: design and every screen on demo data", ago(7 * 60)),
            PullRequestListing(PR219, "build-box", 219, "Token-bucket rate limiter for /v2", ago(11 * 60)),
            PullRequestListing(PR214, "studio", 214, "useSession without re-renders on token refresh", ago(26 * 3600)),
            PullRequestListing(PR51, "studio", 51, "Harden Direct Link: connection caps, key check, audit events, tailnet default", ago(3 * 3600)),
        )
        // build-box is offline: the phone still has what it fetched before.
        changeRequest(PR219, resource)?.let {
            workspace.changeRequests = workspace.changeRequests + (PR219 to CachedChangeRequest(it, ago(2 * 3600)))
        }

        fun user(id: String, text: String) = TranscriptEntry.User(id, text)
        fun assistant(id: String, text: String) = TranscriptEntry.Assistant(id, text)
        fun tools(id: String, vararg lines: ToolLine) = TranscriptEntry.Tools(id, lines.toList())
        val read = ToolLine.Verb.Read
        val ran = ToolLine.Verb.Ran
        val edited = ToolLine.Verb.Edited
        workspace.transcripts = mapOf(
            "ios-app" to listOf(
                user("u1", "Open a PR for the iOS app."),
                tools("t1", ToolLine("t1a", ran, "gh pr create --base main --head feat/ios-app", "https://github.com/zobeli-dev/halterio/pull/54")),
                assistant("a1", "Opened #54: iOS app, phase iOS-1. No checks run for `apps/ios`, so it's mergeable as soon as you're happy with it."),
            ),
            "fix-auth" to listOf(
                user("u1", "Refresh tokens aren't rotated after a 401. Fix it and add a test that covers the retry."),
                assistant(
                    "a1",
                    "The interceptor retries with the old token, so the second request fails too. I'll rotate it in `refreshSession()` and replay the queued requests.",
                ),
                tools(
                    "t1",
                    ToolLine("t1a", read, "4 files", "src/auth/refresh.ts, src/auth/store.ts, src/http/client.ts, src/auth/session.ts"),
                    ToolLine("t1b", ToolLine.Verb.Searched, "2 patterns", "refreshToken, retry("),
                    ToolLine("t1c", edited, "src/auth/refresh.ts", null, 42, 6),
                    ToolLine("t1d", edited, "src/auth/refresh.test.ts", null, 58),
                ),
                assistant("a2", "The test needs request mocking, so I'm adding `msw` as a dev dependency, then running the auth suite."),
            ),
            "ios-tokens" to listOf(
                user("u1", "Export the color tokens to an iOS asset catalog."),
                tools(
                    "t1",
                    ToolLine("t1a", edited, "scripts/export-ios.ts", null, 12),
                    ToolLine("t1b", ran, "pnpm export:ios", "Error: Cannot find module 'plist'", failed = true),
                ),
                assistant("a1", "The export script needs the `plist` package, which isn't installed on Air. Should I add it, or write the JSON by hand?"),
            ),
            "dark-mode" to listOf(
                user("u1", "Add a dark mode toggle to the settings page. Persist it."),
                tools("t1", ToolLine("t1a", read, "6 files"), ToolLine("t1b", edited, "src/theme/toggle.tsx", null, 23, 4)),
                assistant("a1", "The toggle is in. Now wiring it to `localStorage` so the choice survives a reload."),
            ),
            "rate-limit" to listOf(
                user("u1", "Add a token-bucket rate limiter to every /v2 route, 100 requests a minute per key."),
                assistant("a1", "Running the limiter's tests now."),
            ),
            "review-214" to listOf(
                user("u1", "Review PR #214."),
                assistant(
                    "a1",
                    "Looks good overall. Two notes: the new `useSession` hook re-renders on every token refresh, and the migration drops an index the reports page still uses.",
                ),
            ),
            "cloud-billing" to listOf(
                user("u1", "Move the billing webhooks to the v2 handler and keep the old route answering for a week."),
                tools(
                    "t1",
                    ToolLine("t1a", read, "5 files"),
                    ToolLine("t1b", edited, "src/billing/webhooks.rs", null, 61, 19),
                    ToolLine("t1c", edited, "src/routes/v1.rs", null, 13),
                ),
                assistant(
                    "a1",
                    "The v2 handler takes every event now, and `/v1/billing/hook` forwards to it with a deprecation header. Running the billing tests.",
                ),
            ),
            "cloud-flaky" to listOf(
                user("u1", "The checkout test fails about one run in ten. Find out why."),
                assistant(
                    "a1",
                    "It races the cart's debounce: the test clicks Pay before the total settles. I pinned the clock in the test; 200 runs in a row pass.",
                ),
            ),
            "docs-search" to listOf(
                user("u1", "Why does the search results page jump when results load?"),
                assistant("a1", "The skeleton rows are 48pt and real rows are 56pt. Matching the heights removes the jump."),
            ),
            "docs-search-air" to listOf(
                user("u1", "Why does the search results page jump when results load?"),
                assistant("a1", "The skeleton rows are 48pt and real rows are 56pt. Matching the heights removes the jump."),
                user("u2", "Check it on the small laptop screen too."),
                assistant("a2", "At 1280 points wide the rows are the same height, so nothing jumps there either."),
            ),
        )
        hive(workspace, now, webApp, halterio, docs, opus, codex)

        // Snoozed until tomorrow morning: on the Snoozed shelf (T21).
        val zone = java.time.ZoneId.systemDefault()
        val morning = now.atZone(zone).toLocalDate().plusDays(1).atTime(9, 0).atZone(zone).toInstant()
        workspace.snoozes = mapOf("review-214" to morning.toEpochMilli())

        fun hunk(text: String) = DiffLine(DiffLine.Kind.Hunk, null, text)
        fun ctx(n: Int, text: String) = DiffLine(DiffLine.Kind.Context, n, text)
        fun add(n: Int, text: String) = DiffLine(DiffLine.Kind.Added, n, text)
        fun del(n: Int, text: String) = DiffLine(DiffLine.Kind.Removed, n, text)
        workspace.diffs = mapOf(
            "fix-auth" to listOf(
                DiffFile(
                    "src/auth/refresh.ts", 42, 6,
                    listOf(
                        hunk("@@ -18,9 +18,14 @@ export async function request"),
                        del(18, "-  const res = await fetch(url, init);"),
                        add(18, "+  const res = await fetch(url, withSession(init));"),
                        ctx(19, "   if (res.status === 401) {"),
                        del(20, "-    return retry(init);"),
                        add(20, "+    const next = await refreshSession();"),
                        add(21, "+    store.rotate(next.refreshToken);"),
                        add(22, "+    return replayQueued(next.accessToken);"),
                        ctx(23, "   }"),
                        ctx(24, "   return res;"),
                        hunk("@@ -61,3 +66,21 @@"),
                        add(66, "+function replayQueued(token: string) {"),
                        add(67, "+  const pending = queue.drain();"),
                        add(68, "+  return Promise.all(pending.map((r) => r.retry(token)));"),
                        add(69, "+}"),
                    ),
                ),
                DiffFile(
                    "src/auth/refresh.test.ts", 58, 0,
                    listOf(
                        hunk("@@ -0,0 +1,58 @@"),
                        add(1, "+import { describe, expect, it } from \"vitest\";"),
                        add(2, "+import { request } from \"./refresh\";"),
                        add(3, "+"),
                        add(4, "+describe(\"401 retry\", () => {"),
                        add(5, "+  it(\"rotates the refresh token once\", async () => {"),
                    ),
                    DiffFile.Status.Added,
                ),
                DiffFile("package.json", 1, 0, listOf(hunk("@@ -31,6 +31,7 @@"), ctx(31, "     \"vitest\": \"^3.2.0\","), add(32, "+    \"msw\": \"^2.6.4\","))),
                DiffFile("pnpm-lock.yaml", 48, 2, listOf(hunk("@@ -1204,6 +1204,52 @@"), add(1204, "+  msw@2.6.4:"))),
            ),
            "dark-mode" to listOf(
                DiffFile(
                    "src/theme/toggle.tsx", 23, 4,
                    listOf(
                        hunk("@@ -1,8 +1,27 @@"),
                        del(1, "-export function Toggle() { return null; }"),
                        add(1, "+export function Toggle() {"),
                        add(2, "+  const [dark, setDark] = useStoredState(\"theme\", false);"),
                    ),
                ),
            ),
            "ios-tokens" to listOf(DiffFile("scripts/export-ios.ts", 12, 0, listOf(hunk("@@ -0,0 +1,12 @@"), add(1, "+import plist from \"plist\";")), DiffFile.Status.Added)),
            "rate-limit" to listOf(
                DiffFile("src/limiter/bucket.rs", 160, 0, listOf(hunk("@@ -0,0 +1,160 @@"), add(1, "+pub struct TokenBucket {")), DiffFile.Status.Added),
                DiffFile(
                    "src/routes/v2.rs", 50, 31,
                    listOf(hunk("@@ -12,40 +12,59 @@"), add(12, "+    .layer(RateLimit::per_key(100, Duration::from_secs(60)))")),
                ),
            ),
        )
    }
}
