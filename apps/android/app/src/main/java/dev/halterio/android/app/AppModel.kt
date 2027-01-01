package dev.halterio.android.app

import dev.halterio.android.model.DemoCloudUse
import dev.halterio.android.model.DemoProviders
import dev.halterio.android.model.DemoSandbox
import android.content.Intent
import android.net.Uri
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.FormatAlignLeft
import androidx.compose.material.icons.rounded.DesktopMac
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.vector.ImageVector
import dev.halterio.android.BuildConfig
import dev.halterio.android.account.AccountModel
import dev.halterio.android.link.LiveBackend
import dev.halterio.android.link.ffi.cloudWakingText
import dev.halterio.android.lock.AppLock
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.DemoData
import dev.halterio.android.model.applyRequestFixture
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import dev.halterio.android.notifications.NotificationRules
import dev.halterio.android.screens.FolderPurpose
import dev.halterio.android.screens.ProjectRoute
import dev.halterio.android.screens.ProviderRoute
import dev.halterio.android.voice.VoiceMode
import dev.halterio.android.voice.VoiceModel
import dev.halterio.android.wallpaper.WallpaperEffect
import dev.halterio.android.wallpaper.WallpaperStore
import dev.halterio.android.account.AccountLockState
import dev.halterio.android.account.JoinRequest
import java.time.Instant
import java.util.UUID

val LocalApp = staticCompositionLocalOf<AppModel> { error("No AppModel") }

/**
 * What the app was launched with, the counterpart of the iOS launch
 * arguments: intent extras (`adb shell am start … --es screen thread`) or,
 * in debug builds, `halterio://demo?screen=thread&effect=halftone&speed=0`.
 */
