import Foundation
import Observation

/// Everything the screens show, for every paired computer. A backend fills it:
/// `DemoBackend` today, the Direct Link client from iOS-2 on
/// (docs/design/mobile-app.md §6.3). Screens only read this and call its actions.
@MainActor
@Observable
final class Workspace {
    enum Decision: Sendable, Hashable {
        case allow
        case allowForThread
        case deny
        case answer(String)
    }

    var hosts: [Host] = []
    /// Whether the list still shows the last launch's sessions, of `hostID`
    /// or any computer, while it connects.
    func isUpdating(_ hostID: String?) -> Bool {
        let connecting = Set(hosts.filter { $0.link == .connecting && (hostID == nil || $0.id == hostID) }.map(\.id))
        return !connecting.isEmpty && threads.contains { $0.saved && connecting.contains($0.hostID) }
    }

    var threads: [ThreadSummary] = [] {
        didSet {
            families = SideChats.families(threads)
            refreshHive()
            onThreadsChange?(oldValue)
        }
    }
    /// Told the list before each change: notifications and the Live
    /// Activity follow it (`Notifier`).
    @ObservationIgnored var onThreadsChange: ((_ old: [ThreadSummary]) -> Void)?
    /// The Hive's bugs as the computers publish them
    /// (`WatchSidebarPreferences`), oldest first.
    var hive: [HiveMember] = [] {
        didSet { refreshHive() }
    }
    /// The Hive section: each bug whose session this phone knows, with its
    /// line and crew (`crates/mobile-link`'s `hiveRows`, as on the desktop).
    private(set) var hiveRows: [HiveBugRow] = []
    /// Bugs leave the Sessions list: they have one place, the Hive.
    private(set) var hiveIDs: Set<String> = []
    /// So do the other conversations of a bug with a row (H13).
    private(set) var hiveThreadIDs: Set<String> = []
    /// What a bug's Overview read from its home (`HiveFiles`), by session id.
    var hiveHomes: [String: HiveHome] = [:]
    var hiveHomeErrors: [String: String] = [:]
    /// What a bug's Overview read of its timers (H8), by bug.
    var hiveSchedules: [String: HiveScheduleState] = [:]
    /// Answers tapped under a bug's "Needs you" lines (H10), by bug, while
    /// the app runs.
    var hiveAnswers: [String: [HiveAnswer]] = [:]
    /// The last Hive action that failed for a bug (pause, resume, an
    /// answer, a timer), in the desktop's words.
    var hiveErrors: [String: String] = [:]
    /// Bugs whose Pause or Resume waits on their computer.
    var hivePausing: Set<String> = []
    /// Timer switches waiting on the computer, by automation id.
    var hiveTimerFlips: [String: Bool] = [:]
    /// Snoozed sessions (`snooze:<chatId>` rows, T1): until when, ms since
    /// the epoch. Every computer publishes the account's.
    var snoozes: [String: Int64] = [:] {
        didSet {
            guard snoozes != oldValue else { return }
            clock = .now
            scheduleSnoozeWake()
        }
    }
    /// When the snooze rules last looked. Moved when a snooze changes and
    /// when the soonest one ends, so a session comes back on its own without
    /// the list polling.
    private(set) var clock = Date.now
    @ObservationIgnored private var snoozeWake: Task<Void, Never>?
    /// Each thread's side chat family (O4): whether it is listed, what Needs
    /// you sees, its rollup and side chats.
    private(set) var families: [String: SideChatFamily] = [:]
    var transcripts: [String: [TranscriptEntry]] = [:] {
        // A tapped answer's message reaching the bug's transcript (H10).
        didSet { pruneHiveAnswers() }
    }
    var diffs: [String: [DiffFile]] = [:]
    /// Follow-ups queued while a turn runs, sent in order when it ends.
    var queued: [String: [String]] = [:]
    /// What each computer offers (`ListHarnesses`, `ListModels`), by host id:
    /// the model picker's agents and models.
    var catalogs: [String: HostCatalog] = [:]
    /// A composer's upload while it sends, 0…1, by thread id.
    var uploads: [String: Double] = [:]
    /// Files picked for a composer's next message, by thread id
    /// (`Workspace.newSessionDraft` on New session): kept while the app runs,
    /// and after a send that failed.
    var draftAttachments: [String: [ComposerAttachment]] = [:]
    static let newSessionDraft = "new-session"
    /// The "/" list per computer, agent and folder, while the app runs.
    var slashRows: [String: [SlashRow]] = [:]
    /// Attachment images read back from computers (`ReadAttachmentChunk`), by path.
    @ObservationIgnored var attachmentData: [String: Data] = [:]
    /// Pull requests linked to sessions; a pull request's page reads when it
    /// last changed from here.
    var pullRequests: [PullRequestListing] = []
    /// `GetChangeRequest` replies by URL, kept when a refresh fails so an
    /// offline computer still shows what was last seen.
    var changeRequests: [String: CachedChangeRequest] = [:]
    var changeRequestsLoading: Set<String> = []
    var changeRequestErrors: [String: String] = [:]
    /// Live: why a computer can't be reached right now, by host id.
    var hostErrors: [String: String] = [:]
    /// Each paired computer's Cloud (MC1), by host id.
    var cloudStates: [String: CloudState] = [:]
    /// A Start or Stop that failed, by Cloud computer id.
    var cloudErrors: [String: String] = [:]
    /// Whether a computer let this phone browse its folders, by host id:
    /// its last answer, which outranks the scopes kept from pairing (they
    /// can change on the computer since).
    var projectAccess: [String: Bool] = [:]
    /// Signed in to Halterio: the account's Cloud computers, straight from
    /// Halterio (MC2). nil when signed out.
    var accountCloud: AccountCloud? {
        // Signed out: the account's GitHub repositories went with it.
        didSet {
            guard accountCloud == nil else { return }
            githubRepos = .idle
            cloudUseEdits = CloudUseEdits()
        }
    }
    /// What was changed about how agents use Cloud and isn't answered yet.
    var cloudUseEdits = CloudUseEdits()
    /// Cloud sandboxes: each session's record, the account's list, and what
    /// the sandbox screens asked for (`CloudSandbox.swift`).
    var sandbox = SandboxStore()
    /// The signed-in account's GitHub repositories, for a Cloud session's
    /// project picker (`loadGithubRepos`).
    var githubRepos = GithubReposState.idle
    /// This phone's name as its computers list it (the missing-scope line).
    var phoneName = "this phone"
    /// Live: the Changes sheet's diff, fetched on demand (`GetCheckoutDiff`).
    var diffErrors: [String: String] = [:]
    /// Sessions whose diff is being fetched now.
    var diffsLoading: Set<String> = []
    /// The thread on screen; its finished turns are seen at once.
    private(set) var openThreadID: String?
    /// Rows held in the group they were opened in (sidebar spec §3.6).
    private(set) var heldGroups: [String: AttentionGroup] = [:]
    /// How many screens show each session: it closes with the last one.
    @ObservationIgnored private var openScreens: [String: Int] = [:]

