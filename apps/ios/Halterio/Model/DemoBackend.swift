import Foundation

/// A scripted workspace: three computers, a handful of threads, and agents that
/// answer, ask for permission and stream. Used until the Direct Link client
/// lands, and for captures and tests after that.
@MainActor
final class DemoBackend: WorkspaceBackend {
    private var runs: [String: Task<Void, Never>] = [:]
    private let speed: Double
    /// Timers switched in the demo's Schedule, by automation id.
    private var timersEnabled: [String: Bool] = [:]

    private let providers: DemoProviders
    /// How agents use Cloud; what its machines do is said again after each
    /// change (`DemoCloudUse.publish`).
    let cloudUse: DemoCloudUse

    /// `speed` scales every delay; tests run at 0.
    init(speed: Double = 1, providers: DemoProviders.State = .connected, use: DemoCloudUse.State = .usual) {
        self.speed = speed
        self.providers = DemoProviders(providers)
        // An edge from before cloud providers is from before the setting too.
        cloudUse = DemoCloudUse(providers == .old ? .old : use)
    }

    /// `signedIn`: with the demo's Halterio account (`DemoData.signIn`),
    /// and with it Cloud. `reachesCloud` false keeps the running Cloud
    /// computer behind Studio, which relays it, instead of the phone
    /// reaching it itself. Signed out, the demo has no Cloud at all.
    /// `wslDistro`: add a Windows computer that relays a WSL distro (W7c).
    /// `providers`: the cloud providers the account has connected. `use`: how
    /// it lets agents use Cloud.
    static func makeWorkspace(
        speed: Double = 1, now: Date = .now, signedIn: Bool = false, reachesCloud: Bool = true, wslDistro: Bool = false,
        providers: DemoProviders.State = .connected, use: DemoCloudUse.State = .usual
    ) -> Workspace {
        let workspace = Workspace(isDemo: true)
        let backend = DemoBackend(speed: speed, providers: providers, use: use)
        workspace.backend = backend
        DemoData.fill(workspace, now: now)
        if wslDistro { DemoData.withWslDistro(workspace, now: now) }
        if signedIn {
            DemoData.signIn(workspace, now: now, reachesCloud: reachesCloud)
            if providers.withoutComputers {
                // A computer has nothing to say of Cloud where none is offered.
                DemoData.withoutCloudComputers(workspace, answer: providers == .unoffered ? .notSignedIn : .noCloudComputer)
                workspace.accountCloud?.available = providers == .sandboxes
            }
            let connected = backend.providers.read(workspace)
            workspace.accountCloud?.providers = connected
            backend.cloudUse.publish(workspace)
        } else {
            DemoData.withoutCloud(workspace)
        }
        return workspace
    }

    // MARK: Halterio account (MC2)

    /// Nothing is asked: only what runs now is counted again.
    func refreshAccount(in workspace: Workspace) async { cloudUse.publish(workspace) }

    func setCloudUse(_ was: CloudAgentUse, _ setting: CloudUseSetting, _ value: UInt32?, in workspace: Workspace) async throws -> CloudAgentUse {
        try await pause(0.4)
        return cloudUse.set(setting, value, in: workspace) ?? was
    }

    /// Start or stop one of the account's Cloud computers: the step, then
    /// its end.
    func accountCloudComputer(_ action: CloudAction, computerID: String, in workspace: Workspace) async throws {
        Task { @MainActor [self] in
            try? await pause(2.5)
            guard let index = workspace.accountCloud?.computers.firstIndex(where: { $0.id == computerID }) else { return }
            workspace.accountCloud?.computers[index].state = action == .start ? "ready" : "stopped"
            // The phone reaches a running one itself.
            if let host = workspace.hosts.firstIndex(where: { $0.cloudComputerID == computerID }) {
                workspace.hosts[host].link = action == .start ? .connected(.internet, rttMilliseconds: 64) : .offline(lastSeen: .now)
            }
            cloudUse.publish(workspace)
        }
    }

    /// A new Cloud computer: set up, then running.
    func addCloudComputer(machine: String?, in workspace: Workspace) async throws {
        let count = workspace.accountCloud?.computers.count ?? 0
        let computer = CloudComputer(
            id: "cc-demo-\(count + 1)", deviceID: nil, name: count == 0 ? "Cloud computer" : "Cloud computer \(count + 1)",
            machine: machine ?? "default", state: "provisioning", failedAction: nil
        )
        workspace.accountCloud?.computers.append(computer)
        Task { @MainActor [self] in
            try? await pause(4)
            guard let index = workspace.accountCloud?.computers.firstIndex(where: { $0.id == computer.id }) else { return }
            workspace.accountCloud?.computers[index].state = "ready"
        }
    }

    // MARK: Cloud providers

    func connectCloudProvider(_ provider: String, key: String, in workspace: Workspace) async throws -> AccountProviders {
        try await pause(0.9)
        try providers.connect(provider, key: key)
        return connected(workspace)
    }

    func startCloudProviderSignIn(_ provider: String, in workspace: Workspace) async throws -> CloudProviderSignIn {
        try await pause(0.4)
        return providers.startSignIn(provider)
    }

    func cloudProviderSignInStep(_ signIn: CloudProviderSignIn, in workspace: Workspace) async -> CloudProviderSignInStep {
        let step = providers.step(signIn)
        if step == .connected {
            let providers = connected(workspace)
            workspace.accountCloud?.providers = providers
        }
        return step
    }

    func setCloudMachinePlace(_ what: CloudMachineUse, connectionID: String, in workspace: Workspace) async throws -> AccountProviders {
        try await pause(0.3)
        providers.setPlace(what, connectionID: connectionID)
        return providers.read(workspace)
    }

    func disconnectCloudProvider(_ connection: CloudConnection, forget: Bool, in workspace: Workspace) async throws -> CloudDisconnect {
        try await pause(0.5)
        if connection.hasMachines {
            guard forget else { return .machinesLeft(text: connection.disconnectText) }
            // Halterio forgets them.
            DemoData.withoutCloudComputers(workspace)
        }
        providers.disconnect(connection)
        return .done(providers: connected(workspace))
    }

    /// Cloud is there while a provider is connected.
    private func connected(_ workspace: Workspace) -> AccountProviders {
        let read = providers.read(workspace)
        workspace.accountCloud?.available = !read.connections.isEmpty
        return read
    }

    /// The demo's Cloud computer has Claude Code signed in and Codex not.
    private var signedInAgents: Set<Harness> = [.claudeCode]

    func agentAccounts(hostID: String, in workspace: Workspace) async throws -> [AgentAccountRow] {
        signedInAgents.sorted { $0.rawValue < $1.rawValue }.map { harness in
            AgentAccountRow(
                id: harness.rawValue, harness: harness,
                label: harness == .claudeCode ? "dani@halterio-demo.dev · Max" : "dani@halterio-demo.dev · Plus", active: true
            )
        }
    }

    func startAgentLogin(hostID: String, harness: Harness, in workspace: Workspace) async throws -> AgentLogin {
        try? await pause(0.6)
        // Claude Code shows a code to paste back; Codex takes one typed in.
        return AgentLogin(
            id: "login-\(harness.rawValue)", url: "https://halterio.com",
            userCode: harness == .codex ? "ABCD-1234" : nil
        )
    }

    func completeAgentLogin(hostID: String, loginID: String, code: String, in workspace: Workspace) async throws {
        try? await pause(0.8)
        signedInAgents.insert(.claudeCode)
    }

    func agentLoginFinished(hostID: String, loginID: String, in workspace: Workspace) async throws -> Bool {
        try? await pause(3)
        signedInAgents.insert(.codex)
        return true
    }

