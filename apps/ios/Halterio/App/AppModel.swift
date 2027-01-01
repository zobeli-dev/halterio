import Observation
import SwiftUI

/// App-wide navigation and the two stores every screen reads.
@MainActor
@Observable
final class AppModel {
    enum Tab: String, Hashable, CaseIterable {
        case threads, computers, settings

        var title: String {
            switch self {
            case .threads: "Sessions"
            case .computers: "Computers"
            case .settings: "Settings"
            }
        }

        /// ⌘1–3.
        var shortcut: KeyEquivalent {
            switch self {
            case .threads: "1"
            case .computers: "2"
            case .settings: "3"
            }
        }

        var symbol: String {
            switch self {
            case .threads: "text.alignleft"
            case .computers: "desktopcomputer"
            case .settings: "gearshape"
            }
        }
    }

    enum Route: Hashable {
        case thread(String, showChanges: Bool = false, showSideChats: Bool = false)
        case computer(String)
        case pullRequest(url: String, hostID: String)
        case account
        case appearance
        case notifications
        case voice
        /// "How agents use Cloud", from the Computers tab.
        case cloudUse
    }

    /// What New thread starts with (from **+**, or a computer's project).
    struct NewThreadRequest: Identifiable, Hashable {
        var id = UUID()
        var hostID: String?
        var projectID: String?
        /// Start with Run on → Cloud.
        var cloud = false
    }

    struct PairingRequest: Identifiable {
        var id = UUID()
        /// A scanned or opened `halterio://pair?…` link, already checked.
        var uri: String?
    }

    var tab: Tab = .threads
    var paths: [Tab: [Route]] = [:]
    var newThread: NewThreadRequest?
    var pairing: PairingRequest?
    /// The bug whose Overview sheet is up (docs/design/hive.md §6).
    var hiveOverview: String?
    /// Each session's unsent composer text. Here, not in the screen, so a
    /// resize between the phone and split layouts keeps it, and so does Back:
    /// opening the session again finds it. It goes when sent (the composer
    /// empties it). Captures seed it.
    var drafts: [String: String] = [:]
    /// Captures: the model picker opening over the composer.
    var demoModelPicker = false
    /// Captures: New session opens its project screen, at these pages.
    var demoProjectPicker = false
    var demoProjectRoute: [ProjectRoute] = []
    /// Captures: the Sandbox sheet a session opens with, and the composer
    /// focused (the keyboard up).
    var demoSandboxSheet: SandboxSheetRequest?
    /// Captures: the Cloud section opens the cloud provider sheet, at this page.
    var demoProviderSheet: [ProviderRoute]?
    /// Captures: "How agents use Cloud" opens asking for the maximum.
    var demoAsksMaximum = false
    var demoFocusComposer = false
    /// The window shows the split layout (an iPad, SplitLayout); RootView
    /// keeps it current.
    var isSplit = false
    /// The split's sidebar, hidden to read what's open.
    var sidebarHidden = false

    let workspace: Workspace
    let wallpaper: WallpaperStore
    /// Paired computers and the account's; nil in the demo.
    let live: LiveBackend?
    /// The Halterio account: signed in or not (scripted in the demo).
    let account: AccountModel
    /// Phone voice mode: dictation in the composers, Settings → Voice.
    let voice: VoiceModel
    /// Settings → Security: the optional Face ID lock (§4.4a).
    let lock: AppLock
    /// Links and notification taps that came while locked, applied in order
    /// after the unlock.
    @ObservationIgnored private var held: [Held] = []

    private enum Held {
        case url(URL)
        case thread(hostID: String, threadID: String)
    }