    let isDemo: Bool
    @ObservationIgnored var backend: (any WorkspaceBackend)?

    init(isDemo: Bool) {
        self.isDemo = isDemo
    }

    // MARK: Reads

    func host(_ id: String) -> Host? { hosts.first { $0.id == id } }
    /// What a computer offers. The demo's computers all offer the same.
    func catalog(host id: String?) -> HostCatalog? {
        id.flatMap { catalogs[$0] } ?? (isDemo ? catalogs.values.first : nil)
    }
    func thread(_ id: String) -> ThreadSummary? { threads.first { $0.id == id } }
    func family(_ id: String) -> SideChatFamily? { families[id] }

    /// Whether `thread` is a row of the Sessions list: side chats aren't,
    /// and a bug is in the Hive instead.
    func isListed(_ thread: ThreadSummary) -> Bool {
        isTopLevel(thread) && !hiveIDs.contains(thread.id) && !hiveThreadIDs.contains(thread.id)
    }

    func isTopLevel(_ thread: ThreadSummary) -> Bool { families[thread.id]?.topLevel ?? true }

    /// What grouping sees: a parent blocked on a side chat needs you, and a
    /// bug whose crew or digest needs you does too (its face's status).
    func attention(_ thread: ThreadSummary) -> ChatIndicator {
        if hiveIDs.contains(thread.id), let row = hiveRow(thread.id) { return Hive.faceStatus(row.status) }
        return families[thread.id]?.attention ?? thread.indicator
    }

    var needsYouCount: Int {
        // A bug's other conversation counts in its bug (H13).
        threads.filter {
            !$0.archived && isTopLevel($0) && !hiveThreadIDs.contains($0.id) && !isSnoozed($0)
                && AttentionGroup.of(attention($0)) == .needsYou
        }.count
    }

    func sections(organization: Organization, hostFilter: String?, search: String) -> [ThreadSection] {
        let query = search.trimmingCharacters(in: .whitespaces).lowercased()
        let now = Snooze.millis(clock)
        let visible = threads.filter { thread in
            isListed(thread)
                && !isSnoozed(thread)
                && (hostFilter == nil || thread.hostID == hostFilter)
                && (query.isEmpty || thread.title.lowercased().contains(query) || thread.project.name.lowercased().contains(query))
        }.map { thread in
            // A woken session sorts as if it moved when it woke.
            var thread = thread
            let activity = snoozeActivityMs(activityMs: Snooze.millis(thread.updatedAt), untilMs: snoozes[thread.id], nowMs: now)
            if activity > Snooze.millis(thread.updatedAt) { thread.updatedAt = Snooze.date(millis: activity) }
            return thread
        }
        let attention = Dictionary(visible.map { ($0.id, attention($0)) }, uniquingKeysWith: { $1 })
        return ThreadSections.make(visible, organization: organization, hosts: hosts, held: heldGroups, attention: attention)
    }

