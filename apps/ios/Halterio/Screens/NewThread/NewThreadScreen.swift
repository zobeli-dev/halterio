import SwiftUI

/// The desktop's new-session canvas: the wallpaper over 72% of the screen with
/// a soft cutout behind the composer, project and computer above it, branch and
/// checkout below.
struct NewThreadScreen: View {
    var request: AppModel.NewThreadRequest

    @Environment(AppModel.self) private var app
    @Environment(Workspace.self) private var workspace
    @Environment(\.dismiss) private var dismiss

    @State private var hostID: String?
    @State private var projectID: String?
    @State private var branch = "main"
    @State private var runOn = RunOn.newWorktree
    /// The Cloud computer picked for a Cloud session (device id); nil: the
    /// default, as on the desktop (HC11).
    @State private var computerID: String?
    @State private var model = ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high")
    @State private var access = AccessMode.acceptEdits
    @State private var prompt = ""
    @State private var dictation = DictationStage()
    /// Why a file wasn't attached.
    @State private var problem: String?
    @State private var composerFrame: CGRect?
    @State private var choosingProject = false
    @State private var connectingProvider = false
    /// The keyboard's top edge in screen points.
    @State private var keyboardTop: CGFloat?
    @FocusState private var focused: Bool

    /// The widest the composer and its menus get (an iPad).
    private static let canvasWidth: CGFloat = 680

    private var host: Host? { hostID.flatMap(workspace.host) }
    /// nil with `projectID` nil: a project-less session (runs in `~`).
    private var project: Project? { host?.projects.first { $0.id == projectID } }

    private func canSend(_ text: String) -> Bool {
        host?.link.isOnline == true && (projectID == nil || project != nil || githubRepo != nil)
            && (!Dictation.isBlank(text) || !attachments.isEmpty)
            && (runOn != .cloud || cloudComputer != nil)
    }

    private var attachments: [ComposerAttachment] { workspace.draftAttachments[Workspace.newSessionDraft] ?? [] }

    /// The session runs on a Cloud computer: the computer is one, or Cloud
    /// is picked. Only signed in: Cloud is the account's.
    private var onCloud: Bool {
        workspace.signedIn && (host?.isCloudComputer == true || runOn == .cloud)
    }

    /// The account's GitHub repositories, once listed.
    private var listedRepos: [GithubRepo] {
        if case let .loaded(.ok(repos)) = workspace.githubRepos { return repos }
        return []
    }

    /// The GitHub repository picked, which no project covers: the Cloud
    /// computer clones it.
    private var githubRepo: GithubRepo? {
        guard onCloud, let name = GithubChoice.repo(projectID) else { return nil }
        return listedRepos.first { $0.fullName.lowercased() == name.lowercased() }
    }

    private var projectTitle: String {
        // A distro's project says where it is (W7c).
        if let project, let distro = project.computerName { return "\(project.name) · \(distro)" }
        return project?.name ?? githubRepo?.fullName ?? "No project"
    }
    private var projectSymbol: String {
        project != nil ? "folder" : githubRepo != nil ? Self.repoSymbol : "folder.badge.minus"
    }

    private static let repoSymbol = "chevron.left.forwardslash.chevron.right"

    /// Where a Cloud session goes: the one picked, else the default.
    private var cloudComputer: CloudComputer? {
        guard let host, workspace.cloud(host.id).access.isAvailable else { return nil }
        return cloudComputers.first { $0.deviceID == computerID }
            ?? workspace.defaultCloudComputer(hostID: host.id, project: project)
    }

    private var cloudComputers: [CloudComputer] {
        host.map { workspace.cloud($0.id).computers.filter { $0.deviceID != nil } } ?? []
    }