    init(
        workspace: Workspace, wallpaper: WallpaperStore, live: LiveBackend? = nil, account: AccountModel? = nil,
        lock: AppLock = .demo(screen: nil)
    ) {
        self.workspace = workspace
        self.wallpaper = wallpaper
        self.live = live
        self.account = account ?? live.map { AccountModel(live: $0) } ?? AccountModel(demo: nil)
        voice = VoiceModel.make(workspace: workspace, live: live)
        self.lock = lock
        lock.wallpaper = wallpaper
        lock.onUnlock = { [weak self] in self?.releaseHeld() }
        // A dictation whose session was left lands in that session's draft.
        voice.editDraft = { [weak self] key, edit in
            guard let self else { return }
            let text = edit(drafts[key] ?? "")
            drafts[key] = text.isEmpty ? nil : text
        }
    }

    func path(_ tab: Tab) -> Binding<[Route]> {
        Binding(get: { self.paths[tab] ?? [] }, set: { self.paths[tab] = $0 })
    }

    /// The split's detail column: what's pushed over the route its list
    /// opened (SplitLayout).
    func detailPath(_ tab: Tab) -> Binding<[Route]> {
        Binding(
            get: { SplitLayout.tail(self.paths[tab] ?? []) },
            set: { self.paths[tab] = SplitLayout.path(head: SplitLayout.head(self.paths[tab] ?? []), tail: $0) }
        )
    }

    var showsTabBar: Bool { (paths[tab] ?? []).isEmpty }

    /// The session the split's list marks as open.
    var selectedThreadID: String? { SplitLayout.selectedThread(paths[.threads] ?? [], split: isSplit) }

    /// Whether the split's detail column has `route` open at its root.
    func isSelected(_ route: Route, in tab: Tab) -> Bool {
        isSplit && SplitLayout.head(paths[tab] ?? []) == route
    }

    /// On the phone a route goes on top; in the split, what a list opens
    /// replaces the detail column (SplitLayout.push).
    func push(_ route: Route) {
        paths[tab] = SplitLayout.push(route, onto: paths[tab] ?? [], split: isSplit)
    }

    func openThread(_ id: String, showChanges: Bool = false, showOverview: Bool = false) {
        push(.thread(id, showChanges: showChanges))
        if showOverview { hiveOverview = id }
    }

    /// ⌃⌘S and the detail column's sidebar button; only the split has one.
    func toggleSidebar() {
        guard isSplit else { return }
        withAnimation(.easeInOut(duration: 0.25)) { sidebarHidden.toggle() }
    }

    /// A side chat opens on top of its parent, so Back lands on the session
    /// that started it (the desktop opens it in the parent's right pane).
    func openSideChat(_ id: String, parent: String) {
        var path = paths[tab] ?? []
        if case let .thread(open, _, _)? = path.last, open == parent {
            path.append(.thread(id))
        } else {
            path += [.thread(parent), .thread(id)]
        }
        paths[tab] = path
    }

    /// After New thread sends: show the thread on the Threads tab.
    func showNewThread(_ id: String) {
        tab = .threads
        paths[.threads] = [.thread(id)]
    }

    func handle(_ url: URL) {
        guard url.scheme == "halterio" else { return }
        if lock.isLocked {
            held.append(.url(url))
            return
        }
        if url.host() == "pair" {
            pairing = PairingRequest(uri: url.absoluteString)
        } else if let (hostID, threadID) = NotificationRules.parseThreadURL(url) {
            openFromNotification(hostID: hostID, threadID: threadID)
        }
    }

    /// A notification or the Live Activity was tapped: the session on the
    /// Sessions tab, over whatever was open.
    func openFromNotification(hostID: String, threadID: String) {
        if lock.isLocked {
            held.append(.thread(hostID: hostID, threadID: threadID))
            return
        }
        newThread = nil
        pairing = nil
        hiveOverview = nil
        tab = .threads
        if case let .thread(open, _, _)? = paths[.threads]?.last, open == threadID { return }
        paths[.threads] = [.thread(threadID)]
    }

    private func releaseHeld() {
        let links = held
        held = []
        for link in links {
            switch link {
            case let .url(url): handle(url)
            case let .thread(hostID, threadID): openFromNotification(hostID: hostID, threadID: threadID)
            }
        }
    }

    // MARK: Launch