    // MARK: Actions

    func open(_ threadID: String) {
        openScreens[threadID, default: 0] += 1
        if let previous = openThreadID, previous != threadID {
            heldGroups[previous] = nil
        }
        openThreadID = threadID
        backend?.opened(threadID: threadID, in: self)
        guard let index = index(of: threadID) else { return }
        heldGroups[threadID] = AttentionGroup.of(attention(threads[index]))
        if threads[index].indicator == .completed {
            threads[index].indicator = .idle
            backend?.markedSeen(threadID: threadID, in: self)
        }
    }

    func close(_ threadID: String) {
        // Another screen still shows it (a resize draws the new layout
        // before the old one goes).
        let left = (openScreens[threadID] ?? 1) - 1
        openScreens[threadID] = left > 0 ? left : nil
        guard left <= 0 else { return }
        if openThreadID == threadID { openThreadID = nil }
        backend?.closed(threadID: threadID, in: self)
    }

    func respond(to threadID: String, _ decision: Decision) {
        guard let index = index(of: threadID), threads[index].pending != nil else { return }
        threads[index].pending = nil
        threads[index].indicator = .working
        backend?.responded(threadID: threadID, decision: decision, in: self)
    }

    /// `respond`, waiting until the computer took the answer: a lock-screen
    /// Allow or Deny has to finish before iOS suspends the app again.
    /// Answer the session's pending request; with `requestID` (a
    /// notification's, MB-2), only when that is the one pending.
    func respondNow(to threadID: String, _ decision: Decision, requestID: String? = nil) async -> Bool {
        guard let index = index(of: threadID), let pending = threads[index].pending else { return false }
        if let requestID, pending.id != requestID { return false }
        threads[index].pending = nil
        threads[index].indicator = .working
        guard let backend else { return true }
        return await backend.respondNow(threadID: threadID, decision: decision, requestID: requestID, in: self)
    }

    /// Send a message. While a turn runs it is queued, unless `steer` asks the
    /// agent to take it now.
    func send(_ text: String, to threadID: String, steer: Bool = false) {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, let index = index(of: threadID) else { return }
        if threads[index].archived { restore(threadID) }
        if backend?.isLive == true {
            // The host echoes the message through the transcript watch.
            let busy = threads[index].indicator == .working
            if busy && !steer { queued[threadID, default: []].append(text) }
            if !busy { threads[index].indicator = .working }
            backend?.sent(text, threadID: threadID, steer: steer, in: self)
            return
        }
        if threads[index].indicator == .working && !steer {
            queued[threadID, default: []].append(text)
            return
        }
        append(.user(id: UUID().uuidString, text: text), to: threadID)
        threads[index].indicator = .working
        threads[index].updatedAt = .now
        backend?.sent(text, threadID: threadID, steer: steer, in: self)
    }

    /// Send a message with files: they are uploaded to the computer the
    /// session runs on first, then the message carries their paths. While a
    /// turn runs it is queued with them. Throws (keeping nothing sent) when
    /// an upload or the computer fails, so the composer keeps its draft.
    func send(_ text: String, attachments: [ComposerAttachment], to threadID: String) async throws {
        guard !attachments.isEmpty else { return send(text, to: threadID) }
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let backend, let index = index(of: threadID) else { return }
        let busy = threads[index].indicator == .working
        uploads[threadID] = 0
        defer { uploads[threadID] = nil }
        let paths = try await backend.sent(text, attachments: attachments, threadID: threadID, queue: busy, in: self)
        // The demo shows the message itself; a computer echoes it.
        guard backend.isLive, let index = self.index(of: threadID) else { return }
        if threads[index].archived { restore(threadID) }
        if busy {
            queued[threadID, default: []].append(Attachments.withAttachments(text, paths: paths))
        } else {
            threads[index].indicator = .working
        }
    }

    /// The "/" list for a composer: cached per computer, agent and folder;
    /// none when the computer is offline or the call fails.
    func loadSlashRows(hostID: String, harness: String, threadID: String?, spaceID: String?) async {
        let key = SlashCommands.cacheKey(hostID: hostID, harness: harness, place: threadID ?? spaceID)
        guard slashRows[key] == nil, let backend, host(hostID)?.link.isOnline == true else { return }
        if let rows = try? await backend.slashCommands(hostID: hostID, harness: harness, threadID: threadID, spaceID: spaceID, in: self) {
            slashRows[key] = rows
        }
    }

    func cachedSlashRows(hostID: String, harness: String, threadID: String?, spaceID: String?) -> [SlashRow]? {
        slashRows[SlashCommands.cacheKey(hostID: hostID, harness: harness, place: threadID ?? spaceID)]
    }