    func sent(_ text: String, threadID: String, steer: Bool, in workspace: Workspace) {
        run(threadID, in: workspace) { [self] in
            // A session on an asleep Cloud computer wakes it first (MC1).
            if let thread = workspace.thread(threadID), let computer = workspace.cloudComputer(of: thread), !computer.status.running {
                if let index = workspace.index(of: threadID) {
                    workspace.threads[index].activity = cloudWakingText(computer: computer.name)
                }
                if computer.state != "starting" {
                    await workspace.cloudComputer(.start, computer.id, hostID: thread.hostID)
                }
                try await pause(2.6)
            }
            if let index = workspace.index(of: threadID) {
                workspace.threads[index].activity = "Thinking…"
            }
            try await pause(0.9)
            let reading = ToolLine(id: UUID().uuidString, verb: .read, subject: "3 files", detail: nil)
            workspace.append(.tools(id: UUID().uuidString, lines: [reading]), to: threadID)
            try await stream(
                steer
                    ? "Got it, switching to that now. I'll keep the changes so far and pick up from there."
                    : "On it. I'll look through the relevant code first, then make the change and run the tests that cover it.",
                into: threadID, workspace: workspace
            )
            workspace.finishTurn(threadID)
        }
    }

    func respond(threadID: String, decision: Workspace.Decision, requestID: String, in workspace: Workspace, completion: @escaping (Bool) -> Void) {
        #if DEBUG
        if requestID == "demo-failed" { return completion(false) }
        #endif
        completion(true)
        run(threadID, in: workspace) { [self] in
            switch decision {
            case .deny:
                try await stream(
                    "Okay, I won't run that. I'll stub the request in the test with a small fake fetch instead.",
                    into: threadID, workspace: workspace
                )
            case let .answer(option):
                try await stream("Going with “\(option)”.", into: threadID, workspace: workspace)
            case let .answers(answers):
                let labels = answers.flatMap(\.labels).joined(separator: ", ")
                try await stream("Going with “\(labels)”.", into: threadID, workspace: workspace)
            case .allow, .allowForThread:
                if let index = workspace.index(of: threadID) {
                    workspace.threads[index].activity = "$ pnpm add -D msw@2"
                }
                try await pause(1.2)
                let ran = ToolLine(id: UUID().uuidString, verb: .ran, subject: "pnpm add -D msw@2", detail: "+ msw 2.6.4")
                let test = ToolLine(id: UUID().uuidString, verb: .ran, subject: "pnpm test --filter auth", detail: "12 passed")
                workspace.append(.tools(id: UUID().uuidString, lines: [ran, test]), to: threadID)
                if let index = workspace.index(of: threadID) {
                    workspace.threads[index].additions += 49
                    workspace.threads[index].deletions += 2
                }
                try await stream(
                    "All 12 auth tests pass, including the new retry case: a 401 now rotates the refresh token once and replays the queued requests with the new access token.",
                    into: threadID, workspace: workspace
                )
            }
            workspace.finishTurn(threadID)
        }
    }

    func stopped(threadID: String, in workspace: Workspace) {
        runs[threadID]?.cancel()
        runs[threadID] = nil
    }

    /// Bundled `GetChangeRequest` replies (two recorded from a real engine),
    /// fetched "through" the host, so an offline host fails like the real path.
    func changeRequest(url: String, hostID: String, refresh: Bool, in workspace: Workspace) async throws -> ChangeRequestDetail {
        try await pause(0.5)
        if let host = workspace.host(hostID), !host.link.isOnline {
            throw WorkspaceError.offline(host.name)
        }
        guard let detail = DemoData.changeRequest(url) else { throw WorkspaceError.notFound }
        return detail
    }

    func postComment(url: String, body: String, hostID: String, in workspace: Workspace) async throws -> ChangeRequestComment {
        try await pause(0.4)
        if let host = workspace.host(hostID), !host.link.isOnline {
            throw WorkspaceError.offline(host.name)
        }
        let login = workspace.changeRequests[url]?.detail.viewerLogin ?? "you"
        return ChangeRequestComment(
            id: UUID().uuidString, author: login, body: body,
            createdAt: Date.now.formatted(.iso8601), viewerDidAuthor: true
        )
    }

    // MARK: Cloud (MC1)

    /// The demo's computers answer from what `DemoData` put in the store.
    func refreshCloud(hostID: String, in workspace: Workspace) async {}

    // MARK: The Hive

    func hiveHome(threadID: String, in workspace: Workspace) async throws -> HiveHome {
        workspace.hiveHomes[threadID] ?? HiveHome(home: "", files: [])
    }

    func hiveFile(threadID: String, name: String, in workspace: Workspace) async throws -> HiveFileContent {
        guard let content = DemoData.hiveFiles[name] else { throw WorkspaceError.notFound }
        // Read as the live reply is (a playbook without its front matter).
        return try parseHiveFile(json: Wire.json(["name": name, "content": content]))
    }

    /// The row changes in the store (`Workspace.setHivePaused`).
    func hivePaused(threadID: String, paused: Bool, in workspace: Workspace) async throws {
        try await pause(0.4)
    }

    /// The answer arrives as the person's message, queued while it runs.
    /// The demo's queue has no rows: the reply names none, as an older
    /// computer's does.
    func hiveAnswered(_ text: String, threadID: String, in workspace: Workspace) async throws -> String {
        try await pause(0.3)
        workspace.send(text, to: threadID)
        return "{}"
    }