data class LaunchOptions(
    /** Opens a screen on the scripted demo, for captures and UI checks. */
    val screen: String? = null,
    val demo: Boolean = false,
    val demoSpeed: Double = 1.0,
    val requestFixture: String? = null,
    val effect: String? = null,
    /** Live-mode equivalents of `screen`. */
    val tab: String? = null,
    val openChat: String? = null,
    /** Start pairing with a link (the emulator has no useful camera). */
    val pairOffer: String? = null,
    /** `Activity` opens the pull request's second tab. */
    val prTab: String? = null,
    /** The demo signed in to its Halterio account (also any `account…` screen). */
    val demoAccount: Boolean = false,
    /** The demo's cloud provider accounts, over the screen's own: a [DemoProviders.State] by name. */
    val demoProvider: String? = null,
    /** How the demo's account lets agents use Cloud, over the screen's own: a [DemoCloudUse.State] by name. */
    val demoCloudUse: String? = null,
    /** Debug builds only: another edge (local or staging) than Halterio's own. */
    val edgeUrl: String? = null,
    /** Debug builds only: `user@org` on a local edge in dev auth (the test rig); no sign-in, nothing stored. */
    val devAccount: String? = null,
    /** Debug demo: `denied` shows Settings → Notifications as Android turned notifications off. */
    val notificationPermission: String? = null,
    /** Debug builds only: a WAV file on the phone that voice mode "records" instead of the microphone. */
    val voiceInputFile: String? = null,
) {
    val isDemo: Boolean get() = screen != null || demo

    /** Whether the demo shows its Halterio account. */
    val demoSignedIn: Boolean get() = demoAccount || screen?.startsWith("account") == true || demoCloudRelayed || screen == "voice" ||
        screen?.startsWith("sandbox") == true ||
        // The project screen's GitHub rows are the account's.
        screen in setOf("projectPickerCloud", "projectGithub", "projectClone", "addProject")

    /**
     * The `cloud…` screens: Cloud comes with the account, here through a
     * computer that relays it rather than reached by the phone itself.
     */
    val demoCloudRelayed: Boolean get() = screen?.startsWith("cloud") == true

    /** The cloud providers the demo's account has connected: `demoProvider`, else the screen's own. */
    val demoProviders: DemoProviders.State
        get() = DemoProviders.State.of(demoProvider) ?: when (screen) {
            "accountComputersNone", "accountProvidersNone", "accountProviderConnect", "accountProviderKey", "accountProviderServer",
            "accountProviderMissing" -> DemoProviders.State.None
            "accountComputersReconnect", "accountProvidersReconnect" -> DemoProviders.State.Reconnect
            "accountProviders" -> DemoProviders.State.Several
            else -> DemoProviders.State.Connected
        }

    /** How the demo's account lets agents use Cloud: `demoUse`, else the screen's own. */
    val demoUse: DemoCloudUse.State
        get() = DemoCloudUse.State.of(demoCloudUse) ?: when (screen) {
            "accountComputersWarning" -> DemoCloudUse.State.Warning
            "accountComputersOld" -> DemoCloudUse.State.Old
            "accountCloudUseMax" -> DemoCloudUse.State.Max
            "accountCloudUseNever" -> DemoCloudUse.State.Never
            else -> DemoCloudUse.State.Usual
        }

    /** The `wsl…` screens add a Windows computer that relays a WSL distro (W7c). */
    val demoWslDistro: Boolean get() = screen?.startsWith("wsl") == true || screen == "projectPickerWsl"

    companion object {
        fun from(intent: Intent?): LaunchOptions {
            val data = intent?.data
            if (BuildConfig.DEBUG && data?.scheme == "halterio" && data.host == "demo") return from(data)
            val bundle = intent?.extras ?: return LaunchOptions()
            return fromExtras(bundle.keySet().associateWith { @Suppress("DEPRECATION") bundle.get(it) }, BuildConfig.DEBUG)
        }

        /**
         * The launch extras the capture scripts and tests send (`adb shell am start -e …`).
         * `MainActivity` is exported, so any app on the phone can send them too (M-03): a
         * release build reads none, and a debug build's `pairOffer` still asks first (M-02).
         */
        fun fromExtras(extras: Map<String, Any?>, debug: Boolean): LaunchOptions {
            if (!debug) return LaunchOptions()
            fun string(key: String) = extras[key] as? String
            fun flag(key: String) = extras[key] == true || extras[key] == "YES"
            return LaunchOptions(
                screen = string("screen"),
                demo = flag("demo"),
                requestFixture = string("requestFixture"),
                demoSpeed = string("demoSpeed")?.toDoubleOrNull() ?: (extras["demoSpeed"] as? Number)?.toDouble() ?: 1.0,
                effect = string("effect"),
                tab = string("tab"),
                openChat = string("openChat"),
                pairOffer = string("pairOffer"),
                prTab = string("prTab"),
                demoAccount = flag("demoAccount"),
                demoProvider = string("demoProvider"),
                demoCloudUse = string("demoUse"),
                edgeUrl = string("edgeURL"),
                devAccount = string("devAccount"),
                notificationPermission = string("notificationPermission"),
                voiceInputFile = string("voiceInputFile"),
            )
        }

        fun from(uri: Uri) = LaunchOptions(
            screen = uri.getQueryParameter("screen"),
            demo = true,
            requestFixture = uri.getQueryParameter("requestFixture"),
            demoSpeed = uri.getQueryParameter("speed")?.toDoubleOrNull() ?: 1.0,
            effect = uri.getQueryParameter("effect"),
            prTab = uri.getQueryParameter("prTab"),
            demoAccount = uri.getQueryParameter("account") == "1",
            demoProvider = uri.getQueryParameter("provider"),
            demoCloudUse = uri.getQueryParameter("use"),
            notificationPermission = uri.getQueryParameter("notificationPermission"),
            voiceInputFile = uri.getQueryParameter("voiceInput"),
        )
    }
}

/** The demo's device asking to join the account (the `accountLock…` and `account…` screens). */
private val DEMO_JOIN_REQUEST = JoinRequest("mac-7f3a", "macbook-pro-14", "computer", "macos", "0270-9976-0021-4552")