    /// An attached image's bytes, read from the session's computer once.
    func attachment(_ path: String, threadID: String) async throws -> Data {
        if let data = attachmentData[path] { return data }
        guard let backend else { throw WorkspaceError.notFound }
        let data = try await backend.readAttachment(path: path, threadID: threadID, in: self)
        attachmentData[path] = data
        return data
    }

    func unqueue(_ threadID: String, at offset: Int) {
        guard queued[threadID]?.indices.contains(offset) == true else { return }
        queued[threadID]?.remove(at: offset)
    }

    func stop(_ threadID: String) {
        guard let index = index(of: threadID), threads[index].indicator == .working else { return }
        backend?.stopped(threadID: threadID, in: self)
        threads[index].indicator = .idle
        threads[index].activity = nil
    }

    /// Stop all: interrupt every side chat of `parentID` that is working or
    /// waiting on an answer, the way each one's Stop button does.
    func stopSideChats(of parentID: String) {
        for id in families[parentID]?.stopAll ?? [] {
            guard let index = index(of: id) else { continue }
            backend?.stopped(threadID: id, in: self)
            threads[index].indicator = .idle
            threads[index].activity = nil
            threads[index].pending = nil
        }
    }

    func setModel(_ model: ModelChoice, for threadID: String) {
        guard let index = index(of: threadID) else { return }
        threads[index].model = model
        backend?.configured(threadID: threadID, model: model, access: threads[index].access, in: self)
    }

    func setAccess(_ access: AccessMode, for threadID: String) {
        guard let index = index(of: threadID) else { return }
        threads[index].access = access
        backend?.configured(threadID: threadID, model: threads[index].model, access: access, in: self)
    }

    func archive(_ threadID: String) {
        guard let index = index(of: threadID) else { return }
        threads[index].archived = true
        backend?.archived(threadID: threadID, archived: true, in: self)
    }

    /// Bring a settled session back into the list.
    func restore(_ threadID: String) {
        guard let index = index(of: threadID) else { return }
        threads[index].archived = false
        backend?.archived(threadID: threadID, archived: false, in: self)
    }

    /// Settled sessions (the desktop's archive shelf), most recent first.
    func settled(hostFilter: String?, search: String) -> [ThreadSummary] {
        let query = search.trimmingCharacters(in: .whitespaces).lowercased()
        return threads
            .filter { $0.archived && isListed($0) && (hostFilter == nil || $0.hostID == hostFilter) }
            .filter { query.isEmpty || $0.title.lowercased().contains(query) || $0.project.name.lowercased().contains(query) }
            .sorted { $0.updatedAt != $1.updatedAt ? $0.updatedAt > $1.updatedAt : $0.id < $1.id }
    }

    // MARK: Snooze

    /// Whether a snooze hides `thread` now. One that asks a question itself
    /// is back (its own status, as on the desktop: a side chat's question
    /// doesn't wake its parent).
    func isSnoozed(_ thread: ThreadSummary) -> Bool {
        guard let until = snoozes[thread.id] else { return false }
        return snoozeHides(untilMs: until, status: SideChats.status(thread.indicator), nowMs: Snooze.millis(clock))
    }

    /// Whether the phone offers Snooze for `thread`. Not for a session that
    /// runs on a device the phone reaches through a paired computer (a WSL
    /// distro, a Cloud computer a desktop relays): the write would land in
    /// that device's registry, but the phone reads snoozes from the relaying
    /// computer, so the snooze would undo itself on its next preferences item.
    func canSnooze(_ thread: ThreadSummary) -> Bool {
        !thread.archived && thread.computerID == nil
    }

    /// Hide a session until `until`, or wake it now with nil.
    func snooze(_ threadID: String, until: Date?) {
        guard let index = index(of: threadID) else { return }
        if until != nil, !canSnooze(threads[index]) { return }
        clock = .now
        snoozes[threadID] = until.map(Snooze.millis)
        backend?.snoozed(threadID: threadID, untilMs: until.map(Snooze.millis), in: self)
    }

    func wake(_ threadID: String) { snooze(threadID, until: nil) }

    /// The Snoozed shelf under the computer filter and the search, soonest
    /// first (`snoozedShelf`). Settled sessions stay on the Settled shelf.
    func snoozed(hostFilter: String?, search: String) -> [SnoozedThread] {
        guard !snoozes.isEmpty else { return [] }
        let query = search.trimmingCharacters(in: .whitespaces).lowercased()
        let candidates = threads.filter { thread in
            snoozes[thread.id] != nil && isListed(thread)
                && (hostFilter == nil || thread.hostID == hostFilter)
                && (query.isEmpty || thread.title.lowercased().contains(query) || thread.project.name.lowercased().contains(query))
        }
        let nodes = candidates.map { thread in
            ChatNode(
                id: thread.id, parentChatId: thread.parentID, archived: thread.archived,
                status: SideChats.status(thread.indicator), branch: thread.branch,
                activityMs: Snooze.millis(thread.updatedAt)
            )
        }
        let rows = snoozedShelf(
            snoozes: candidates.compactMap { thread in snoozes[thread.id].map { SessionSnooze(sessionId: thread.id, untilMs: $0) } },
            chats: nodes,
            nowMs: Snooze.millis(clock)
        )
        return rows.compactMap { row in
            thread(row.sessionId).map { SnoozedThread(thread: $0, until: Snooze.date(millis: row.untilMs)) }
        }
    }