    /// Scout's timers (`Resources/Demo/hive-timers.json`, read by the
    /// shared rules' tests too), dated from now; nobody else has any.
    func hiveTimers(threadID: String, in workspace: Workspace) async throws -> String {
        try await pause(0.4)
        guard threadID == "hive-scout" else { return #"{"automations":[]}"# }
        return DemoData.hiveTimers(now: .now, enabled: timersEnabled)
    }

    func hiveTimer(_ automationID: String, enabled: Bool, threadID: String, in workspace: Workspace) async throws {
        try await pause(0.4)
        timersEnabled[automationID] = enabled
    }

    /// Start or stop: the step, then its end, like the edge.
    func cloudComputer(_ action: CloudAction, computerID: String, hostID: String, in workspace: Workspace) async throws {
        guard workspace.cloud(hostID).access.isAvailable else { throw WorkspaceError.notFound }
        Task { @MainActor [self] in
            try? await pause(2.5)
            guard var state = workspace.cloudStates[hostID],
                  let index = state.computers.firstIndex(where: { $0.id == computerID }) else { return }
            state.computers[index].state = action == .start ? "ready" : "stopped"
            workspace.cloudStates[hostID] = state
            // A session waiting on the computer goes on once it runs.
            guard action == .start, let device = state.computers[index].deviceID else { return }
            for thread in workspace.threads where thread.computerID == device && thread.activity == cloudWakingText(computer: state.computers[index].name) {
                if let at = workspace.index(of: thread.id) { workspace.threads[at].activity = "Thinking…" }
            }
        }
    }

    /// A Cloud session: placed on the default (or picked) Cloud computer,
    /// which starts first when it is asleep, then runs like any other.
    func createCloudThread(
        hostID: String, project: Project?, branch: String, computerID: String?,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String {
        let prompt = DemoComposer.stage(prompt, attachments: attachments, in: workspace)
        let computer = workspace.cloud(hostID).computers.first { $0.deviceID == computerID }
            ?? workspace.defaultCloudComputer(hostID: hostID, project: project)
        guard let computer else { return "" }
        let id = UUID().uuidString
        let title = Workspace.title(for: prompt)
        workspace.threads.append(ThreadSummary(
            id: id, hostID: hostID, project: project ?? .none, title: title,
            branch: project == nil ? nil : "halterio/\(Workspace.slug(title))", additions: 0, deletions: 0,
            model: model, access: access, indicator: .working,
            activity: computer.status.running ? "Starting…" : cloudWakingText(computer: computer.name),
            updatedAt: .now, computerID: computer.deviceID, computerName: computer.name,
            onCloudComputer: true
        ))
        workspace.transcripts[id] = [.user(id: UUID().uuidString, text: prompt)]
        run(id, in: workspace) { [self] in
            if !computer.status.running {
                await workspace.cloudComputer(.start, computer.id, hostID: hostID)
                try await pause(2.6)
            }
            if let index = workspace.index(of: id) { workspace.threads[index].activity = "Cloning \(project?.name ?? "the project")…" }
            try await pause(1.2)
            try await stream(
                "Running on \(computer.name) in a fresh worktree. I'll make the change there and push the branch when it's done.",
                into: id, workspace: workspace
            )
            workspace.finishTurn(id)
        }
        return id
    }

    // MARK: Scripting

    // MARK: GitHub repositories (Cloud)

    func githubRepos(in workspace: Workspace) async throws -> GithubRepoListing {
        try? await pause(0.6)
        return .ok(DemoData.githubRepos)
    }

    /// A session on a repository that is only on GitHub: cloned on the Cloud
    /// computer (the host itself, or the one `hostID` places it on).
    func createRepoThread(
        hostID: String, repo: GithubRepo, computerID: String?,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String {
        let prompt = DemoComposer.stage(prompt, attachments: attachments, in: workspace)
        let name = repo.fullName.split(separator: "/").last.map(String.init) ?? repo.fullName
        let project = Project(id: GithubChoice.tag(repo.fullName), name: name, branches: [repo.defaultBranch], githubRepo: repo.fullName)
        guard workspace.host(hostID)?.isCloudComputer == true else {
            return createCloudThread(
                hostID: hostID, project: project, branch: repo.defaultBranch, computerID: computerID,
                model: model, access: access, prompt: prompt, attachments: [], in: workspace
            )
        }
        let id = UUID().uuidString
        let title = Workspace.title(for: prompt)
        workspace.threads.append(ThreadSummary(
            id: id, hostID: hostID, project: project, title: title,
            branch: "halterio/\(Workspace.slug(title))", additions: 0, deletions: 0,
            model: model, access: access, indicator: .working, activity: "Cloning \(repo.fullName)…",
            updatedAt: .now
        ))
        workspace.transcripts[id] = [.user(id: UUID().uuidString, text: prompt)]
        run(id, in: workspace) { [self] in
            try await pause(1.2)
            try await stream(
                "Cloned \(repo.fullName) and started from \(repo.defaultBranch) in a fresh worktree. I'll make the change there.",
                into: id, workspace: workspace
            )
            workspace.finishTurn(id)
        }
        return id
    }

    private func run(_ threadID: String, in workspace: Workspace, _ body: @escaping @MainActor () async throws -> Void) {
        runs[threadID]?.cancel()
        runs[threadID] = Task { @MainActor in
            do { try await body() } catch {}
        }
    }

    /// Captures run at speed 0: nothing streams on.
    var speedIsZero: Bool { speed == 0 }

    func pause(_ seconds: Double) async throws {
        guard speed > 0 else { return }
        try await Task.sleep(for: .seconds(seconds * speed))
    }

    /// Stream a reply a few words at a time, like coalesced token frames.
    private func stream(_ text: String, into threadID: String, workspace: Workspace) async throws {
        let entryID = UUID().uuidString
        var shown = ""
        for word in text.split(separator: " ", omittingEmptySubsequences: false) {
            shown += shown.isEmpty ? String(word) : " " + word
            workspace.setStreamingText(shown, entryID: entryID, in: threadID)
            try await pause(0.045)
        }
    }
}

@MainActor
enum DemoData {
    /// The demo account’s GitHub repositories (`billing` is a project on the Cloud computer already).
    static let githubRepos = [
        GithubRepo(fullName: "acme/billing", pushedAt: 1_763_200_000_000),
        GithubRepo(fullName: "acme/mobile-shell", isPrivate: true, pushedAt: 1_763_100_000_000),
        GithubRepo(fullName: "acme/infra", defaultBranch: "trunk", isPrivate: true, pushedAt: 1_762_900_000_000),
    ]

    static let pr54 = "https://github.com/zobeli-dev/halterio/pull/54"
    static let pr51 = "https://github.com/zobeli-dev/halterio/pull/51"
    static let pr214 = "https://github.com/acme/web-app/pull/214"
    static let pr219 = "https://github.com/acme/api/pull/219"

    /// `Resources/Demo/change-request-<repo>-<number>.json`.
    /// The Hive (H5): Scout leads a crew of five, one of which needs the
    /// person, and its digest asks for one more thing; Quill is alone and quiet; Lumen was just made and is setting up.
    static func hive(
        _ workspace: Workspace, now: Date,
        models: (opus: ModelChoice, codex: ModelChoice, haiku: ModelChoice),
        projects: (webApp: Project, halterio: Project, docs: Project)
    ) {
        let (opus, codex, haiku) = models
        let (webApp, halterio, docs) = projects
        func bug(_ id: String, _ title: String, project: Project, model: ModelChoice, _ indicator: ChatIndicator, ago: TimeInterval,
                 activity: String? = nil, preview: String? = nil, parent: String? = nil, branch: String? = nil,
                 pending: PendingRequest? = nil, archived: Bool = false, pullRequest: Int? = nil) -> ThreadSummary {
            ThreadSummary(
                id: id, hostID: "studio", project: project, title: title, branch: branch ?? project.branches.first,
                additions: 0, deletions: 0, model: model, access: .acceptEdits, indicator: indicator, activity: activity,
                updatedAt: now.addingTimeInterval(-ago), pending: pending,
                pullRequest: pullRequest, pullRequestURL: pullRequest.map { "https://github.com/acme/web-app/pull/\($0)" },
                archived: archived, parentID: parent, preview: preview
            )
        }
        workspace.threads += [
            bug("hive-scout", "Scout", project: webApp, model: opus, .working, ago: 60, activity: "Reading 3 crew reports",
                preview: "Two crew sessions are done; the checkout one needs you."),
            bug("scout-checkout", "Fix the flaky checkout test", project: webApp, model: haiku, .awaitingInput, ago: 3 * 60,
                parent: "hive-scout", branch: "halterio/still-pond",
                pending: PendingRequest(
                    id: "req-scout", harness: .claudeCode,
                    kind: .question(prompt: "Pin the clock in the test, or fix the debounce in the cart?", options: ["Pin the clock", "Fix the debounce"]),
                    options: ["Pin the clock", "Fix the debounce"]
                )),
            bug("scout-deps", "Update the date library", project: webApp, model: codex, .working, ago: 2 * 60,
                activity: "$ pnpm test", parent: "hive-scout", branch: "halterio/brisk-fern"),
            bug("scout-a11y", "Audit the forms for labels", project: webApp, model: haiku, .working, ago: 4 * 60,
                activity: "Reading src/forms/…", parent: "hive-scout"),
            bug("scout-readme", "Refresh the README", project: webApp, model: haiku, .completed, ago: 25 * 60, parent: "hive-scout"),
            bug("scout-bench", "Benchmark the list view", project: webApp, model: codex, .idle, ago: 3 * 3600, parent: "hive-scout"),
            // Settled crew with the reports they left (H9).
            bug("scout-coupon", "Coupon codes ignore case", project: webApp, model: haiku, .idle, ago: 5 * 3600,
                parent: "hive-scout", archived: true, pullRequest: 412),
            bug("scout-tax", "Round the tax to cents", project: webApp, model: haiku, .idle, ago: 26 * 3600,
                parent: "hive-scout", archived: true),
            // Scout's other conversation (H13).
            bug("scout-morning", "Morning check", project: webApp, model: opus, .idle, ago: 40 * 60,
                preview: "Nothing is stuck this morning."),
            bug("hive-quill", "Quill", project: docs, model: haiku, .idle, ago: 2 * 3600,
                preview: "The changelog for 0.7 is drafted in NOTES.md."),
            bug("hive-lumen", "Lumen", project: halterio, model: opus, .working, ago: 20),
        ]
        workspace.transcripts["hive-scout"] = [
            .kickoff(id: "k0"),
            .assistant(id: "a0", text: "Hi, I’m Scout. I plan the work, keep the notes and run a crew of sessions that build, review and research; you steer. What am I for, and what should I start on?"),
            .user(id: "u1", text: "Keep web-app healthy: flaky tests, stale dependencies, accessibility. Start with all three."),
            .assistant(id: "a1", text: "Saved that as my purpose. Started four crew sessions: the flaky checkout test, the date library, a forms audit and the README. I’ll tell you what needs you."),
            // It proposes a bug of its own (§7): the phone shows it only.
            .hiveProposal(id: "p0/hp", proposal: HiveProposal(
                name: "Docs keeper", purpose: "Keep the docs in step with every release.", species: "moth",
                spaceIDs: ["web-app", "space-elsewhere"], githubRepos: ["acme/site"]
            )),
        ]
        workspace.transcripts["hive-quill"] = [
            .kickoff(id: "k0"),
            .assistant(id: "a0", text: "Hi, I’m Quill. What am I for?"),
            .user(id: "u1", text: "Write the release notes for every version."),
            .assistant(id: "a1", text: "The changelog for 0.7 is drafted in NOTES.md."),
        ]
        workspace.transcripts["hive-lumen"] = [.kickoff(id: "k0")]
        workspace.transcripts["scout-checkout"] = [
            .user(id: "u1", text: "Find why the checkout test fails one run in ten."),
            .assistant(id: "a1", text: "It races the cart’s debounce. Pin the clock in the test, or fix the debounce in the cart?"),
        ]
        let created = now.addingTimeInterval(-9 * 86400)
        workspace.hive = [
            // Its digest's "Needs you" (H3b): one line names a crew session
            // and stands for it, one is the lead's own.
            // One offers answers to tap (H10); one is its other
            // conversation's (H13).
            HiveMember(
                sessionId: "hive-scout", species: "ladybug", createdAtMs: millis(created), spaceIds: [], githubRepos: [],
                needs: [
                    "Pick how to fix Fix the flaky checkout test: pin the clock or fix the debounce",
                    "Move the date library to its next major version? [Move it now | After the release]",
                    "Pick a time for the morning check",
                ],
                needsFrom: ["hive-scout", "hive-scout", "scout-morning"],
                needsAtMs: millis(now) - 600_000,
                purpose: "Keep web-app healthy: flaky tests, stale dependencies, accessibility.",
                paused: false, held: 0,
                threads: [HiveMemberThread(sessionId: "scout-morning", createdAtMs: millis(now) - 3_600_000)]
            ),
            // Paused, with two reports waiting on its computer (H11).
            HiveMember(
                sessionId: "hive-quill", species: "moth", createdAtMs: millis(created) + 1000, spaceIds: [], githubRepos: [],
                needs: [], needsFrom: [], needsAtMs: nil, purpose: "Release notes for every version.", paused: true, held: 2, threads: []
            ),
            HiveMember(
                sessionId: "hive-lumen", species: "firefly", createdAtMs: millis(now) - 30_000, spaceIds: [], githubRepos: [],
                needs: [], needsFrom: [], needsAtMs: nil, purpose: nil, paused: false, held: 0, threads: []
            ),
        ]
        workspace.hiveHomes["hive-scout"] = hiveHome(now: now)
    }

    static func hiveHome(now: Date) -> HiveHome {
        let at = { (ago: TimeInterval) in millis(now.addingTimeInterval(-ago)) }
        return HiveHome(home: "~/Library/Application Support/Halterio/hive/hive-scout", files: [
            HiveHomeFile(name: "reports/scout-readme.md", title: "scout-readme", bytes: 412, modifiedMs: at(25 * 60),
                         preview: "# Refresh the README\nDone: install steps for pnpm 10, the new env vars, and a screenshot of the dashboard.",
                         kind: .report, tidied: nil),
            // Tidied last night (H14).
            HiveHomeFile(name: "NOTES.md", title: "Notes", bytes: 7 * 1024, modifiedMs: at(30 * 60),
                         preview: "# Scout\nFor: keeping web-app healthy. 2026-11-18: the person wants small PRs, one per fix.",
                         kind: .own, tidied: HiveTidy(atMs: at(10 * 3600), before: 18 * 1024, after: 7 * 1024)),
            HiveHomeFile(name: "CREW.md", title: "Crew rules", bytes: 96, modifiedMs: at(50 * 60),
                         preview: "- One pull request per fix, under 300 lines.\n- Run the whole test suite before reporting.",
                         kind: .own, tidied: nil),
            HiveHomeFile(name: "RULES.md", title: "Rules", bytes: 120, modifiedMs: at(55 * 60),
                         preview: "- Ask before touching the payment code.\n- Report in the morning, not at night.",
                         kind: .own, tidied: nil),
            HiveHomeFile(name: "reports/coupon-codes-scoutcou.md", title: "coupon-codes-scoutcou", bytes: 380, modifiedMs: at(5 * 3600),
                         preview: "# Coupon codes ignore case\n\nIts result: done\n- Codes are case-insensitive now, with a test for each path.\nPull request: https://github.com/acme/web-app/pull/412\n",
                         kind: .report, tidied: nil),
            HiveHomeFile(name: "reports/tax-scouttax.md", title: "tax-scouttax", bytes: 220, modifiedMs: at(26 * 3600),
                         preview: "# Round the tax to cents\n\nRounded half-even at the line, not the total.\n",
                         kind: .report, tidied: nil),
            // Its own playbook (H17).
            HiveHomeFile(name: "playbooks/release/SKILL.md", title: "release", bytes: 300, modifiedMs: at(2 * 86400),
                         preview: "# Release\n1. Tag main. 2. Draft the notes from NOTES.md.", kind: .playbook, tidied: nil),
        ])
    }

    static let hiveFiles: [String: String] = [
        "NOTES.md": "# Scout\n\nFor: keeping web-app healthy (flaky tests, stale dependencies, accessibility).\n\n## Decisions\n\n- 2026-11-18: small pull requests, one per fix.\n\n## Crew\n\n- Fix the flaky checkout test: needs a call on the clock.\n- Update the date library: running.\n- Audit the forms for labels: running.\n- Refresh the README: done.\n",
        "CREW.md": "- One pull request per fix, under 300 lines.\n- Run the whole test suite before reporting.\n",
        "RULES.md": "- Ask before touching the payment code.\n- Report in the morning, not at night.\n",
        "playbooks/release/SKILL.md": "---\nname: release\ndescription: Cut a release of web-app\n---\n\n# Release\n\n1. Tag main.\n2. Draft the notes from NOTES.md.\n",
        "reports/scout-readme.md": "# Refresh the README\n\nDone: install steps for pnpm 10, the new env vars, and a screenshot of the dashboard.\n\nNeeds: nothing.\n\nNext time: the screenshot script lives in scripts/shots.sh.\n",
    ]

    static func millis(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1000).rounded()) }

    /// A bug on build-box, which is offline, with a crew report waiting on
    /// another computer: its row says so (docs/design/hive.md §4). Added for
    /// the `hiveAway` screen only.
    static func withAwayBug(_ workspace: Workspace, now: Date) {
        let api = workspace.host("build-box")?.projects.first ?? .none
        let model = ModelChoice(harness: .claudeCode, model: "Opus 4.6", reasoning: "high")
        workspace.threads += [
            ThreadSummary(
                id: "hive-nightly", hostID: "build-box", project: api, title: "Nightly", branch: "main",
                additions: 0, deletions: 0, model: model, access: .acceptEdits, indicator: .idle, activity: nil,
                updatedAt: now.addingTimeInterval(-3 * 3600), preview: "Last night’s build was green."
            ),
            ThreadSummary(
                id: "nightly-flake", hostID: "studio", project: api, title: "Chase the flaky rate-limit test", branch: "main",
                additions: 0, deletions: 0, model: model, access: .acceptEdits, indicator: .completed, activity: nil,
                updatedAt: now.addingTimeInterval(-20 * 60), parentID: "hive-nightly"
            ),
        ]
        workspace.hive.append(HiveMember(
            sessionId: "hive-nightly", species: "beetle", createdAtMs: millis(now) - 86_400_000, spaceIds: [], githubRepos: [],
            needs: [], needsFrom: [], needsAtMs: nil, purpose: "Keep main building every night.", paused: false, held: 0, threads: []
        ))
    }

    /// `Resources/Demo/hive-timers.json`, a `ListAutomations` reply shared
    /// with the Rust tests, with its next run moved to tomorrow 09:00 and
    /// the switches the demo flipped.
    static func hiveTimers(now: Date, enabled: [String: Bool]) -> String {
        guard let resource = Bundle.main.url(forResource: "hive-timers", withExtension: "json"),
              let data = try? Data(contentsOf: resource),
              var snapshot = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              var automations = snapshot["automations"] as? [[String: Any]] else { return #"{"automations":[]}"# }
        let calendar = Calendar.current
        let tomorrow = calendar.date(
            bySettingHour: 9, minute: 0, second: 0, of: calendar.date(byAdding: .day, value: 1, to: now) ?? now
        ) ?? now
        for index in automations.indices {
            var automation = automations[index]["automation"] as? [String: Any] ?? [:]
            if let id = automation["id"] as? String, let on = enabled[id] { automation["enabled"] = on }
            automations[index]["automation"] = automation
            if automations[index]["nextRunAt"] != nil {
                automations[index]["nextRunAt"] = ISO8601DateFormatter().string(from: tomorrow)
            }
        }
        snapshot["automations"] = automations
        let out = (try? JSONSerialization.data(withJSONObject: snapshot)) ?? data
        return String(decoding: out, as: UTF8.self)
    }

    static func changeRequest(_ url: String) -> ChangeRequestDetail? {
        let parts = url.split(separator: "/")
        guard parts.count >= 2, let resource = Bundle.main.url(
            forResource: "change-request-\(parts[parts.count - 3])-\(parts[parts.count - 1])", withExtension: "json"
        ), let data = try? Data(contentsOf: resource) else { return nil }
        return try? JSONDecoder().decode(ChangeRequestDetail.self, from: data)
    }

    /// `Resources/Demo/cloud-computers.json`: a `CloudComputers` reply, shared
    /// with the Android demo.
    static func cloudComputers() -> [CloudComputer] {
        guard let resource = Bundle.main.url(forResource: "cloud-computers", withExtension: "json"),
              let data = try? Data(contentsOf: resource),
              let list = try? JSONDecoder().decode(WireCloudComputers.self, from: data) else { return [] }
        return list.computers.map(\.model)
    }

    /// The demo's Halterio account, for the screens that show one.
    static let account = AccountInfo(
        userID: "user_demo", email: "dani@halterio-demo.dev", name: "Dani Demo",
        workspaceID: "org_demo", workspaceName: "Halterio Demo"
    )

    /// A Windows computer that relays its WSL distro (W7c): its own project
    /// and the distro's, and a session running in the distro. Added for the
    /// `wsl…` screens only, so the rest of the demo stays as it was.
    static func withWslDistro(_ workspace: Workspace, now: Date) {
        let site = Project(id: "pc-site", name: "game-site", branches: ["main"], path: "D:\\Git\\game-site")
        let engine = Project(
            id: "wsl-engine", name: "engine", branches: ["main", "feat/linux-build"],
            computerID: "wsl-ubuntu", computerName: "Ubuntu (WSL)", path: "/home/dani/engine"
        )
        let dots = Project(
            id: "wsl-dotfiles", name: "dotfiles", branches: ["main"],
            computerID: "wsl-ubuntu", computerName: "Ubuntu (WSL)", path: "/home/dani/dotfiles"
        )
        workspace.hosts.append(Host(
            id: "gaming-pc", name: "Gaming PC", kind: .desktop, platform: "Windows",
            link: .connected(.lan, rttMilliseconds: 9),
            scopes: [.observe, .drive, .review, .workspace], projects: [site, engine, dots],
            addresses: ["192.168.1.40:28655"], fingerprint: "5a0c-91e2-33bd-7f48",
            distros: [RelayedComputer(id: "wsl-ubuntu", name: "Ubuntu (WSL)")]
        ))
        workspace.threads.append(ThreadSummary(
            id: "wsl-build", hostID: "gaming-pc", project: engine, title: "Make the engine build on Linux",
            branch: "feat/linux-build", additions: 41, deletions: 6,
            model: DemoComposer.opus, access: .acceptEdits,
            indicator: .working, activity: "$ cargo build --release", updatedAt: now.addingTimeInterval(-90),
            computerID: "wsl-ubuntu", computerName: relayedDeviceName(deviceName: "Ubuntu (WSL)", hostName: "Gaming PC")
        ))
    }

    /// A phone that only paired: no Cloud. `fill` writes the whole demo,
    /// Cloud included; this takes it back out.
    static func withoutCloud(_ workspace: Workspace) {
        for thread in workspace.threads where thread.onCloudComputer {
            workspace.transcripts[thread.id] = nil
        }
        workspace.threads.removeAll(where: \.onCloudComputer)
        workspace.cloudStates = [:]
        for index in workspace.hosts.indices {
            workspace.hosts[index].scopes.removeAll { $0 == .cloud }
        }
    }

    /// Signed in with no Cloud computer (no cloud provider connected yet, or
    /// one disconnected with its machines left there): what ran on them goes.
    /// `answer`: what a computer says of Cloud then.
    static func withoutCloudComputers(_ workspace: Workspace, answer: CloudUnavailable = .noCloudComputer) {
        for thread in workspace.threads where thread.onCloudComputer {
            workspace.transcripts[thread.id] = nil
            workspace.sandbox.records[thread.id] = nil
        }
        workspace.threads.removeAll(where: \.onCloudComputer)
        workspace.hosts.removeAll(where: \.isCloudComputer)
        for (host, state) in workspace.cloudStates where state.access == .available {
            workspace.cloudStates[host] = CloudState(access: .unavailable(answer))
        }
        workspace.accountCloud?.computers = []
        workspace.accountCloud?.available = false
        workspace.sandbox.account = nil
    }

    /// The demo account's devices (Settings → Account → Devices): this phone,
    /// Studio, the Mac mini, a browser and the Cloud computer; `waiting` adds
    /// a computer asking to join.
    static func accountMembers(waiting: Bool) -> [AccountMember] {
        var members = [
            AccountMember(id: "phone-demo", name: "iPhone", kind: "phone", platform: "ios", isThisDevice: true, status: .approved),
            AccountMember(id: "studio", name: "Studio", kind: "computer", platform: "macos", status: .approved),
            AccountMember(id: "mini", name: "Mac mini", kind: "computer", platform: "macos", status: .approved),
            AccountMember(id: "browser-1", name: "Chrome on macOS", kind: "browser", platform: "web", status: .approved),
            AccountMember(id: "cloud-1", name: "billing-box", kind: "cloud", platform: "linux", status: .approved),
        ]
        if waiting {
            members.append(AccountMember(id: "mac-7f3a", name: "macbook-pro-14", kind: "computer", platform: "macos", status: .waiting))
        }
        return members
    }

    /// Sign the demo in: Studio is also one of the account's computers, a
    /// Mac mini is reached only through the account, and the phone reaches
    /// the running Cloud computer itself (MC2), unless `reachesCloud` is
    /// false: then it stays behind Studio, which relays it (MC1).
    static func signIn(_ workspace: Workspace, now: Date, reachesCloud: Bool = true) {
        if let studio = workspace.hosts.firstIndex(where: { $0.id == "studio" }) {
            workspace.hosts[studio].onAccount = true
        }
        let notes = Project(id: "notes", name: "notes", branches: ["main"], path: "/Users/dani/notes")
        let billing = Project(
            id: "billing", name: "billing", branches: ["main", "feat/invoices"], githubRepo: "acme/billing",
            path: "/home/halterio/repos/billing"
        )
        workspace.hosts.append(Host(
            id: "mini", name: "Mac mini", kind: .desktop, platform: "macOS",
            link: .connected(.relay, rttMilliseconds: 92),
            scopes: PhoneAccess.accountDefaults, accessSource: .accountDefault, projects: [notes],
            addresses: [], fingerprint: "", paired: false, onAccount: true
        ))
        let computers = cloudComputers()
        workspace.accountCloud = AccountCloud(
            available: true, loaded: true, computers: computers, limit: 4,
            machines: [CloudMachine(id: "default", vcpu: 4, memoryGb: 8), CloudMachine(id: "large", vcpu: 8, memoryGb: 16)]
        )
        guard reachesCloud else { return }
        workspace.hosts.append(Host(
            id: "cloud-1", name: computers.first?.name ?? "Cloud computer", kind: .cloud, platform: "Linux",
            link: .connected(.internet, rttMilliseconds: 64),
            scopes: [.observe, .drive, .review, .workspace], accessSource: .reported, projects: [billing],
            addresses: ["wss://m-6f1d2a90-28655.on.boat.dev"], fingerprint: "c1d0-88a2-4be7-93f5",
            paired: true, onAccount: false, cloudComputerID: computers.first?.id
        ))
        // Its sessions are the Cloud computer's own now, not Studio's relay.
        for index in workspace.threads.indices where workspace.threads[index].computerID == "cloud-1" {
            workspace.threads[index].hostID = "cloud-1"
            workspace.threads[index].computerID = nil
        }
    }

    static func fill(_ workspace: Workspace, now: Date) {
        let webApp = Project(
            id: "web-app", name: "web-app", branches: ["main", "fix/token-refresh", "feat/dark-mode"], path: "/Users/dani/code/web-app"
        )
        let tokens = Project(
            id: "design-tokens", name: "design-tokens", branches: ["main", "feat/ios-tokens"], path: "/Users/dani/code/design-tokens"
        )
        let api = Project(
            id: "api", name: "api", branches: ["main", "feat/rate-limit"], githubRepo: "acme/api", path: "/srv/code/api"
        )
        let docs = Project(id: "docs-site", name: "docs-site", branches: ["main"], path: "/Users/dani/code/docs-site")
        let halterio = Project(id: "halterio", name: "halterio", branches: ["main", "feat/ios-app"], path: "/Users/dani/code/halterio")

        workspace.hosts = [
            Host(
                id: "studio", name: "Studio", kind: .desktop, platform: "macOS",
                link: .connected(.tailnet, rttMilliseconds: 18),
                // Studio lets the phone add projects; Air doesn't.
                scopes: [.observe, .drive, .review, .workspace], projects: [webApp, halterio, docs],
                addresses: ["100.96.31.50:28655", "studio.tail1234.ts.net:28655"],
                fingerprint: "43e3-ee79-7d20-fc3d"
            ),
            Host(
                id: "air", name: "Air", kind: .laptop, platform: "macOS",
                link: .connected(.lan, rttMilliseconds: 6),
                scopes: [.observe, .drive, .review], projects: [tokens],
                addresses: ["192.168.1.24:28655"],
                fingerprint: "9b1c-04aa-e270-5d83"
            ),
            Host(
                id: "build-box", name: "build-box", kind: .server, platform: "Linux",
                link: .offline(lastSeen: now.addingTimeInterval(-2 * 3600)),
                scopes: [.observe, .drive], projects: [api],
                addresses: ["build-box.tail1234.ts.net:28655"],
                fingerprint: "77d0-3f12-a9c4-0e6b"
            ),
        ]

        // Cloud through a paired computer (MC1): Studio may use it, Air
        // hasn't been given the scope, build-box is offline.
        workspace.phoneName = "iPhone"
        workspace.cloudStates = [
            "studio": CloudState(access: .available, computers: cloudComputers()),
            "air": CloudState(access: .unavailable(.missingScope)),
        ]
        workspace.hosts[0].scopes.append(.cloud)

        let opus = DemoComposer.opus
        let codex = DemoComposer.codex
        let haiku = DemoComposer.haiku
        workspace.catalogs = Dictionary(workspace.hosts.map { ($0.id, DemoComposer.catalog) }, uniquingKeysWith: { $1 })

        workspace.threads = [
            ThreadSummary(
                id: "fix-auth", hostID: "studio", project: webApp, title: "Fix auth token refresh",
                branch: "fix/token-refresh", additions: 100, deletions: 8, model: opus, access: .acceptEdits,
                indicator: .awaitingInput, activity: nil, updatedAt: now.addingTimeInterval(-40),
                pending: PendingRequest(id: "req-1", harness: .claudeCode, kind: .permission(command: "pnpm add -D msw@2")),
                pullRequest: nil
            ),
            ThreadSummary(
                id: "ios-tokens", hostID: "air", project: tokens, title: "Sync color tokens to iOS",
                branch: "feat/ios-tokens", additions: 12, deletions: 0, model: codex, access: .acceptEdits,
                indicator: .errored, activity: nil, updatedAt: now.addingTimeInterval(-6 * 60)
            ),
            ThreadSummary(
                id: "dark-mode", hostID: "studio", project: webApp, title: "Add dark mode toggle",
                branch: "feat/dark-mode", additions: 23, deletions: 4, model: codex, access: .acceptEdits,
                indicator: .working, activity: "Editing src/theme/toggle.tsx…", updatedAt: now.addingTimeInterval(-4 * 60)
            ),
            ThreadSummary(
                id: "rate-limit", hostID: "build-box", project: api, title: "Rate limiter for /v2 endpoints",
                branch: "feat/rate-limit", additions: 210, deletions: 31, model: opus, access: .acceptEdits,
                indicator: .working, activity: "$ cargo test -p limiter", updatedAt: now.addingTimeInterval(-11 * 60),
                pullRequest: 219, pullRequestURL: Self.pr219
            ),
            ThreadSummary(
                id: "review-214", hostID: "studio", project: webApp, title: "Review PR #214",
                branch: "main", additions: 0, deletions: 0, model: opus, access: .readOnly,
                indicator: .idle, activity: nil, updatedAt: now.addingTimeInterval(-26 * 3600), pullRequest: 214,
                pullRequestURL: Self.pr214
            ),
            ThreadSummary(
                id: "ios-app", hostID: "studio", project: halterio, title: "Build the iOS app",
                branch: "feat/ios-app", additions: 0, deletions: 0, model: opus, access: .acceptEdits,
                indicator: .idle, activity: nil, updatedAt: now.addingTimeInterval(-7 * 60), pullRequest: 54,
                pullRequestURL: Self.pr54
            ),
            ThreadSummary(
                id: "docs-search", hostID: "studio", project: docs, title: "Search results page layout",
                branch: "main", additions: 0, deletions: 0, model: ModelChoice(harness: .pi, model: "Default", harnessID: "pi", modelID: "default"),
                access: .acceptEdits, indicator: .idle, activity: nil, updatedAt: now.addingTimeInterval(-3 * 86400),
                continuedTo: ContinuationLink(
                    chatId: "docs-search-air", deviceName: "Air", title: "Search results page layout (continued)",
                    atMs: Snooze.millis(now.addingTimeInterval(-2 * 86400)), dismissed: false
                )
            ),
            // The same work, continued on Air (DAN-130).
            ThreadSummary(
                id: "docs-search-air", hostID: "air", project: docs, title: "Search results page layout (continued)",
                branch: "halterio/still-lark", additions: 0, deletions: 0,
                model: ModelChoice(harness: .pi, model: "Default", harnessID: "pi", modelID: "default"),
                access: .acceptEdits, indicator: .idle, activity: nil, updatedAt: now.addingTimeInterval(-2 * 86400),
                continuedFrom: ContinuationLink(
                    chatId: "docs-search", deviceName: "Studio", title: "Search results page layout",
                    atMs: Snooze.millis(now.addingTimeInterval(-2 * 86400)), dismissed: false
                )
            ),
            // A lead agent and the side chats it started (O4): one asks the
            // person a question, which puts the lead in Needs you.
            ThreadSummary(
                id: "settings-split", hostID: "studio", project: webApp, title: "Split the settings screen",
                branch: "feat/settings-split", additions: 0, deletions: 0, model: opus, access: .acceptEdits,
                indicator: .working, activity: "Waiting on 2 side chats", updatedAt: now.addingTimeInterval(-2 * 60)
            ),
            ThreadSummary(
                id: "settings-tests", hostID: "studio", project: webApp, title: "Snapshot tests for settings",
                branch: "halterio/quiet-river", additions: 64, deletions: 0, model: haiku, access: .acceptEdits,
                indicator: .awaitingInput, activity: nil, updatedAt: now.addingTimeInterval(-90),
                pending: PendingRequest(
                    id: "req-2", harness: .claudeCode,
                    kind: .question(prompt: "Snapshots: Record on iPhone only, or iPhone and iPad?", options: ["iPhone only", "iPhone and iPad"]),
                    options: ["iPhone only", "iPhone and iPad"]
                ),
                parentID: "settings-split"
            ),
            ThreadSummary(
                id: "settings-rows", hostID: "studio", project: webApp, title: "Move toggles into rows",
                branch: "feat/settings-split", additions: 31, deletions: 12, model: codex, access: .acceptEdits,
                indicator: .working, activity: "Editing src/settings/rows.tsx…", updatedAt: now.addingTimeInterval(-50),
                parentID: "settings-split"
            ),
            ThreadSummary(
                id: "settings-docs", hostID: "studio", project: webApp, title: "Document the new sections",
                branch: "halterio/swift-lake", additions: 18, deletions: 2, model: haiku, access: .acceptEdits,
                indicator: .completed, activity: nil, updatedAt: now.addingTimeInterval(-5 * 60),
                parentID: "settings-split"
            ),
            // Sessions on Studio's Cloud computers (MC1): one running, one on
            // the computer that is asleep.
            ThreadSummary(
                id: "cloud-billing", hostID: "studio", project: api, title: "Migrate the billing webhooks",
                branch: "halterio/amber-fjord", additions: 74, deletions: 19, model: opus, access: .acceptEdits,
                indicator: .working, activity: "$ cargo test -p billing", updatedAt: now.addingTimeInterval(-3 * 60),
                computerID: "cloud-1", computerName: "Cloud computer", onCloudComputer: true
            ),
            ThreadSummary(
                id: "cloud-flaky", hostID: "studio", project: webApp, title: "Find the flaky checkout test",
                branch: "halterio/quiet-dune", additions: 6, deletions: 2, model: codex, access: .acceptEdits,
                indicator: .idle, activity: nil, updatedAt: now.addingTimeInterval(-5 * 3600),
                computerID: "cloud-2", computerName: "Cloud computer 2", onCloudComputer: true
            ),
        ]

        hive(workspace, now: now, models: (opus, codex, haiku), projects: (webApp, halterio, docs))

        // Snoozed until tomorrow morning: on the Snoozed shelf (T21).
        let calendar = Calendar.current
        if let tomorrow = calendar.date(byAdding: .day, value: 1, to: now),
           let morning = calendar.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) {
            workspace.snoozes = ["review-214": Snooze.millis(morning)]
        }

        workspace.pullRequests = [
            PullRequestListing(url: Self.pr54, hostID: "studio", number: 54, title: "iOS app, phase iOS-1: design and every screen on demo data", updatedAt: now.addingTimeInterval(-7 * 60)),
            PullRequestListing(url: Self.pr219, hostID: "build-box", number: 219, title: "Token-bucket rate limiter for /v2", updatedAt: now.addingTimeInterval(-11 * 60)),
            PullRequestListing(url: Self.pr214, hostID: "studio", number: 214, title: "useSession without re-renders on token refresh", updatedAt: now.addingTimeInterval(-26 * 3600)),
            PullRequestListing(url: Self.pr51, hostID: "studio", number: 51, title: "Harden Direct Link: connection caps, key check, audit events, tailnet default", updatedAt: now.addingTimeInterval(-3 * 3600)),
        ]
        // build-box is offline: the phone still has what it fetched before.
        if let cached = changeRequest(Self.pr219) {
            workspace.changeRequests[Self.pr219] = CachedChangeRequest(detail: cached, fetchedAt: now.addingTimeInterval(-2 * 3600))
        }

        workspace.transcripts["ios-app"] = [
            .user(id: "u1", text: "Open a PR for the iOS app."),
            .tools(id: "t1", lines: [
                ToolLine(id: "t1a", verb: .ran, subject: "gh pr create --base main --head feat/ios-app", detail: "https://github.com/zobeli-dev/halterio/pull/54"),
            ]),
            .assistant(id: "a1", text: "Opened #54: iOS app, phase iOS-1. No checks run for `apps/ios`, so it's mergeable as soon as you're happy with it."),
        ]
        workspace.transcripts["fix-auth"] = [
            .user(id: "u1", text: "Refresh tokens aren't rotated after a 401. Fix it and add a test that covers the retry."),
            .assistant(id: "a1", text: "The interceptor retries with the old token, so the second request fails too. I'll rotate it in `refreshSession()` and replay the queued requests."),
            .tools(id: "t1", lines: [
                ToolLine(id: "t1a", verb: .read, subject: "4 files", detail: "src/auth/refresh.ts, src/auth/store.ts, src/http/client.ts, src/auth/session.ts"),
                ToolLine(id: "t1b", verb: .searched, subject: "2 patterns", detail: "refreshToken, retry("),
                ToolLine(id: "t1c", verb: .edited, subject: "src/auth/refresh.ts", detail: nil, additions: 42, deletions: 6),
                ToolLine(id: "t1d", verb: .edited, subject: "src/auth/refresh.test.ts", detail: nil, additions: 58),
            ]),
            .assistant(id: "a2", text: "The test needs request mocking, so I'm adding `msw` as a dev dependency, then running the auth suite."),
        ]
        workspace.transcripts["ios-tokens"] = [
            .user(id: "u1", text: "Export the color tokens to an iOS asset catalog."),
            .tools(id: "t1", lines: [
                ToolLine(id: "t1a", verb: .edited, subject: "scripts/export-ios.ts", detail: nil, additions: 12),
                ToolLine(id: "t1b", verb: .ran, subject: "pnpm export:ios", detail: "Error: Cannot find module 'plist'", failed: true),
            ]),
            .assistant(id: "a1", text: "The export script needs the `plist` package, which isn't installed on Air. Should I add it, or write the JSON by hand?"),
        ]
        workspace.transcripts["dark-mode"] = [
            .user(id: "u1", text: "Add a dark mode toggle to the settings page. Persist it."),
            .tools(id: "t1", lines: [
                ToolLine(id: "t1a", verb: .read, subject: "6 files", detail: nil),
                ToolLine(id: "t1b", verb: .edited, subject: "src/theme/toggle.tsx", detail: nil, additions: 23, deletions: 4),
            ]),
            .assistant(id: "a1", text: "The toggle is in. Now wiring it to `localStorage` so the choice survives a reload."),
        ]
        workspace.transcripts["rate-limit"] = [
            .user(id: "u1", text: "Add a token-bucket rate limiter to every /v2 route, 100 requests a minute per key."),
            .assistant(id: "a1", text: "Running the limiter's tests now."),
        ]
        workspace.transcripts["review-214"] = [
            .user(id: "u1", text: "Review PR #214."),
            .assistant(id: "a1", text: "Looks good overall. Two notes: the new `useSession` hook re-renders on every token refresh, and the migration drops an index the reports page still uses."),
        ]
        workspace.transcripts["settings-split"] = [
            .user(id: "u1", text: "Split the settings screen into sections. Use side chats for the tests and the docs."),
            .assistant(id: "a1", text: "Started three side chats: snapshot tests (in its own worktree), the toggle rows, and the docs. I'll wait for their reports."),
        ]
        workspace.transcripts["settings-tests"] = [
            .user(id: "u1", text: "Write snapshot tests for every settings section."),
            .assistant(id: "a1", text: "Before I record anything: which devices should the snapshots cover?"),
        ]
        workspace.transcripts["settings-rows"] = [
            .user(id: "u1", text: "Move the toggles into list rows."),
        ]
        workspace.transcripts["settings-docs"] = [
            .user(id: "u1", text: "Document the new sections in docs/settings.md."),
            .assistant(id: "a1", text: "Done: one paragraph per section, with a screenshot placeholder each."),
        ]
        workspace.transcripts["cloud-billing"] = [
            .user(id: "u1", text: "Move the billing webhooks to the v2 handler and keep the old route answering for a week."),
            .tools(id: "t1", lines: [
                ToolLine(id: "t1a", verb: .read, subject: "5 files", detail: nil),
                ToolLine(id: "t1b", verb: .edited, subject: "src/billing/webhooks.rs", detail: nil, additions: 61, deletions: 19),
                ToolLine(id: "t1c", verb: .edited, subject: "src/routes/v1.rs", detail: nil, additions: 13),
            ]),
            .assistant(id: "a1", text: "The v2 handler takes every event now, and `/v1/billing/hook` forwards to it with a deprecation header. Running the billing tests."),
        ]
        workspace.transcripts["cloud-flaky"] = [
            .user(id: "u1", text: "The checkout test fails about one run in ten. Find out why."),
            .assistant(id: "a1", text: "It races the cart's debounce: the test clicks Pay before the total settles. I pinned the clock in the test; 200 runs in a row pass."),
        ]
        workspace.transcripts["docs-search"] = [
            .user(id: "u1", text: "Why does the search results page jump when results load?"),
            .assistant(id: "a1", text: "The skeleton rows are 48pt and real rows are 56pt. Matching the heights removes the jump."),
        ]
        workspace.transcripts["docs-search-air"] = (workspace.transcripts["docs-search"] ?? []) + [
            .user(id: "u2", text: "Check it on the small laptop screen too."),
            .assistant(id: "a2", text: "At 1280 points wide the rows are the same height, so nothing jumps there either."),
        ]

        workspace.diffs["fix-auth"] = [
            DiffFile(path: "src/auth/refresh.ts", additions: 42, deletions: 6, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -18,9 +18,14 @@ export async function request"),
                DiffLine(kind: .removed, number: 18, text: "-  const res = await fetch(url, init);"),
                DiffLine(kind: .added, number: 18, text: "+  const res = await fetch(url, withSession(init));"),
                DiffLine(kind: .context, number: 19, text: "   if (res.status === 401) {"),
                DiffLine(kind: .removed, number: 20, text: "-    return retry(init);"),
                DiffLine(kind: .added, number: 20, text: "+    const next = await refreshSession();"),
                DiffLine(kind: .added, number: 21, text: "+    store.rotate(next.refreshToken);"),
                DiffLine(kind: .added, number: 22, text: "+    return replayQueued(next.accessToken);"),
                DiffLine(kind: .context, number: 23, text: "   }"),
                DiffLine(kind: .context, number: 24, text: "   return res;"),
                DiffLine(kind: .hunk, number: nil, text: "@@ -61,3 +66,21 @@"),
                DiffLine(kind: .added, number: 66, text: "+function replayQueued(token: string) {"),
                DiffLine(kind: .added, number: 67, text: "+  const pending = queue.drain();"),
                DiffLine(kind: .added, number: 68, text: "+  return Promise.all(pending.map((r) => r.retry(token)));"),
                DiffLine(kind: .added, number: 69, text: "+}"),
            ]),
            DiffFile(path: "src/auth/refresh.test.ts", additions: 58, deletions: 0, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -0,0 +1,58 @@"),
                DiffLine(kind: .added, number: 1, text: "+import { describe, expect, it } from \"vitest\";"),
                DiffLine(kind: .added, number: 2, text: "+import { request } from \"./refresh\";"),
                DiffLine(kind: .added, number: 3, text: "+"),
                DiffLine(kind: .added, number: 4, text: "+describe(\"401 retry\", () => {"),
                DiffLine(kind: .added, number: 5, text: "+  it(\"rotates the refresh token once\", async () => {"),
            ], status: .added),
            DiffFile(path: "package.json", additions: 1, deletions: 0, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -31,6 +31,7 @@"),
                DiffLine(kind: .context, number: 31, text: "     \"vitest\": \"^3.2.0\","),
                DiffLine(kind: .added, number: 32, text: "+    \"msw\": \"^2.6.4\","),
            ]),
            DiffFile(path: "pnpm-lock.yaml", additions: 48, deletions: 2, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -1204,6 +1204,52 @@"),
                DiffLine(kind: .added, number: 1204, text: "+  msw@2.6.4:"),
            ]),
        ]
        workspace.diffs["dark-mode"] = [
            DiffFile(path: "src/theme/toggle.tsx", additions: 23, deletions: 4, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -1,8 +1,27 @@"),
                DiffLine(kind: .removed, number: 1, text: "-export function Toggle() { return null; }"),
                DiffLine(kind: .added, number: 1, text: "+export function Toggle() {"),
                DiffLine(kind: .added, number: 2, text: "+  const [dark, setDark] = useStoredState(\"theme\", false);"),
            ]),
        ]
        workspace.diffs["ios-tokens"] = [
            DiffFile(path: "scripts/export-ios.ts", additions: 12, deletions: 0, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -0,0 +1,12 @@"),
                DiffLine(kind: .added, number: 1, text: "+import plist from \"plist\";"),
            ], status: .added),
        ]
        workspace.diffs["rate-limit"] = [
            DiffFile(path: "src/limiter/bucket.rs", additions: 160, deletions: 0, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -0,0 +1,160 @@"),
                DiffLine(kind: .added, number: 1, text: "+pub struct TokenBucket {"),
            ], status: .added),
            DiffFile(path: "src/routes/v2.rs", additions: 50, deletions: 31, lines: [
                DiffLine(kind: .hunk, number: nil, text: "@@ -12,40 +12,59 @@"),
                DiffLine(kind: .added, number: 12, text: "+    .layer(RateLimit::per_key(100, Duration::from_secs(60)))"),
            ]),
        ]
    }
}