    /// `-screen <name>` opens a screen for captures and UI checks, like the
    /// desktop's fixtures; `-effect <name>` picks a background effect.
    func applyLaunchArguments(_ defaults: UserDefaults = .standard) {
        if let effect = defaults.string(forKey: "effect").flatMap(WallpaperEffect.init(rawValue:)) {
            wallpaper.effect = effect
        }
        // `-pairOffer halterio://pair?…`: start pairing with a link, for the
        // simulator, which has no camera.
        // `-tab computers`, `-tab settings`, `-openChat <id>`: live-mode equivalents of `-screen`.
        if let name = defaults.string(forKey: "tab"), let tab = Tab(rawValue: name) { self.tab = tab }
        if let chat = defaults.string(forKey: "openChat") { openThread(chat) }
        if let uri = defaults.string(forKey: "pairOffer") {
            tab = .computers
            pairing = PairingRequest(uri: uri)
        }
        #if DEBUG
        if workspace.isDemo, let name = defaults.string(forKey: "requestFixture") {
            workspace.applyRequestFixture(name)
        }
        #endif
        switch defaults.string(forKey: "screen") {
        case "thread": openThread("fix-auth")
        case "changes": openThread("fix-auth", showChanges: true)
        case "sideChats": push(.thread("settings-split", showSideChats: true))
        case "sideChat": openSideChat("settings-tests", parent: "settings-split")
        case "continued": openThread("docs-search-air")
        case "continuedOriginal": openThread("docs-search")
        case "pullRequest": push(.pullRequest(url: DemoData.pr54, hostID: "studio"))
        case "pullRequestReview": tab = .threads; push(.pullRequest(url: DemoData.pr214, hostID: "studio"))
        case "pullRequestBlocked": tab = .threads; push(.pullRequest(url: DemoData.pr219, hostID: "build-box"))
        case "newThread": newThread = NewThreadRequest(hostID: "studio", projectID: "web-app")
        // Cloud through a paired computer (MC1).
        case "cloudNewThread": newThread = NewThreadRequest(hostID: "studio", projectID: "web-app", cloud: true)
        case "cloudMissing": newThread = NewThreadRequest(hostID: "air", projectID: "design-tokens", cloud: true)
        case "cloudThread": openThread("cloud-billing")
        case "cloudAsleep": openThread("cloud-flaky")
        case "cloudWaking":
            // A send waking the asleep computer, held still for captures.
            if var state = workspace.cloudStates["studio"], let at = state.computers.firstIndex(where: { $0.deviceID == "cloud-2" }),
               let index = workspace.index(of: "cloud-flaky") {
                state.computers[at].state = "starting"
                workspace.cloudStates["studio"] = state
                workspace.threads[index].indicator = .working
                workspace.threads[index].activity = cloudWakingText(computer: state.computers[at].name)
                workspace.transcripts["cloud-flaky", default: []].append(.user(id: "u2", text: "Run it 500 more times to be sure."))
            }
            openThread("cloud-flaky")
        // The Hive (H5): the section is on the Sessions tab.
        case "hiveSettingUp": openThread("hive-lumen")
        case "hiveBug": openThread("hive-scout")
        case "hiveOverview": openThread("hive-scout", showOverview: true)
        // H6–H17: a paused bug's Overview, a bug whose computer is away, a
        // bug's proposal of a bug.
        case "hivePaused": openThread("hive-quill", showOverview: true)
        case "hiveAway": DemoData.withAwayBug(workspace, now: .now); tab = .threads
        case "hiveProposal": openThread("hive-scout")
        // WSL distros through a Windows computer (W7c).
        case "wslComputers": tab = .computers
        case "wslNewThread": newThread = NewThreadRequest(hostID: "gaming-pc", projectID: "wsl-engine")
        case "wslThreads": tab = .threads
        case "computers": tab = .computers
        // Signed in to Halterio (the demo's account, `DemoData.signIn`).
        case "accountComputers": tab = .computers
        case "accountSettings": tab = .settings
        // The cloud provider (docs/design/cloud-providers.md §1): the Cloud
        // section with none connected and with one to reconnect, the sheet,
        // its pages, and New session on Cloud with nothing connected.
        case "accountComputersNone", "accountComputersReconnect": tab = .computers
        case "accountProviders", "accountProvidersNone", "accountProvidersReconnect": demoProviderSheet = []; tab = .computers
        case "accountProviderConnect": demoProviderSheet = [.connect("boat")]; tab = .computers
        case "accountProviderKey": demoProviderSheet = [.connect("daytona")]; tab = .computers
        case "accountProviderServer": demoProviderSheet = [.server]; tab = .computers
        // How agents use Cloud (§5): many machines running and the warning, an
        // edge from before the setting with its limits, and the page.
        case "accountComputersWarning", "accountComputersOld":
            DemoSandbox.apply(.several, to: workspace, now: .now)
            tab = .computers
        case "accountCloudUse", "accountCloudUseMax", "accountCloudUseNever": tab = .computers; push(.cloudUse)
        case "accountCloudUseNumber": demoAsksMaximum = true; tab = .computers; push(.cloudUse)
        case "accountProviderMissing":
            newThread = NewThreadRequest(hostID: "studio", projectID: "web-app", cloud: true)
        // A Cloud computer on its way up: the card's spinner beside "Starting…".
        case "accountComputersStarting":
            if var cloud = workspace.accountCloud, let last = cloud.computers.indices.last {
                cloud.computers[last].state = "starting"
                workspace.accountCloud = cloud
            }
            tab = .computers
        // Account lock (one-connection-model.md §6): a device asking to join,
        // this phone waiting for an approval, a recovery code shown once.
        case "accountLockRequests":
            account.lock = AccountLockState(available: true, enabled: true, approved: true, pending: [
                JoinRequest(id: "mac-7f3a", name: "macbook-pro-14", kind: "computer", platform: "macos", code: "0270-9976-0021-4552"),
            ], hasRecoveryCode: true, devices: 4, members: DemoData.accountMembers(waiting: true))
            tab = .settings
        case "accountLockWaiting":
            account.lock = AccountLockState(
                available: true, enabled: true, joinCode: "9061-4046-3567-8594", devices: 4,
                approvers: DemoData.accountMembers(waiting: false).filter { !$0.isThisDevice && $0.kind != "cloud" }
            )
            tab = .settings
        case "accountLockOffline":
            account.lock = AccountLockState(
                available: true, enabled: true, joinCode: "9061-4046-3567-8594", devices: 4,
                approvers: DemoData.accountMembers(waiting: false).filter { $0.id == "studio" }.map {
                    var member = $0
                    member.offline = true
                    return member
                }
            )
            tab = .settings
        case "accountLockCode":
            account.lock = AccountLockState(available: true, enabled: true, approved: true, hasRecoveryCode: true, devices: 4,
                                            members: DemoData.accountMembers(waiting: false))
            account.recoveryCode = "GJWC-XD5J-9GT7-C24X-VRKZ-XEC7"
            tab = .settings
        // Settings → Account: the badge, workspace, devices and account lock.
        case "account", "accountRequests":
            account.lock = AccountLockState(available: true, enabled: true, approved: true,
                                            pending: defaults.string(forKey: "screen") == "accountRequests" ? [
                                                JoinRequest(id: "mac-7f3a", name: "macbook-pro-14", kind: "computer", platform: "macos", code: "0270-9976-0021-4552"),
                                            ] : [],
                                            hasRecoveryCode: true, devices: 4,
                                            members: DemoData.accountMembers(waiting: defaults.string(forKey: "screen") == "accountRequests"))
            tab = .settings; paths[.settings] = [.account]
        case "accountCloudComputer": tab = .computers; push(.computer("cloud-1"))
        case "accountComputer": tab = .computers; push(.computer("mini"))
        case "accountThread": openThread("cloud-billing")
        case "computer": tab = .computers; push(.computer("studio"))
        case "settings": tab = .settings
        case "appearance": tab = .settings; paths[.settings] = [.appearance]
        // Settings → Notifications (§4.9); `-notificationPermission denied`
        // shows it as iOS turned off. `liveActivity` and `notificationSample`
        // are the Notifier's.
        case "notifications", "notificationsDenied": tab = .settings; paths[.settings] = [.notifications]
        // Phone voice mode: Settings → Voice with a computer chosen, a
        // session's composer recording, and its draft with the words added.
        case "voice":
            voice.settings = VoiceSettings(mode: .computer, computerID: "studio")
            tab = .settings; paths[.settings] = [.voice]
        case "dictating": voice.demoScript = .recording; openThread("fix-auth")
        case "dictated": voice.demoScript = .dictated(draft: "Looks good, merge it."); openThread("fix-auth")
        case "pair": tab = .computers; pairing = PairingRequest()
        // The composer (docs/design/mobile-app.md §4.2 Composer): the model
        // picker, files picked, the "/" list, and a message with files.
        case "modelPicker":
            ModelPicking.saveFavorites([
                .init(harness: "claude-code", model: "claude-opus-5-5"), .init(harness: "claude-code", model: "claude-fable-5-2"),
                .init(harness: "codex", model: "gpt-5.5"), .init(harness: "grok", model: "grok-4.7-fast"),
            ], to: .standard)
            fallthrough
        case "modelPickerAgent":
            if let index = workspace.index(of: "ios-app") { workspace.threads[index].model.modelOptions = ["fastMode": "on"] }
            if defaults.string(forKey: "screen") == "modelPickerAgent" { ModelPicking.saveFavorites([], to: .standard) }
            demoModelPicker = true
            openThread("ios-app")
        // New session's project screen (§4.2 "Project"): the list, on a
        // Cloud computer with GitHub repositories, and the pages that add one.
        case "projectPicker":
            demoProjectPicker = true
            newThread = NewThreadRequest(hostID: "studio", projectID: "web-app")
        case "projectPickerCloud":
            demoProjectPicker = true
            newThread = NewThreadRequest(hostID: "cloud-1", projectID: "billing")
        case "projectPickerWsl":
            demoProjectPicker = true
            newThread = NewThreadRequest(hostID: "gaming-pc", projectID: "wsl-engine")
        case "addProject", "addProjectBlocked":
            demoProjectPicker = true
            demoProjectRoute = [.add]
            newThread = defaults.string(forKey: "screen") == "addProject"
                ? NewThreadRequest(hostID: "studio", projectID: "web-app")
                : NewThreadRequest(hostID: "air", projectID: "design-tokens")
        case "projectFolders":
            demoProjectPicker = true
            demoProjectRoute = [.add, .folders(.project)]
            newThread = NewThreadRequest(hostID: "studio", projectID: "web-app")
        case "projectClone":
            demoProjectPicker = true
            demoProjectRoute = [.add, .clone(prefill: "acme/mobile-shell")]
            newThread = NewThreadRequest(hostID: "studio", projectID: "web-app")
        case "projectGithub":
            demoProjectPicker = true
            demoProjectRoute = [.add, .github]
            newThread = NewThreadRequest(hostID: "studio", projectID: "web-app")
        case "composerAttachments":
            workspace.draftAttachments["ios-app"] = DemoComposer.sampleAttachments
            drafts["ios-app"] = "Why does the list jump on this screen?"
            openThread("ios-app")
        case "slashCommands":
            drafts["ios-app"] = "/"
            openThread("ios-app")
        case "attachmentMessage":
            let image = "/Users/maya/Library/Application Support/Halterio/uploads/3f2a9c1e/image-1.png"
            workspace.attachmentData[image] = DemoComposer.sampleImage()
            workspace.transcripts["ios-app", default: []].append(.user(
                id: "u-files",
                text: Attachments.withAttachments("The settings list jumps when it loads. Here’s the screen and the log.", paths: [
                    image, "/Users/maya/Library/Application Support/Halterio/uploads/3f2a9c1e/crash-2026-11-26.log",
                ])
            ))
            openThread("ios-app")
        // Settings → Security (§4.4a): the lock on, the lock screen over
        // the demo, and the switch on a phone without a passcode.
        case "lockSettings", "lockUnavailable": tab = .settings
        case "lock": tab = .threads
        case let name? where name.hasPrefix("sandbox"): openSandboxScreen(name)
        default: break
        }
    }