    /// Look again when the soonest snooze ends (a timer, not a poll).
    private func scheduleSnoozeWake() {
        snoozeWake?.cancel()
        let list = snoozes.map { SessionSnooze(sessionId: $0.key, untilMs: $0.value) }
        guard let next = nextSnoozeWakeMs(snoozes: list, nowMs: Snooze.millis(.now)) else {
            snoozeWake = nil
            return
        }
        let wait = max(0, Snooze.date(millis: next).timeIntervalSinceNow) + 0.05
        snoozeWake = Task { [weak self] in
            try? await Task.sleep(for: .seconds(wait))
            guard !Task.isCancelled, let self else { return }
            self.clock = .now
            self.scheduleSnoozeWake()
        }
    }

    func markSeen(_ threadID: String) {
        guard let index = index(of: threadID), threads[index].indicator == .completed else { return }
        threads[index].indicator = .idle
        backend?.markedSeen(threadID: threadID, in: self)
    }

    /// Live: `GetCheckoutDiff` for the Changes sheet.
    func loadDiff(_ threadID: String) async {
        guard let backend, backend.isLive else { return }
        diffsLoading.insert(threadID)
        defer { diffsLoading.remove(threadID) }
        do {
            diffs[threadID] = try await backend.checkoutDiff(threadID: threadID, in: self)
            diffErrors[threadID] = nil
        } catch {
            diffErrors[threadID] = "Couldn’t load the changes. \(error.localizedDescription)"
        }
    }

    /// What the Changes sheet shows when it has no files to list: still
    /// loading, then why it couldn't load, then that there are none.
    enum ChangesState: Equatable {
        case files, loading, failed(String), empty
    }

    func changesState(_ threadID: String) -> ChangesState {
        if !(diffs[threadID] ?? []).isEmpty { return .files }
        if diffsLoading.contains(threadID), diffs[threadID] == nil { return .loading }
        if let error = diffErrors[threadID] { return .failed(error) }
        return .empty
    }

    @discardableResult
    func createThread(
        hostID: String,
        project: Project?,
        branch: String,
        newWorktree: Bool,
        model: ModelChoice,
        access: AccessMode,
        prompt: String,
        attachments: [ComposerAttachment] = []
    ) -> String {
        if let backend, backend.isLive {
            return backend.createThread(
                hostID: hostID, project: project, branch: branch, newWorktree: newWorktree,
                model: model, access: access, prompt: prompt, attachments: attachments, in: self
            )
        }
        let id = UUID().uuidString
        let title = Self.title(for: prompt)
        threads.append(ThreadSummary(
            id: id,
            hostID: hostID,
            project: project ?? .none,
            title: title,
            branch: project == nil ? nil : newWorktree ? "halterio/\(Self.slug(title))" : branch,
            additions: 0,
            deletions: 0,
            model: model,
            access: access,
            indicator: .idle,
            activity: nil,
            updatedAt: .now,
            // A WSL distro's project: the session runs on the distro (W7c).
            computerID: project?.computerID,
            computerName: Self.distroPlace(project, hostName: host(hostID)?.name)
        ))
        transcripts[id] = []
        if attachments.isEmpty {
            send(prompt, to: id)
        } else {
            Task { try? await send(prompt, attachments: attachments, to: id) }
        }
        return id
    }

    // MARK: The Hive

    func bug(_ threadID: String) -> HiveMember? { hive.first { $0.sessionId == threadID } }
    func hiveRow(_ threadID: String) -> HiveBugRow? { hiveRows.first { $0.id == threadID } }

    /// The Hive section under the computer filter and the search.
    func hiveSection(hostFilter: String?, search: String) -> [HiveBugRow] {
        let query = search.trimmingCharacters(in: .whitespaces).lowercased()
        return hiveRows.filter { row in
            guard let thread = thread(row.id) else { return false }
            return (hostFilter == nil || thread.hostID == hostFilter)
                && (query.isEmpty || row.name.lowercased().contains(query) || thread.project.name.lowercased().contains(query))
        }
    }

    /// What a bug's session shows while there is nothing in it to read.
    func hiveGreeting(_ threadID: String) -> HiveGreeting? {
        guard let thread = thread(threadID), thread.parentID == nil, bug(threadID) != nil else { return nil }
        return Hive.greeting(entries: transcripts[threadID] ?? [], preview: thread.preview, indicator: thread.indicator)
    }