    var body: some View {
        GeometryReader { proxy in
            let screenHeight = proxy.size.height + proxy.safeAreaInsets.top + proxy.safeAreaInsets.bottom
            ZStack(alignment: .top) {
                // A tap anywhere off the composer puts the keyboard away.
                Palette.canvas.ignoresSafeArea()
                    .onTapGesture { focused = false }
                WallpaperHero(height: screenHeight * WallpaperHero.canvasRatio, cutout: composerFrame)
                    .ignoresSafeArea()
                HeroScrim(height: proxy.safeAreaInsets.top + 70)
                    .ignoresSafeArea()

                VStack(spacing: 0) {
                    HStack {
                        GlassIconButton(systemImage: "xmark", label: "Close", shortcut: .cancelAction) { dismiss() }
                        Spacer()
                        AccessMenu(
                            access: $access,
                            enforcesSandbox: workspace.catalog(host: hostID)?.agent(model.wireHarness)?.enforcesSandbox ?? false
                        )
                    }
                    .clearsWindowControls()
                    .padding(.horizontal, 12)

                    Spacer(minLength: 12)

                    // On an iPad the composer keeps a phone-like width,
                    // centered on the canvas.
                    Group {
                        if workspace.hosts.isEmpty {
                            NoComputers()
                        } else {
                            canvas
                        }
                    }
                    .readableWidth(Self.canvasWidth)

                    Spacer().frame(height: bottomGap(proxy, screenHeight: screenHeight))
                }
            }
        }
        // SwiftUI's keyboard inset stops short of iOS 26's keyboard and left
        // the composer under it; `keyboardTop` places it instead.
        .ignoresSafeArea(.keyboard)
        .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillChangeFrameNotification), perform: keyboardChanged)
        .onAppear(perform: applyDefaults)
        .onChange(of: hostID) { _, _ in
            if host?.isCloudComputer == true, runOn == .cloud { runOn = .newWorktree }
        }
        .onChange(of: workspace.signedIn) { _, signedIn in
            // Signed out while choosing: Cloud went with the account.
            if !signedIn, runOn == .cloud { runOn = .newWorktree }
        }
        .onChange(of: onCloud) { _, onCloud in
            // A repository only on GitHub runs on a Cloud computer only.
            if !onCloud, GithubChoice.repo(projectID) != nil { projectID = host?.projects.first?.id }
        }
        .task(id: onCloud) {
            if onCloud { await workspace.loadGithubRepos() }
        }
        .onAppear {
            // Captures open the project screen over the composer.
            if app.demoProjectPicker {
                app.demoProjectPicker = false
                choosingProject = true
            }
        }
        .onChange(of: hostID) { _, _ in
            // Projects belong to a computer: start from the new one's first.
            guard let host, !host.projects.contains(where: { $0.id == projectID }) else { return }
            projectID = host.projects.first?.id
            branch = host.projects.first?.branches.first ?? "main"
        }
        .onChange(of: projectID) { _, _ in
            if let project, !project.branches.contains(branch) { branch = project.branches.first ?? "main" }
        }
        .animation(.easeInOut(duration: 0.25), value: focused)
    }

    private var canvas: some View {
        VStack(spacing: 0) {
            FlowRow(spacing: 8) {
                // Its own screen, not a menu: a path under each name, search,
                // GitHub repositories on a Cloud computer, and adding one.
                Button { choosingProject = true } label: {
                    CanvasLink(systemImage: projectSymbol, title: projectTitle)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Project")
                .accessibilityValue(projectTitle)
                .pickerScreen(isPresented: $choosingProject) {
                    ProjectPickerScreen(hostID: $hostID, projectID: $projectID, cloudRun: runOn == .cloud)
                }
                Menu {
                    Picker("Computer", selection: $hostID) {
                        ForEach(workspace.hosts) { host in
                            Text(host.link.isOnline ? host.name : "\(host.name) (offline)").tag(Optional(host.id))
                        }
                    }
                } label: {
                    CanvasLink(systemImage: host?.kind.symbol ?? "desktopcomputer", title: host?.name ?? "Computer")
                }
                .canvasMenu()
                .accessibilityLabel("Computer menu")
                .accessibilityValue(host?.name ?? "")
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
            .padding(.horizontal, 4)
            .padding(.bottom, 6)

            SlashSuggestions(
                draft: $prompt, hostID: hostID, harness: model.wireHarness, threadID: nil,
                spaceID: project?.id
            )
            .padding(.bottom, 6)

            VStack(alignment: .leading, spacing: 0) {
                DictationFold(stage: dictation) {
                    AttachmentStrip(key: Workspace.newSessionDraft, problem: $problem)
                    let placeholder = "Describe a task for your agent…"
                    TextField(placeholder, text: $prompt, prompt: Text(placeholder).foregroundStyle(Palette.faint), axis: .vertical)
                        .font(.ui(16))
                        .foregroundStyle(Palette.text)
                        .lineLimit(3 ... 8)
                        .focused($focused)
                    DictationNotice(composer: Dictation.newSession)
                }
                ComposerControls(stage: dictation, newSession: true) {
                    AddMenu(key: Workspace.newSessionDraft, problem: $problem, cancel: dictation.cancel) {
                        prompt = SlashCommands.start(prompt)
                        focused = true
                    }
                } settings: {
                    if let host, !host.link.isOnline {
                        Label("\(host.name) is offline", systemImage: "wifi.slash")
                            .font(.ui(12.5, .medium))
                            .foregroundStyle(Palette.muted)
                            .lineLimit(2)
                            .layoutPriority(-1)
                    }
                    ModelButton(choice: $model, hostID: hostID, prominent: true, wraps: true)
                } actions: {
                    DictationButton(stage: dictation)
                    SendButton(enabled: canSend(prompt), action: send)
                        .hiddenWhileDictating(dictation)
                }
            }
            .padding(.leading, 16)
            .padding(.trailing, 10)
            .padding(.top, 14)
            .padding(.bottom, 8)
            .matteGlass(.overArt, cornerRadius: Metrics.composerRadius)
            // One message starts the session, so a second recording never
            // overlaps the first.
            .dictates(dictation, key: Dictation.newSession, draft: $prompt, takesAnother: false) { text, _ in
                guard canSend(text) else { return false }
                prompt = text
                send()
                return true
            }
            .loadsSlashCommands(draft: prompt, hostID: hostID, harness: model.wireHarness, threadID: nil, spaceID: project?.id)
            .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { composerFrame = $0 }

            // While typing the composer rides the keyboard; the rows under it
            // come back when the keyboard goes.
            if !focused {
                FlowRow(spacing: 8) {
                    if project != nil {
                        Menu {
                            Picker("Branch", selection: $branch) {
                                ForEach(project?.branches ?? ["main"], id: \.self) { Text($0).tag($0) }
                            }
                        } label: {
                            CanvasLink(systemImage: "arrow.triangle.branch", title: branch, mono: true)
                        }
                        .canvasMenu()
                    }
                    Menu {
                        Picker("Run on", selection: $runOn) {
                            if githubRepo != nil {
                                // Only on GitHub: cloned on the Cloud computer.
                                if host?.isCloudComputer == true {
                                    Label("New worktree", systemImage: "folder.badge.plus").tag(RunOn.newWorktree)
                                }
                            } else if project != nil {
                                Label("New worktree", systemImage: "folder.badge.plus").tag(RunOn.newWorktree)
                                Label("Current checkout", systemImage: "folder").tag(RunOn.currentCheckout)
                            } else {
                                Label("Home folder", systemImage: "house").tag(RunOn.newWorktree)
                            }
                            // Cloud is the signed-in account's; and a Cloud
                            // computer is where it runs already.
                            if workspace.signedIn, host?.isCloudComputer != true {
                                Label("Cloud", systemImage: "cloud").tag(RunOn.cloud)
                            }
                        }
                        // With several Cloud computers, which one (MC1).
                        if runOn == .cloud, cloudComputers.count > 1 {
                            Picker("Cloud computer", selection: $computerID) {
                                ForEach(cloudComputers) { computer in
                                    Text("\(computer.name) · \(computer.status.label)").tag(computer.deviceID)
                                }
                            }
                        }
                    } label: {
                        CanvasLink(systemImage: runOn.symbol, title: runOnTitle)
                    }
                    .canvasMenu()
                    .accessibilityLabel("Run on")
                    .accessibilityValue(runOnTitle)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 6)
                .padding(.top, 4)
                if let note = belowRow {
                    Text(note)
                        .font(.ui(13))
                        .foregroundStyle(Palette.muted)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 8)
                        .padding(.top, 2)
                }
                if let need = providerNeed {
                    Button(need.button) { connectingProvider = true }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 8)
                        .padding(.top, 6)
                }
            }
        }
        .padding(.horizontal, 14)
        .cloudProviderSheet(isPresented: $connectingProvider, route: providerNeed?.provider.map(ProviderRoute.connect))
        .onChange(of: providerNeed) { _, need in
            // Connected just now: ask the computer about Cloud again.
            if need == nil, let hostID { Task { await workspace.refreshCloud(hostID) } }
        }
    }

    /// Run on's label: for Cloud, the Cloud computer when there's a choice.
    private var runOnTitle: String {
        if runOn == .cloud, cloudComputers.count > 1, let computer = cloudComputer { return computer.name }
        if githubRepo != nil, runOn != .cloud { return "New worktree" }
        return runOn.title(project: project)
    }

    /// Cloud is picked and nothing connected can make a computer for it. The
    /// prompt stays while the person connects one that can.
    private var providerNeed: CloudComputerNeed? { runOn == .cloud && cloudComputer == nil ? workspace.cloudComputerNeed : nil }

    /// The line under Run on: why Cloud can't be used, where it will run, or
    /// the home folder note.
    private var belowRow: String? {
        switch runOn {
        case .cloud:
            if let need = providerNeed { return need.text }
            if let line = workspace.cloudUnavailableLine(host) { return line }
            guard let computer = cloudComputer else { return nil }
            if let githubRepo {
                return computer.status.running
                    ? "Clones \(githubRepo.fullName) on \(computer.name), then runs in a new worktree."
                    : "Starts \(computer.name), clones \(githubRepo.fullName) there, then runs in a new worktree."
            }
            let place = project == nil ? "its home folder" : "a new worktree"
            return computer.status.running
                ? "Runs on \(computer.name) in \(place)."
                : "Starts \(computer.name), then runs there in \(place)."
        case .newWorktree, .currentCheckout:
            if let githubRepo { return "Clones \(githubRepo.fullName) here, then runs in a new worktree." }
            return project == nil ? "Runs in the computer’s home folder, outside any project." : nil
        }
    }

    /// Under the composer: just clear of the keyboard while typing, otherwise
    /// the canvas's resting gap.
    private func bottomGap(_ proxy: GeometryProxy, screenHeight: CGFloat) -> CGFloat {
        guard focused else { return max(120, proxy.size.height * 0.30) }
        let overlap = keyboardTop.map { screenHeight - $0 - proxy.safeAreaInsets.bottom } ?? 0
        return max(0, overlap) + 12
    }

    private func keyboardChanged(_ note: Notification) {
        guard let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect else { return }
        let duration = note.userInfo?[UIResponder.keyboardAnimationDurationUserInfoKey] as? Double ?? 0.25
        // A hidden keyboard ends at the screen's bottom edge: no overlap.
        withAnimation(.easeOut(duration: duration)) { keyboardTop = frame.minY }
    }

    private func applyDefaults() {
        guard hostID == nil else { return }
        let host = request.hostID.flatMap(workspace.host) ?? workspace.hosts.first { $0.link.isOnline } ?? workspace.hosts.first
        hostID = host?.id
        projectID = request.projectID ?? host?.projects.first?.id
        branch = host?.projects.first { $0.id == projectID }?.branches.first ?? "main"
        if request.cloud, workspace.signedIn, host?.isCloudComputer != true { runOn = .cloud }
        // The last choices used on that computer.
        if let last = workspace.threads.filter({ $0.hostID == hostID }).max(by: { $0.updatedAt < $1.updatedAt }) {
            model = last.model
            access = last.access
        }
    }

    private func send() {
        guard canSend(prompt), let host else { return }
        app.voice.releaseHold(.sent)
        let files = attachments
        workspace.draftAttachments[Workspace.newSessionDraft] = nil
        if let githubRepo {
            let id = workspace.createRepoThread(
                hostID: host.id, repo: githubRepo, computerID: runOn == .cloud ? cloudComputer?.deviceID : nil,
                model: model, access: access, prompt: prompt, attachments: files
            )
            dismiss()
            app.showNewThread(id)
            return
        }
        let id = runOn == .cloud
            ? workspace.createCloudThread(
                hostID: host.id, project: project, branch: branch, computerID: cloudComputer?.deviceID,
                model: model, access: access, prompt: prompt, attachments: files
            )
            : workspace.createThread(
                hostID: host.id, project: project, branch: branch, newWorktree: runOn == .newWorktree,
                model: model, access: access, prompt: prompt, attachments: files
            )
        dismiss()
        app.showNewThread(id)
    }
}