/** App-wide navigation and the two stores every screen reads. Main thread. */
class AppModel(
    val workspace: Workspace,
    val wallpaper: WallpaperStore,
    /** Paired computers and the account's; null in the demo. */
    val live: LiveBackend? = null,
    val options: LaunchOptions = LaunchOptions(),
    /** The Halterio account: signed in or not (scripted in the demo). */
    val account: AccountModel = AccountModel.demo(null),
    /** Phone voice mode: dictation into the composers, Settings → Voice. */
    val voice: VoiceModel = VoiceModel.demo(workspace),
    /** Settings → Security: the optional fingerprint or face lock (§4.4a). */
    val lock: AppLock = AppLock.demo(null),
) {
    /** Links and notification taps that came while locked, applied in order after the unlock. */
    private val held = mutableListOf<() -> Unit>()

    init {
        lock.onUnlock = {
            val links = held.toList()
            held.clear()
            links.forEach { it() }
        }
        voice.editDraft = { threadId, edit -> setDraft(threadId, edit(drafts[threadId].orEmpty())) }
    }

    enum class Tab(val title: String, val icon: ImageVector, val wire: String) {
        Threads("Sessions", Icons.AutoMirrored.Rounded.FormatAlignLeft, "threads"),
        Computers("Computers", Icons.Rounded.DesktopMac, "computers"),
        Settings("Settings", Icons.Rounded.Settings, "settings"),
    }

    sealed interface Route {
        data class Thread(val id: String, val showChanges: Boolean = false, val showSideChats: Boolean = false) : Route
        data class Computer(val id: String) : Route
        data class PullRequest(val url: String, val hostId: String) : Route
        data object Account : Route
        data object Appearance : Route
        data object Notifications : Route
        data object Voice : Route

        /** "How agents use Cloud", from the Computers tab. */
        data object CloudUse : Route
    }

    /** What New session starts with (from **+**, or a computer's project). */
    data class NewThreadRequest(
        val hostId: String? = null,
        val projectId: String? = null,
        /** Start with Run on → Cloud. */
        val cloud: Boolean = false,
        val id: String = UUID.randomUUID().toString(),
    )

    /** A scanned or opened `halterio://pair?…` link, not checked yet. */
    data class PairingRequest(val uri: String? = null, val id: String = UUID.randomUUID().toString())

    var tab by mutableStateOf(Tab.Threads)
    val paths = mutableStateMapOf<Tab, List<Route>>()
    var newThread by mutableStateOf<NewThreadRequest?>(null)
    var pairing by mutableStateOf<PairingRequest?>(null)

    /** The composer (a session id, or New session's key) whose model picker a demo screen opens. */
    var pickerOpenFor by mutableStateOf<String?>(null)

    /** Captures: New session opens its project screen, at these pages. */
    var demoProjectPicker by mutableStateOf(false)
    var demoProjectRoute by mutableStateOf(listOf<ProjectRoute>())

    /** Captures: the Cloud section opens the cloud provider sheet at these pages. */
    var demoProviderSheet by mutableStateOf<List<ProviderRoute>?>(null)

    /** Captures: "How agents use Cloud" opens asking for the maximum. */
    var demoAsksMaximum by mutableStateOf(false)

    /** A demo screen's draft for a session, taken when the session opens. */
    val draftSeeds = mutableMapOf<String, String>()

    /** Captures: the Sandbox sheet a session opens with, and the composer focused (the keyboard up). */
    var demoSandboxSheet by mutableStateOf<dev.halterio.android.screens.SandboxSheetRequest?>(null)
    var demoFocusComposer by mutableStateOf(false)

    /**
     * Each session's unsent composer text, by session id: here, not in the
     * screen, so leaving a session and opening it again finds the draft. It
     * goes when sent (the composer empties it).
     */
    val drafts = mutableStateMapOf<String, String>()

    fun setDraft(threadId: String, text: String) {
        if (text.isEmpty()) drafts.remove(threadId) else drafts[threadId] = text
    }

    /** The session whose Snooze sheet is open (T21). */
    var snoozing by mutableStateOf<String?>(null)

    /** The bug whose Overview sheet is up (docs/design/hive.md §6). */
    var hiveOverview by mutableStateOf<String?>(null)

    /**
     * Split view (tablets, unfolded phones; set by RootView): the tab's root is a sidebar
     * beside its stack, so a row picked there replaces what the pane shows ([select]).
     */
    var isSplit by mutableStateOf(false)

    fun path(tab: Tab): List<Route> = paths[tab].orEmpty()

    /** The session the Sessions pane shows (split view marks its row). */
    val openThreadId: String?
        get() = (path(Tab.Threads).lastOrNull { it is Route.Thread } as? Route.Thread)?.id

    val showsTabBar: Boolean get() = path(tab).isEmpty()

    fun push(route: Route) {
        paths[tab] = path(tab) + route
    }

    /** Back: the top screen of the current tab. False when there's nothing to pop. */
    fun pop(): Boolean {
        val stack = path(tab)
        if (stack.isEmpty()) return false
        paths[tab] = stack.dropLast(1)
        return true
    }

    /** A row of the current tab's root list opened [route]: pushed on a phone, in place of the pane's stack in split view. */
    fun select(route: Route) {
        paths[tab] = Adaptive.select(path(tab), route, isSplit)
    }

    /** A session row in the Sessions list. */
    fun selectThread(id: String, showOverview: Boolean = false) {
        select(Route.Thread(id))
        if (showOverview) hiveOverview = id
    }

    /** A side chat's row in the Sessions list: in split view its parent and it replace the pane's stack. */
    fun selectSideChat(childId: String, parentId: String) {
        if (isSplit) paths[tab] = listOf(Route.Thread(parentId), Route.Thread(childId)) else openSideChat(childId, parentId)
    }

    fun openThread(id: String, showChanges: Boolean = false, showOverview: Boolean = false) {
        push(Route.Thread(id, showChanges))
        if (showOverview) hiveOverview = id
    }

    /** A side chat, on top of its parent, so Back lands on the parent. */
    fun openSideChat(childId: String, parentId: String) {
        if ((path(tab).lastOrNull() as? Route.Thread)?.id != parentId) push(Route.Thread(parentId))
        push(Route.Thread(childId))
    }

    /** After New session sends: show the session on the Sessions tab. */
    fun showNewThread(id: String) {
        tab = Tab.Threads
        paths[Tab.Threads] = listOf(Route.Thread(id))
    }

    fun handle(uri: Uri) {
        // A sign-in coming back from the browser (`halterio://auth/callback?…`) finishes even while
        // locked: it shows nothing until the unlock, and can't wait (coming back without it ends it).
        if (account.isCallback(uri)) {
            account.handleCallback(uri)
            return
        }
        if (lock.isLocked) {
            held += { handle(uri) }
            return
        }
        if (uri.scheme == "halterio" && uri.host == "pair") pairing = PairingRequest(uri.toString())
        // A join request's notification (account lock): Settings, where Approve and Deny are.
        if (uri.scheme == "halterio" && uri.host == "settings") tab = Tab.Settings
        // A notification tapped (`halterio://thread/<host>/<chat>`).
        NotificationRules.parseThreadUri(uri.toString())?.let { (hostId, threadId) -> openFromNotification(hostId, threadId) }
    }

    /** A notification was tapped: the session on the Sessions tab, over whatever was open. */
    fun openFromNotification(hostId: String, threadId: String) {
        if (lock.isLocked) {
            held += { openFromNotification(hostId, threadId) }
            return
        }
        newThread = null
        pairing = null
        hiveOverview = null
        snoozing = null
        tab = Tab.Threads
        if ((path(Tab.Threads).lastOrNull() as? Route.Thread)?.id == threadId) return
        paths[Tab.Threads] = listOf(Route.Thread(threadId))
    }

    /** A send waking the asleep Cloud computer `device`, held still for captures. */
    private fun holdWaking(threadId: String, device: String) {
        val state = workspace.cloudStates["studio"] ?: return
        val computer = state.computers.firstOrNull { it.deviceId == device } ?: return
        workspace.cloudStates = workspace.cloudStates +
            ("studio" to state.copy(computers = state.computers.map { if (it.deviceId == device) it.copy(state = "starting") else it }))
        workspace.update(threadId) { it.copy(indicator = ChatIndicator.Working, activity = cloudWakingText(computer.name)) }
        workspace.append(TranscriptEntry.User("u2", "Run it 500 more times to be sure."), threadId)
    }

    fun applyLaunchOptions() {
        WallpaperEffect.of(options.effect)?.let { wallpaper.effect = it }
        Tab.entries.firstOrNull { it.wire == options.tab }?.let { tab = it }
        options.openChat?.let { openThread(it) }
        options.pairOffer?.let {
            tab = Tab.Computers
            pairing = PairingRequest(it)
        }
        if (BuildConfig.DEBUG && workspace.isDemo) options.requestFixture?.let { workspace.applyRequestFixture(it) }
        when (options.screen) {
            "thread" -> openThread("fix-auth")
            // The phone composer (docs/design/mobile-app.md): the model picker, files, the "/" list.
            "modelPicker" -> { pickerOpenFor = "fix-auth"; openThread("fix-auth") }
            "newModelPicker" -> { pickerOpenFor = "new"; newThread = NewThreadRequest("studio", "web-app") }
            "codexPicker" -> { pickerOpenFor = "dark-mode"; openThread("dark-mode") }
            "attachments" -> { DemoAttachments.seed(workspace, "fix-auth"); openThread("fix-auth") }
            "newAttachments" -> { DemoAttachments.seedDraft(workspace, "new"); newThread = NewThreadRequest("studio", "web-app") }
            "slashCommands" -> { draftSeeds["fix-auth"] = "/"; openThread("fix-auth") }
            // New session's project screen (§4.5b): the list, on a Cloud computer
            // with GitHub repositories, and the pages that add one.
            "projectPicker" -> openProjectPicker("studio", "web-app")
            "projectPickerCloud" -> openProjectPicker("cloud-1", "billing")
            "projectPickerWsl" -> openProjectPicker("gaming-pc", "wsl-engine")
            "addProject" -> openProjectPicker("studio", "web-app", ProjectRoute.Add)
            "addProjectBlocked" -> openProjectPicker("air", "design-tokens", ProjectRoute.Add)
            "projectFolders" -> openProjectPicker("studio", "web-app", ProjectRoute.Add, ProjectRoute.Folders(FolderPurpose.Project))
            "projectClone" -> openProjectPicker("studio", "web-app", ProjectRoute.Add, ProjectRoute.Clone("acme/mobile-shell"))
            "projectGithub" -> openProjectPicker("studio", "web-app", ProjectRoute.Add, ProjectRoute.Github)
            "changes" -> openThread("fix-auth", showChanges = true)
            "parentThread" -> openThread("ios-app")
            "sideChats" -> push(Route.Thread("ios-app", showSideChats = true))
            "sideChat" -> openSideChat("ios-snapshots", "ios-app")
            "continued" -> openThread("docs-search-air")
            "continuedOriginal" -> openThread("docs-search")
            "pullRequest" -> push(Route.PullRequest(DemoData.PR54, "studio"))
            "pullRequestReview" -> { tab = Tab.Threads; push(Route.PullRequest(DemoData.PR214, "studio")) }
            "pullRequestBlocked" -> { tab = Tab.Threads; push(Route.PullRequest(DemoData.PR219, "build-box")) }
            "newThread" -> newThread = NewThreadRequest("studio", "web-app")
            // Cloud through a paired computer (MC1).
            "cloudNewThread" -> newThread = NewThreadRequest("studio", "web-app", cloud = true)
            "cloudMissing" -> newThread = NewThreadRequest("air", "design-tokens", cloud = true)
            "cloudThread" -> openThread("cloud-billing")
            "cloudAsleep" -> openThread("cloud-flaky")
            "cloudWaking" -> {
                holdWaking("cloud-flaky", "cloud-2")
                openThread("cloud-flaky")
            }
            // The Hive (H5): the section is on the Sessions tab.
            "hiveSettingUp" -> openThread("hive-lumen")
            "hiveBug" -> openThread("hive-scout")
            "hiveOverview" -> openThread("hive-scout", showOverview = true)
            // H6–H17: a paused bug's Overview, a bug whose computer is away, a bug's proposal of a bug.
            "hivePaused" -> openThread("hive-quill", showOverview = true)
            "hiveAway" -> { DemoData.withAwayBug(workspace, Instant.now()); tab = Tab.Threads }
            "hiveProposal" -> openThread("hive-scout")
            "computers" -> tab = Tab.Computers
            // Signed in to Halterio (the demo's account, `DemoData.signIn`).
            "accountComputers" -> tab = Tab.Computers
            "accountSettings" -> tab = Tab.Settings
            // The cloud provider (docs/design/cloud-providers.md §1): the Cloud
            // section with none connected and with one to reconnect, the sheet,
            // its pages, and New session on Cloud with nothing connected.
            "accountComputersNone", "accountComputersReconnect" -> tab = Tab.Computers
            "accountProviders", "accountProvidersNone", "accountProvidersReconnect" -> openProviderSheet()
            "accountProviderConnect" -> openProviderSheet(ProviderRoute.Connect("boat"))
            "accountProviderKey" -> openProviderSheet(ProviderRoute.Connect("daytona"))
            "accountProviderServer" -> openProviderSheet(ProviderRoute.Server)
            "accountProviderMissing" -> newThread = NewThreadRequest("studio", "web-app", cloud = true)
            // How agents use Cloud (§5): many machines running and the warning, an
            // edge from before the setting with its limits, and the page.
            "accountComputersWarning", "accountComputersOld" -> {
                DemoSandbox.apply(DemoSandbox.Scenario.Several, workspace, Instant.now())
                tab = Tab.Computers
            }
            "accountCloudUse", "accountCloudUseMax", "accountCloudUseNever", "accountCloudUseNumber" -> {
                demoAsksMaximum = options.screen == "accountCloudUseNumber"
                tab = Tab.Computers
                paths[Tab.Computers] = listOf(Route.CloudUse)
            }
            // Account lock (one-connection-model.md §6): a device asking to
            // join, this phone waiting, a recovery code shown once.
            "accountLockRequests" -> {
                account.lock = AccountLockState(
                    available = true, enabled = true, approved = true, hasRecoveryCode = true, devices = 4,
                    pending = listOf(DEMO_JOIN_REQUEST), members = DemoData.accountMembers(waiting = true),
                )
                tab = Tab.Settings
            }
            "accountLockWaiting" -> {
                account.lock = AccountLockState(
                    available = true, enabled = true, joinCode = "9061-4046-3567-8594", devices = 4,
                    approvers = DemoData.accountMembers(waiting = false).filter { !it.isThisDevice && it.kind != "cloud" },
                )
                tab = Tab.Settings
            }
            "accountLockOffline" -> {
                account.lock = AccountLockState(
                    available = true, enabled = true, joinCode = "9061-4046-3567-8594", devices = 4,
                    approvers = DemoData.accountMembers(waiting = false).filter { it.id == "studio" }.map { it.copy(offline = true) },
                )
                tab = Tab.Settings
            }
            "accountLockCode" -> {
                account.lock = AccountLockState(
                    available = true, enabled = true, approved = true, hasRecoveryCode = true, devices = 4,
                    members = DemoData.accountMembers(waiting = false),
                )
                account.recoveryCode = "GJWC-XD5J-9GT7-C24X-VRKZ-XEC7"
                tab = Tab.Settings
            }
            // Settings → Account: the badge, workspace, devices and account lock.
            "account", "accountRequests" -> {
                val requests = options.screen == "accountRequests"
                account.lock = AccountLockState(
                    available = true, enabled = true, approved = true, hasRecoveryCode = true, devices = 4,
                    pending = if (requests) listOf(DEMO_JOIN_REQUEST) else emptyList(),
                    members = DemoData.accountMembers(waiting = requests),
                )
                tab = Tab.Settings
                paths[Tab.Settings] = listOf(Route.Account)
            }
            "accountCloudComputer" -> { tab = Tab.Computers; push(Route.Computer("cloud-1")) }
            "accountComputer" -> { tab = Tab.Computers; push(Route.Computer("mini")) }
            "accountThread" -> openThread("cloud-billing")
            "computer" -> { tab = Tab.Computers; push(Route.Computer("studio")) }
            "settings" -> tab = Tab.Settings
            "appearance" -> { tab = Tab.Settings; paths[Tab.Settings] = listOf(Route.Appearance) }
            // Settings → Notifications (§4.9); `notificationsDenied` shows it as Android turned off.
            // `notificationSample` is the Notifier's.
            "notifications", "notificationsDenied" -> { tab = Tab.Settings; paths[Tab.Settings] = listOf(Route.Notifications) }
            "pair" -> { tab = Tab.Computers; pairing = PairingRequest() }
            // Settings → Security (§4.4a): the lock on, the lock screen over the demo, the switch on a phone without a screen lock.
            "lockSettings", "lockUnavailable" -> tab = Tab.Settings
            "lock" -> tab = Tab.Threads
            // Voice mode: Settings → Voice with a computer chosen, a recording, its words added to a draft.
            "voice" -> {
                voice.settings.choose(VoiceMode.Computer)
                workspace.host("studio")?.let { voice.settings.chooseComputer(it.id, it.name) }
                tab = Tab.Settings
                paths[Tab.Settings] = listOf(Route.Voice)
            }
            "dictating" -> { voice.script = VoiceModel.Script.Dictating; openThread("fix-auth") }
            "dictated" -> { voice.script = VoiceModel.Script.Dictated("Run the auth tests again."); openThread("fix-auth") }
            // Snooze (T21): the sheet; `snoozed` searches its way to the shelf.
            "snoozeSheet" -> snoozing = "dark-mode"
            // WSL distros through a Windows computer (W7c).
            "wslComputers" -> tab = Tab.Computers
            "wslNewThread" -> newThread = NewThreadRequest("gaming-pc", "wsl-engine")
            "wslThreads" -> tab = Tab.Threads
            else -> options.screen?.takeIf { it.startsWith("sandbox") }?.let(::openSandboxScreen)
        }
    }

    /** The Cloud section with the cloud provider sheet open at `route`. */
    private fun openProviderSheet(vararg route: ProviderRoute) {
        demoProviderSheet = route.toList()
        tab = Tab.Computers
    }

    /** New session on a demo computer's project, its project screen open at `route`. */
    private fun openProjectPicker(hostId: String, projectId: String, vararg route: ProjectRoute) {
        demoProjectPicker = true
        demoProjectRoute = route.toList()
        newThread = NewThreadRequest(hostId, projectId)
    }

    /**
     * Cloud sandboxes (docs/design/cloud-sandboxes.md §10): the dock's line in each
     * state, the Sandbox sheet, a run's Output, the transcript's lines, and the
     * Computers tab. Signed in ([LaunchOptions.demoSignedIn]).
     */
    private fun openSandboxScreen(name: String) {
        val scenario = when (name) {
            "sandboxCreating" -> DemoSandbox.Scenario.Creating
            "sandboxStarting" -> DemoSandbox.Scenario.Starting
            "sandboxSyncing" -> DemoSandbox.Scenario.Syncing
            "sandboxReady" -> DemoSandbox.Scenario.Ready
            "sandboxStopped" -> DemoSandbox.Scenario.Stopped
            "sandboxError", "sandboxSheetError" -> DemoSandbox.Scenario.Error
            "sandboxHeld", "sandboxSheetHeld" -> DemoSandbox.Scenario.Held
            "sandboxComputerBusy" -> DemoSandbox.Scenario.Busy
            "sandboxDeleted", "sandboxSheetDeleted" -> DemoSandbox.Scenario.Deleted
            "sandboxSheetSafety" -> DemoSandbox.Scenario.Safety
            "sandboxOutputReadOnly" -> DemoSandbox.Scenario.ReadOnly
            "sandboxSeveral", "sandboxSeveralSheet", "sandboxSeveralComputer" -> DemoSandbox.Scenario.Several
            else -> DemoSandbox.Scenario.Running
        }
        DemoSandbox.apply(scenario, workspace, Instant.now())
        fun sheet(threadId: String, runId: String? = null, held: Boolean = false, sandbox: String? = null) =
            dev.halterio.android.screens.SandboxSheetRequest(threadId, runId, held, sandbox)
        when (name) {
            "sandboxComputers" -> tab = Tab.Computers
            "sandboxComputer", "sandboxComputerBusy", "sandboxSeveralComputer" -> { tab = Tab.Computers; push(Route.Computer("cloud-1")) }
            // A session with three sandboxes, on its second (the switcher).
            "sandboxSeveralSheet" -> { demoSandboxSheet = sheet("cloud-billing", sandbox = "shard-2"); openThread("cloud-billing") }
            "sandboxSheet", "sandboxSheetError", "sandboxSheetDeleted" -> { demoSandboxSheet = sheet("cloud-billing"); openThread("cloud-billing") }
            "sandboxSheetHeld", "sandboxSheetSafety" -> { demoSandboxSheet = sheet("cloud-billing", held = true); openThread("cloud-billing") }
            "sandboxSheetAsleep" -> { demoSandboxSheet = sheet("cloud-flaky"); openThread("cloud-flaky") }
            "sandboxOutput" -> { demoSandboxSheet = sheet("cloud-billing", "r-7c1e"); openThread("cloud-billing") }
            "sandboxOutputEnded", "sandboxOutputReadOnly" -> { demoSandboxSheet = sheet("cloud-billing", "r-5a9c"); openThread("cloud-billing") }
            "sandboxKeyboard" -> { demoFocusComposer = true; openThread("cloud-billing") }
            else -> openThread("cloud-billing")
        }
    }
}