    /// Read a bug's home again (`HiveFiles {chatId}`), for its Overview.
    func loadHiveHome(_ threadID: String) async {
        guard let backend else { return }
        do {
            hiveHomes[threadID] = try await backend.hiveHome(threadID: threadID, in: self)
            hiveHomeErrors[threadID] = nil
        } catch {
            hiveHomeErrors[threadID] = "Couldn’t read the bug’s home. \(error.localizedDescription)"
        }
    }

    /// One file of a bug's home, whole (`HiveFiles {chatId, file}`).
    func hiveFile(_ threadID: String, name: String) async throws -> HiveFileContent {
        guard let backend else { throw WorkspaceError.notFound }
        return try await backend.hiveFile(threadID: threadID, name: name, in: self)
    }

    private func refreshHive() {
        hiveRows = Hive.rows(bugs: hive, threads: threads)
        hiveIDs = Set(hiveRows.map(\.id))
        hiveThreadIDs = Set(hiveRows.flatMap(\.threadIds))
        pruneHiveAnswers()
    }

    /// What a tapped answer is kept for (H10), the desktop's rule
    /// (mobile-link's `hivePruneAnswers`): while its line is listed and the
    /// lead hasn't had its turn with it. The bug's transcript counts only
    /// while it is the open session, as on the desktop.
    func pruneHiveAnswers() {
        guard !hiveAnswers.isEmpty else { return }
        for (bug, answers) in hiveAnswers {
            let transcript = openThreadID == bug ? transcripts[bug].map { $0.map(\.id) } : nil
            let kept = hivePruneAnswers(
                answers: answers,
                lines: hiveRow(bug)?.needs.map(\.text) ?? [],
                needsAtMs: self.bug(bug)?.needsAtMs,
                working: thread(bug)?.indicator == .working,
                transcriptIds: transcript
            )
            if kept != answers { hiveAnswers[bug] = kept.isEmpty ? nil : kept }
        }
    }

    // MARK: Pull requests

    func thread(forPullRequest url: String) -> ThreadSummary? {
        threads.filter { $0.pullRequestURL == url && !$0.archived }.max { $0.updatedAt < $1.updatedAt }
    }

    func listing(_ url: String) -> PullRequestListing? {
        pullRequests.first { $0.url == url }
    }

    /// Fetch through the computer that owns the checkout (`GetChangeRequest`).
    func loadChangeRequest(_ url: String, hostID: String, refresh: Bool = false) async {
        guard let backend, !changeRequestsLoading.contains(url) else { return }
        changeRequestsLoading.insert(url)
        defer { changeRequestsLoading.remove(url) }
        do {
            let detail = try await backend.changeRequest(url: url, hostID: hostID, refresh: refresh, in: self)
            changeRequests[url] = CachedChangeRequest(detail: detail, fetchedAt: .now)
            changeRequestErrors[url] = nil
        } catch {
            changeRequestErrors[url] = error.localizedDescription
        }
    }

    /// `PostChangeRequestComment` (review scope).
    func postComment(_ body: String, on url: String, hostID: String) async throws {
        let body = body.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !body.isEmpty, let backend else { return }
        let comment = try await backend.postComment(url: url, body: body, hostID: hostID, in: self)
        changeRequests[url]?.detail.comments.append(comment)
    }

    func forget(_ hostID: String) {
        hosts.removeAll { $0.id == hostID }
        threads.removeAll { $0.hostID == hostID }
        cloudStates[hostID] = nil
    }

    // MARK: Agent sign-in

    func agentAccounts(hostID: String) async throws -> [AgentAccountRow] {
        guard let backend else { return [] }
        return try await backend.agentAccounts(hostID: hostID, in: self)
    }

    func startAgentLogin(hostID: String, harness: Harness) async throws -> AgentLogin {
        guard let backend else { throw WorkspaceError.notFound }
        return try await backend.startAgentLogin(hostID: hostID, harness: harness, in: self)
    }

    func completeAgentLogin(hostID: String, loginID: String, code: String) async throws {
        try await backend?.completeAgentLogin(hostID: hostID, loginID: loginID, code: code, in: self)
    }

    func agentLoginFinished(hostID: String, loginID: String) async throws -> Bool {
        guard let backend else { return false }
        return try await backend.agentLoginFinished(hostID: hostID, loginID: loginID, in: self)
    }

    func cancelAgentLogin(hostID: String, loginID: String) async {
        await backend?.cancelAgentLogin(hostID: hostID, loginID: loginID, in: self)
    }

    // MARK: Backend helpers

    func index(of threadID: String) -> Int? {
        threads.firstIndex { $0.id == threadID }
    }

    func append(_ entry: TranscriptEntry, to threadID: String) {
        transcripts[threadID, default: []].append(entry)
    }

    /// Replace the last assistant entry's text (streaming), or add one.
    func setStreamingText(_ text: String, entryID: String, in threadID: String) {
        var entries = transcripts[threadID, default: []]
        if let at = entries.lastIndex(where: { $0.id == entryID }) {
            entries[at] = .assistant(id: entryID, text: text)
        } else {
            entries.append(.assistant(id: entryID, text: text))
        }
        transcripts[threadID] = entries
    }