    /// The cloud providers a capture's account starts with.
    static func demoProviders(_ screen: String) -> DemoProviders.State {
        switch screen {
        case "accountComputersNone", "accountProvidersNone", "accountProviderConnect", "accountProviderKey", "accountProviderServer",
             "accountProviderMissing": .none
        case "accountComputersReconnect", "accountProvidersReconnect": .reconnect
        case "accountProviders": .several
        default: .connected
        }
    }

    /// How a capture's account lets agents use Cloud.
    static func demoUse(_ screen: String) -> DemoCloudUse.State {
        switch screen {
        case "accountComputersWarning": .warning
        case "accountComputersOld": .old
        case "accountCloudUseMax": .max
        case "accountCloudUseNever": .never
        default: .usual
        }
    }

    /// Cloud sandboxes (docs/design/cloud-sandboxes.md §10): the dock's line in
    /// each state, the Sandbox sheet, a run's Output, the transcript's lines, and
    /// the Computers tab. Signed in (`HalterioApp`).
    private func openSandboxScreen(_ name: String) {
        let scenario: DemoSandbox.Scenario = switch name {
        case "sandboxCreating": .creating
        case "sandboxStarting": .starting
        case "sandboxSyncing": .syncing
        case "sandboxReady": .ready
        case "sandboxStopped": .stopped
        case "sandboxError", "sandboxSheetError": .error
        case "sandboxHeld", "sandboxSheetHeld": .held
        case "sandboxComputerBusy": .busy
        case "sandboxDeleted", "sandboxSheetDeleted": .deleted
        case "sandboxSheetSafety": .safety
        case "sandboxOutputReadOnly": .readOnly
        case "sandboxSeveral", "sandboxSeveralSheet", "sandboxSeveralComputer": .several
        default: .running
        }
        DemoSandbox.apply(scenario, to: workspace, now: .now)
        switch name {
        case "sandboxComputers": tab = .computers
        case "sandboxComputer", "sandboxComputerBusy", "sandboxSeveralComputer": tab = .computers; push(.computer("cloud-1"))
        case "sandboxSheet", "sandboxSheetError", "sandboxSheetDeleted":
            demoSandboxSheet = SandboxSheetRequest(threadID: "cloud-billing"); openThread("cloud-billing")
        case "sandboxSheetHeld", "sandboxSheetSafety":
            demoSandboxSheet = SandboxSheetRequest(threadID: "cloud-billing", held: true); openThread("cloud-billing")
        // A session with three sandboxes, on its second (the switcher).
        case "sandboxSeveralSheet":
            demoSandboxSheet = SandboxSheetRequest(threadID: "cloud-billing", sandbox: "shard-2"); openThread("cloud-billing")
        case "sandboxSheetAsleep":
            demoSandboxSheet = SandboxSheetRequest(threadID: "cloud-flaky"); openThread("cloud-flaky")
        case "sandboxOutput":
            demoSandboxSheet = SandboxSheetRequest(threadID: "cloud-billing", runID: "r-7c1e"); openThread("cloud-billing")
        case "sandboxOutputEnded", "sandboxOutputReadOnly":
            demoSandboxSheet = SandboxSheetRequest(threadID: "cloud-billing", runID: "r-5a9c"); openThread("cloud-billing")
        case "sandboxKeyboard":
            demoFocusComposer = true; openThread("cloud-billing")
        default: openThread("cloud-billing")
        }
    }
}