/// Where a new session runs (the desktop's Run on).
enum RunOn: Hashable {
    case newWorktree, currentCheckout, cloud

    var symbol: String {
        switch self {
        case .newWorktree: "folder.badge.plus"
        case .currentCheckout: "folder"
        case .cloud: "cloud"
        }
    }

    func title(project: Project?) -> String {
        switch self {
        case .newWorktree: project == nil ? "Home folder" : "New worktree"
        case .currentCheckout: "Current checkout"
        case .cloud: "Cloud"
        }
    }
}

/// The text menus around the composer (desktop: no chip, just icon + label).
/// The menus around the composer, as matte pills. Each draws its own
/// background so nothing is composited offscreen: iOS morphs a menu back
/// from a snapshot of its label, and a shared shadow left a flat gray
/// rectangle behind after picking (iOS 27).
private struct CanvasLink: View {
    var systemImage: String
    var title: String
    var mono = false

    var body: some View {
        HStack(spacing: 6) {
            Image(systemName: systemImage).font(.system(size: 12, weight: .medium))
            Text(title)
                .font(mono ? .uiMono(13.5, .medium) : .ui(13.5, .medium))
                .multilineTextAlignment(.leading)
                .lineLimit(2)
                .layoutPriority(-1)
            Chevron()
        }
        .foregroundStyle(Palette.text)
        .padding(.horizontal, 12)
        .padding(.vertical, 4)
        .frame(minHeight: 34)
        .matteGlass(.overArt, in: RoundedRectangle(cornerRadius: 17))
        .frame(minHeight: Metrics.minTarget)
        .contentShape(Rectangle())
    }
}

private extension View {
    /// A menu without the system's pressed highlight around its label.
    func canvasMenu() -> some View {
        menuStyle(.button).buttonStyle(.plain)
    }
}

private struct NoComputers: View {
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(spacing: 12) {
            Text("Pair a computer first").font(.ui(20, .semibold))
            Text("Sessions run on your computers. Pair one, or sign in to the Halterio account they use.")
                .font(.ui(15))
                .foregroundStyle(Palette.muted)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
            Button("Pair a computer") {
                dismiss()
                app.pairing = AppModel.PairingRequest()
            }
            .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46))
            SignInButton()
        }
        .padding(24)
        .matteGlass(.overArt, cornerRadius: Metrics.composerRadius)
        .padding(.horizontal, 20)
    }
}