    /// A turn ended: seen if open, unseen otherwise; then the queue drains.
    func finishTurn(_ threadID: String) {
        guard let index = index(of: threadID) else { return }
        threads[index].activity = nil
        threads[index].updatedAt = .now
        threads[index].indicator = openThreadID == threadID ? .idle : .completed
        if var queue = queued[threadID], !queue.isEmpty {
            let next = queue.removeFirst()
            queued[threadID] = queue
            send(next, to: threadID)
        }
    }

    static func title(for prompt: String) -> String {
        let line = prompt.split(whereSeparator: \.isNewline).first.map(String.init) ?? prompt
        return line.count > 60 ? String(line.prefix(57)) + "…" : line
    }

    /// Where a session in a WSL distro's project runs, as its row says it:
    /// "Ubuntu (WSL) on Gaming PC". nil for the computer's own projects.
    static func distroPlace(_ project: Project?, hostName: String?) -> String? {
        guard let project, project.computerID != nil else { return nil }
        return relayedDeviceName(deviceName: project.computerName ?? "", hostName: hostName ?? "")
    }

    static func slug(_ title: String) -> String {
        let words = title.lowercased().split { !$0.isLetter && !$0.isNumber }.prefix(4)
        return words.joined(separator: "-")
    }
}

/// Where actions go. The Direct Link backend turns them into RPCs
/// (`QueueCommand`, `Mutate`) and feeds watch streams back into the store.
@MainActor
protocol WorkspaceBackend: AnyObject {
    func sent(_ text: String, threadID: String, steer: Bool, in workspace: Workspace)
    /// Upload `attachments` to the session's computer, then run (or, with
    /// `queue`, queue) the message with their paths. Throws before anything
    /// is sent when an upload fails.
    /// The paths the files landed at.
    func sent(_ text: String, attachments: [ComposerAttachment], threadID: String, queue: Bool, in workspace: Workspace) async throws -> [String]
    /// `ReadAttachmentChunk` until done, on the session's computer.
    func readAttachment(path: String, threadID: String, in workspace: Workspace) async throws -> Data
    /// `ListCommands` and `ListSkills` for a session (`threadID`) or a
    /// project (`spaceID`) on New session.
    func slashCommands(hostID: String, harness: String, threadID: String?, spaceID: String?, in workspace: Workspace) async throws -> [SlashRow]
    func responded(threadID: String, decision: Workspace.Decision, in workspace: Workspace)
    /// The same answer, returning once the computer took it (or didn't).
    func respondNow(threadID: String, decision: Workspace.Decision, requestID: String?, in workspace: Workspace) async -> Bool
    func stopped(threadID: String, in workspace: Workspace)
    func changeRequest(url: String, hostID: String, refresh: Bool, in workspace: Workspace) async throws -> ChangeRequestDetail
    func postComment(url: String, body: String, hostID: String, in workspace: Workspace) async throws -> ChangeRequestComment

    /// Live backends talk to real hosts: the store doesn't echo locally.
    var isLive: Bool { get }
    func opened(threadID: String, in workspace: Workspace)
    func closed(threadID: String, in workspace: Workspace)
    func markedSeen(threadID: String, in workspace: Workspace)
    func archived(threadID: String, archived: Bool, in workspace: Workspace)
    /// `Mutate {op: setChatSnooze}`: until when, ms since the epoch; nil wakes it.
    func snoozed(threadID: String, untilMs: Int64?, in workspace: Workspace)
    func configured(threadID: String, model: ModelChoice, access: AccessMode, in workspace: Workspace)
    func checkoutDiff(threadID: String, in workspace: Workspace) async throws -> [DiffFile]
    // swiftlint:disable:next function_parameter_count
    func createThread(
        hostID: String, project: Project?, branch: String, newWorktree: Bool,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String

    // Cloud through a paired computer (MC1).
    func refreshCloud(hostID: String, in workspace: Workspace) async
    func cloudComputer(_ action: CloudAction, computerID: String, hostID: String, in workspace: Workspace) async throws
    // swiftlint:disable:next function_parameter_count
    func createCloudThread(
        hostID: String, project: Project?, branch: String, computerID: String?,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String

    // A GitHub repository no project covers, cloned on a Cloud computer.
    func githubRepos(in workspace: Workspace) async throws -> GithubRepoListing
    // swiftlint:disable:next function_parameter_count
    func createRepoThread(
        hostID: String, repo: GithubRepo, computerID: String?,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String

    // Adding a project: the computer's folders (`computerID`: a WSL distro
    // it relays, nil for itself), a folder made a project, a clone.
    func folders(hostID: String, computerID: String?, path: String?, in workspace: Workspace) async throws -> FolderListing
    func drives(hostID: String, computerID: String?, in workspace: Workspace) async throws -> [RemoteDrive]
    /// The new project's id.
    func addProject(hostID: String, computerID: String?, path: String, isRepo: Bool, in workspace: Workspace) async throws -> String
    func cloneProject(hostID: String, computerID: String?, url: String, parent: String?, in workspace: Workspace) async throws -> String

    // The signed-in account's Cloud computers, through Halterio (MC2).
    func refreshAccount(in workspace: Workspace) async
    func accountCloudComputer(_ action: CloudAction, computerID: String, in workspace: Workspace) async throws
    func addCloudComputer(machine: String?, in workspace: Workspace) async throws
    /// Change one thing about how agents use Cloud; `was` is what Halterio
    /// last said of it.
    func setCloudUse(_ was: CloudAgentUse, _ setting: CloudUseSetting, _ value: UInt32?, in workspace: Workspace) async throws -> CloudAgentUse

    // The cloud providers those are made at.
    func connectCloudProvider(_ provider: String, key: String, in workspace: Workspace) async throws -> AccountProviders
    func startCloudProviderSignIn(_ provider: String, in workspace: Workspace) async throws -> CloudProviderSignIn
    func cloudProviderSignInStep(_ signIn: CloudProviderSignIn, in workspace: Workspace) async -> CloudProviderSignInStep
    func setCloudMachinePlace(_ what: CloudMachineUse, connectionID: String, in workspace: Workspace) async throws -> AccountProviders
    func disconnectCloudProvider(_ connection: CloudConnection, forget: Bool, in workspace: Workspace) async throws -> CloudDisconnect

    // An agent's sign-in on a computer (the Cloud computer's Agents group).
    func agentAccounts(hostID: String, in workspace: Workspace) async throws -> [AgentAccountRow]
    func startAgentLogin(hostID: String, harness: Harness, in workspace: Workspace) async throws -> AgentLogin
    /// Finish with the code the sign-in page showed.
    func completeAgentLogin(hostID: String, loginID: String, code: String, in workspace: Workspace) async throws
    /// Whether a device-code sign-in landed: true when done, false while it
    /// waits; throws when it failed.
    func agentLoginFinished(hostID: String, loginID: String, in workspace: Workspace) async throws -> Bool
    func cancelAgentLogin(hostID: String, loginID: String, in workspace: Workspace) async

    // A bug's home on its computer (the Hive's Overview).
    func hiveHome(threadID: String, in workspace: Workspace) async throws -> HiveHome
    func hiveFile(threadID: String, name: String, in workspace: Workspace) async throws -> HiveFileContent
    /// `Mutate setHivePaused` (H11).
    func hivePaused(threadID: String, paused: Bool, in workspace: Workspace) async throws
    /// `QueueMessage {holdForTurnEnd: true}`: an answer tapped in the Overview (H10).
    /// Its reply's JSON (`{"id": <queue row>}`).
    func hiveAnswered(_ text: String, threadID: String, in workspace: Workspace) async throws -> String
    /// `ListAutomations` on the bug's computer (H8): the snapshot's JSON.
    func hiveTimers(threadID: String, in workspace: Workspace) async throws -> String
    /// `SetAutomationEnabled` on the bug's computer.
    func hiveTimer(_ automationID: String, enabled: Bool, threadID: String, in workspace: Workspace) async throws
}

/// The demo keeps everything in the store.
extension WorkspaceBackend {
    var isLive: Bool { false }
    func respondNow(threadID: String, decision: Workspace.Decision, requestID: String?, in workspace: Workspace) async -> Bool {
        responded(threadID: threadID, decision: decision, in: workspace)
        return true
    }
    func opened(threadID: String, in workspace: Workspace) {}
    func closed(threadID: String, in workspace: Workspace) {}
    func markedSeen(threadID: String, in workspace: Workspace) {}
    func archived(threadID: String, archived: Bool, in workspace: Workspace) {}
    func snoozed(threadID: String, untilMs: Int64?, in workspace: Workspace) {}
    func configured(threadID: String, model: ModelChoice, access: AccessMode, in workspace: Workspace) {}
    func checkoutDiff(threadID: String, in workspace: Workspace) async throws -> [DiffFile] { workspace.diffs[threadID] ?? [] }
    func createThread(
        hostID: String, project: Project?, branch: String, newWorktree: Bool,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String { "" }
    func refreshAccount(in workspace: Workspace) async {}
    func cancelAgentLogin(hostID: String, loginID: String, in workspace: Workspace) async {}
}

struct PullRequestListing: Identifiable, Hashable, Sendable {
    var url: String
    var hostID: String
    var number: Int
    var title: String
    var updatedAt: Date
    var id: String { url }
}

struct CachedChangeRequest: Hashable, Sendable {
    var detail: ChangeRequestDetail
    var fetchedAt: Date
}

enum WorkspaceError: LocalizedError {
    case offline(String)
    case notFound

    var errorDescription: String? {
        switch self {
        case let .offline(host): "\(host) is offline. Pull request details come through it."
        case .notFound: "The computer couldn’t load this pull request."
        }
    }
}
