import Foundation
import UIKit

/// The real thing: every computer the phone can reach (`crates/mobile-link`).
/// Paired computers over Direct Link, and, signed in to Halterio, the
/// account's computers over the account relay and its Cloud computers
/// (`LiveBackend+Account.swift`). Watch streams fill the `Workspace`; its
/// actions become RPCs, the same ones the desktop sends (`QueueCommand`,
/// `QueueMessage`, `Mutate`, …).
@MainActor
final class LiveBackend: WorkspaceBackend {
    let store: PairedHostStore
    /// What the last launch knew, shown until the computers answer.
    let saved: SavedSessions?
    var connections: [String: HostConnection] = [:]
    weak var workspace: Workspace?
    private var rebuildScheduled = false
    private var network: NetworkWatch?

    // The Halterio account, when signed in (`LiveBackend+Account.swift`).
    var account: Account?
    /// The account's computers as the registry room last listed them.
    var accountDevices: [AccountDevice] = []
    /// Whether the account said, or failed to say, which computers it has:
    /// until then `accountDevices` are the last launch's.
    var accountAsked = true
    var accountCloud: AccountCloud?
    var accountPoll: Task<Void, Never>?
    /// Cloud computers this phone is pairing with now, and when it last tried.
    var cloudPairing: Set<String> = []
    var cloudPairAttempts: [String: Date] = [:]

    var isLive: Bool { true }

    init(store: PairedHostStore, saved: SavedSessions? = nil) {
        self.store = store
        self.saved = saved
    }

    static func makeWorkspace() -> (Workspace, LiveBackend) {
        makeWorkspace(store: PairedHostStore(directory: PairedHostStore.appSupportDirectory()), saved: SavedSessions.onThisPhone())
    }

    /// A separate pairing store must never inherit the app's saved sessions.
    static func makeWorkspace(store: PairedHostStore, saved: SavedSessions? = nil) -> (Workspace, LiveBackend) {
        let workspace = Workspace(isDemo: false)
        let backend = LiveBackend(store: store, saved: saved)
        workspace.backend = backend
        backend.workspace = workspace
        backend.start()
        backend.network = NetworkWatch { [weak backend] in backend?.networkDidChange() }
        return (workspace, backend)
    }

    /// One connection per computer: every paired one, and every computer of
    /// the account. A computer that is both keeps one connection, which
    /// tries Direct Link first and the account relay after.
    func start() {
        let devices = Dictionary(accountDevices.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        let paired = Dictionary(store.hosts.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        for id in connections.keys where paired[id] == nil && devices[id] == nil {
            connections[id]?.stop()
            connections[id] = nil
            saved?.forget(id: id)
        }
        for id in orderedHostIDs {
            // A new or forgotten pairing starts over; the account's row only
            // says whether the relay is worth dialing.
            if let connection = connections[id], connection.paired?.hostKey == paired[id]?.hostKey {
                connection.update(paired: paired[id], device: devices[id])
            } else {
                if let old = connections[id] {
                    old.stop()
                    // Another machine under the same id.
                    if let was = old.paired?.hostKey, let now = paired[id]?.hostKey, was != now { saved?.forget(id: id) }
                }
                let connection = HostConnection(id: id, paired: paired[id], device: devices[id], backend: self)
                connections[id] = connection
                if let last = saved?.computer(id: id) { connection.restore(last) }
                connection.start()
            }
        }
        scheduleRebuild()
    }

    /// Paired computers in the order they were paired, then the account's
    /// (online first, as the registry lists them).
    private var orderedHostIDs: [String] {
        var ids = store.hosts.map(\.id)
        for device in accountDevices where !ids.contains(device.id) { ids.append(device.id) }
        return ids
    }

    /// Foregrounding retries at once instead of waiting out the backoff, and
    /// has every open link prove that it survived (`mobile-link`'s `wake`).
    func reconnectNow() {
        appReturned()
        for connection in connections.values { connection.reconnectNow() }
    }

    /// Wi-Fi to cellular, another Wi-Fi, a VPN: what was dialed before may
    /// lead nowhere now, and what didn't answer before may.
    private func networkDidChange() {
        networkChanged()
        for connection in connections.values { connection.reconnectNow() }
        guard UIApplication.shared.applicationState != .background else { return }
        Task { await refreshAccount() }
    }

    // MARK: Pairing

    static var deviceInfo: PairingDevice {
        PairingDevice(
            name: UIDevice.current.name,
            platform: "ios",
            appVersion: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0"
        )
    }

    func pair(offer uri: String) async throws -> PairedHost {
        // MB-1: refuse before asking the computer, from what the link says it is…
        if let offer = try? parseOffer(uri: uri) { try await refuseShadowing(hostID: offer.deviceId, hostKey: offer.hostKey) }
        let record = try await pairWithOffer(uri: uri, privateKey: try LinkIdentity.privateKey(), device: Self.deviceInfo)
        // …and again from what it said in the handshake.
        return try await add(record)
    }

    func pair(code: String, address: String) async throws -> PairedHost {
        let record = try await pairWithCode(code: code, address: address, privateKey: try LinkIdentity.privateKey(), device: Self.deviceInfo)
        return try await add(record)
    }

    /// MB-1 (the desktop's D-02): a computer may not take an id this phone
    /// already knows with another key, paired here or listed in the account.
    /// Otherwise a rogue host that names itself after "Work MacBook" would
    /// replace that pairing and get everything meant for it.
    func refuseShadowing(hostID: String, hostKey: Data) async throws {
        var listed: Data?
        if let account {
            // Signed in: the directory must be read, or the phone can't tell (F1-14).
            guard let read = await Self.listedKey(account, hostID), case .success(let key) = read else {
                throw LiveError(pairingDirectoryUnreadable())
            }
            listed = key
        }
        let paired = store.hosts.map { KnownHostKey(hostId: $0.id, hostKey: $0.hostKey) }
        if let conflict = pairingConflict(hostId: hostID, hostKey: hostKey, paired: paired, listedKey: listed) {
            throw LiveError(conflict)
        }
    }

    /// The key the account lists for `id`: `nil` when the read took over 5 s.
    nonisolated static func listedKey(_ account: Account, _ id: String) async -> Result<Data?, Error>? {
        await withTaskGroup(of: Result<Data?, Error>?.self) { group in
            group.addTask {
                do { return .success(try await account.listedKey(deviceId: id)) } catch { return .failure(error) }
            }
            group.addTask { try? await Task.sleep(for: .seconds(5)); return nil }
            let first = await group.next() ?? nil
            group.cancelAll()
            return first
        }
    }

    private func add(_ record: PairedHostRecord) async throws -> PairedHost {
        try await refuseShadowing(hostID: record.hostId, hostKey: record.hostKey)
        let host = PairedHost(
            id: record.hostId, name: record.name, hostKey: record.hostKey, fingerprint: record.fingerprint,
            addresses: record.addresses, scopes: record.scopes, pairedAt: .now
        )
        store.upsert(host)
        connections[host.id]?.stop()
        connections[host.id] = nil
        start()
        return host
    }

    /// Delete the pairing. A computer of the account stays listed, now
    /// reached through the account.
    func forget(_ hostID: String) {
        store.remove(hostID)
        start()
    }

    // MARK: Store sync

    /// Coalesce stream bursts into one store update per run-loop turn.
    func scheduleRebuild() {
        guard !rebuildScheduled else { return }
        rebuildScheduled = true
        Task { @MainActor in
            self.rebuildScheduled = false
            self.rebuild()
        }
    }

    /// Every assignment below is guarded: `Workspace` is `@Observable`, so
    /// an equal value still redraws its readers, and `threads` and
    /// `transcripts` run work on each set (side chat families, the Hive,
    /// notifications). A stream frame changes one chat; only its rows are
    /// mapped again (`HostConnection.mappedTranscript`).
    func rebuild() {
        guard let workspace else { return }
        // A thread opened before its host's chats arrived (launch, deep link).
        if let open = workspace.openThreadID, let connection = connection(forThread: open), !connection.isWatchingTranscript(open) {
            connection.watchTranscript(open, reason: .open)
        }
        let ordered = orderedHostIDs.compactMap { connections[$0] }
        let hosts = ordered.map(\.host)
        if hosts != workspace.hosts { workspace.hosts = hosts }
        // A session on a Cloud computer can come twice: from the Cloud
        // computer itself and from a computer that relays it. Its own wins.
        var threads: [ThreadSummary] = []
        var at: [String: Int] = [:]
        for thread in ordered.flatMap(\.threads) {
            if let index = at[thread.id] {
                if threads[index].computerID != nil, thread.computerID == nil { threads[index] = thread }
            } else {
                at[thread.id] = threads.count
                threads.append(thread)
            }
        }
        // Rows the phone created but the host hasn't echoed yet.
        for connection in ordered {
            for (id, placeholder) in connection.placeholders where at[id] == nil {
                at[id] = threads.count
                threads.append(placeholder)
            }
        }
        // Keep the phone's own model/access picks until it sends with them.
        for index in threads.indices {
            if let override = connection(threads[index].hostID)?.overrides[threads[index].id] {
                threads[index].model = override.model
                threads[index].access = override.access
            }
        }
        if threads != workspace.threads { workspace.threads = threads }
        // Each computer's Hive (the account's, or its own registry's when only
        // paired): one list, a session's later row winning.
        let hive = mergeHiveBugs(lists: ordered.map(\.hive))
        if hive != workspace.hive { workspace.hive = hive }
        // Sandbox records are the account's (or a computer's own registry's
        // when only paired): the newest write of each session's wins.
        var sandboxes: [String: SandboxRecord] = [:]
        for record in ordered.flatMap(\.sandboxRows) where (sandboxes[record.sessionId]?.updatedAt ?? .min) < record.updatedAt {
            sandboxes[record.sessionId] = record
        }
        if sandboxes != workspace.sandbox.records { workspace.sandbox.records = sandboxes }
        // Snoozes are the account's: each session's as the computer its
        // calls go to sees it, which is where the phone's own writes land.
        var snoozes: [String: Int64] = [:]
        for thread in threads {
            if let until = connection(forThread: thread.id)?.snoozes[thread.id] { snoozes[thread.id] = until }
        }
        if snoozes != workspace.snoozes { workspace.snoozes = snoozes }
        var transcripts = workspace.transcripts
        var hostErrors = workspace.hostErrors
        var cloudStates = workspace.cloudStates
        for connection in ordered {
            for chatID in connection.transcripts.keys {
                // Cached rows are the same array each time, so `!=` is cheap.
                if let rows = connection.mappedTranscript(chatID), transcripts[chatID] != rows { transcripts[chatID] = rows }
            }
            hostErrors[connection.id] = connection.error
            cloudStates[connection.id] = connection.cloud
        }
        if transcripts != workspace.transcripts { workspace.transcripts = transcripts }
        if hostErrors != workspace.hostErrors { workspace.hostErrors = hostErrors }
        if cloudStates != workspace.cloudStates { workspace.cloudStates = cloudStates }
        if accountCloud != workspace.accountCloud { workspace.accountCloud = accountCloud }
        let phoneName = Self.deviceInfo.name
        if phoneName != workspace.phoneName { workspace.phoneName = phoneName }
        // Drop queued follow-ups the host has turned into user messages.
        let queued = Self.drainQueued(workspace.queued, transcripts: transcripts)
        if queued != workspace.queued { workspace.queued = queued }
        let catalogs = Dictionary(ordered.map { ($0.id, $0.catalog) }, uniquingKeysWith: { $1 })
        if catalogs != workspace.catalogs { workspace.catalogs = catalogs }
        let pullRequests = ordered.flatMap(\.pullRequestListings)
        if pullRequests != workspace.pullRequests { workspace.pullRequests = pullRequests }
    }

    /// The queue without the follow-ups the host has turned into user messages.
    static func drainQueued(_ queued: [String: [String]], transcripts: [String: [TranscriptEntry]]) -> [String: [String]] {
        var queued = queued
        for (chatID, texts) in queued where !texts.isEmpty {
            let sent = Set((transcripts[chatID] ?? []).compactMap { entry -> String? in
                if case let .user(_, text) = entry { return text }
                return nil
            })
            // A queued message with files: the computer writes its own
            // trailer, so the same files say it is the same message.
            let sentFiles = Set(sent.map { Attachments.split($0).paths }.filter { !$0.isEmpty })
            queued[chatID] = texts.filter { text in
                let paths = Attachments.split(text).paths
                return !sent.contains(text) && (paths.isEmpty || !sentFiles.contains(paths))
            }
        }
        return queued
    }

    func connection(_ hostID: String) -> HostConnection? { connections[hostID] }

    /// The connection a session's calls go to: the computer it runs on when
    /// the phone reaches that one itself, else one that relays it.
    func connection(forThread id: String) -> HostConnection? {
        let holders = connections.values.filter { $0.chats[id] != nil || $0.placeholders[id] != nil }
        return holders.first { $0.chats[id]?.deviceId == $0.id } ?? holders.first
    }

    /// The connection a Hive row switch (`setHivePaused`) goes to: the
    /// other way round from `connection(forThread:)`. A computer that relays
    /// the bug's session keeps the account's `hive:` row, and its engine
    /// tells the bug's host first (docs/design/hive.md §2). The host itself
    /// only when nothing else lists the session; its row is then the only
    /// one the phone reaches. The choice is mobile-link's `hiveRowHolder`,
    /// shared with Android.
    private func connection(forHiveRow id: String) -> HostConnection? {
        let holders = connections.values
            .filter { $0.chats[id] != nil || $0.placeholders[id] != nil }
            .sorted { $0.id < $1.id }
        let pick = hiveRowHolder(holders: holders.map {
            HiveHolder(host: $0.id, chatDevice: $0.chats[id]?.deviceId, online: $0.state.isOnline)
        })
        return pick.flatMap { host in holders.first { $0.id == host } }
    }

    // MARK: Actions

    func sent(_ text: String, threadID: String, steer: Bool, in workspace: Workspace) {
        guard let connection = connection(forThread: threadID) else { return }
        let thread = workspace.thread(threadID)
        Task { await connection.send(text, chatID: threadID, steer: steer, thread: thread) }
    }

    func respond(threadID: String, decision: Workspace.Decision, requestID: String, in workspace: Workspace, completion: @escaping (Bool) -> Void) {
        guard let connection = connection(forThread: threadID) else { return completion(false) }
        Task { completion(await connection.respond(chatID: threadID, decision: decision, requestID: requestID)) }
    }

    func configured(threadID: String, model: ModelChoice, access: AccessMode, in workspace: Workspace) {
        connection(forThread: threadID)?.overrides[threadID] = (model, access)
    }

    func stopped(threadID: String, in workspace: Workspace) {
        guard let connection = connection(forThread: threadID) else { return }
        Task { await connection.command(chatID: threadID, ["kind": "interrupt"]) }
    }

    func opened(threadID: String, in workspace: Workspace) {
        connection(forThread: threadID)?.watchTranscript(threadID, reason: .open)
    }

    func closed(threadID: String, in workspace: Workspace) {
        connection(forThread: threadID)?.unwatchTranscript(threadID, reason: .open)
    }

    func markedSeen(threadID: String, in workspace: Workspace) {
        guard let connection = connection(forThread: threadID) else { return }
        Task { _ = try? await connection.call("Mutate", ["op": "markChatSeen", "chatId": threadID]) }
    }

    func archived(threadID: String, archived: Bool, in workspace: Workspace) {
        guard let connection = connection(forThread: threadID) else { return }
        Task { _ = try? await connection.call("Mutate", ["op": "setChatArchived", "chatId": threadID, "archived": archived]) }
    }

    func snoozed(threadID: String, untilMs: Int64?, in workspace: Workspace) {
        guard let connection = connection(forThread: threadID) else { return }
        // Shown at once; the host's next preferences item confirms it.
        let previous = connection.snoozes[threadID]
        connection.snoozes[threadID] = untilMs
        Task {
            do {
                _ = try await connection.call("Mutate", ["op": "setChatSnooze", "chatId": threadID, "until": untilMs])
            } catch {
                // Like a failed settle, the row goes back to where it was.
                if connection.snoozes[threadID] == untilMs { connection.snoozes[threadID] = previous }
            }
        }
    }

    func checkoutDiff(threadID: String, in workspace: Workspace) async throws -> [DiffFile] {
        guard let connection = connection(forThread: threadID), let chat = connection.chats[threadID], let cwd = chat.cwd else { return [] }
        let json = try await connection.call("GetCheckoutDiff", ["cwd": cwd, "chatId": threadID])
        let diff = try Wire.decode(WireCheckoutDiff.self, json)
        return LiveMapping.diffFiles(patch: diff.patch, summaries: diff.files)
    }

    func createThread(
        hostID: String, project: Project?, branch: String, newWorktree: Bool,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String {
        guard let connection = connection(hostID) else { return "" }
        let id = UUID().uuidString.lowercased()
        connection.placeholders[id] = ThreadSummary(
            id: id, hostID: hostID, project: project ?? .none, title: Workspace.title(for: prompt),
            branch: project == nil || newWorktree ? nil : branch, additions: 0, deletions: 0, model: model, access: access,
            indicator: .working, activity: "Starting…", updatedAt: .now,
            // A distro's project: the session runs there (W7c).
            computerID: project?.computerID, computerName: Workspace.distroPlace(project, hostName: connection.host.name)
        )
        scheduleRebuild()
        Task {
            await connection.create(
                id: id, spaceID: project?.id, branch: branch, newWorktree: newWorktree, model: model, access: access, prompt: prompt,
                attachments: attachments
            )
        }
        return id
    }

    // MARK: Cloud (MC1)

    func refreshCloud(hostID: String, in workspace: Workspace) async {
        await connection(hostID)?.refreshCloud()
    }

    func cloudComputer(_ action: CloudAction, computerID: String, hostID: String, in workspace: Workspace) async throws {
        guard let connection = connection(hostID) else { throw WorkspaceError.notFound }
        _ = try await connection.call(action == .start ? "CloudComputerStart" : "CloudComputerStop", ["id": computerID])
    }

    func createCloudThread(
        hostID: String, project: Project?, branch: String, computerID: String?,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String {
        guard let connection = connection(hostID) else { return "" }
        let id = UUID().uuidString.lowercased()
        let computer = connection.cloud.computers.first { $0.deviceID == computerID }
            ?? workspace.defaultCloudComputer(hostID: hostID, project: project)
        connection.placeholders[id] = ThreadSummary(
            id: id, hostID: hostID, project: project ?? .none, title: Workspace.title(for: prompt),
            branch: nil, additions: 0, deletions: 0, model: model, access: access,
            indicator: .working,
            activity: computer.map { $0.status.running ? "Starting…" : cloudWakingText(computer: $0.name) } ?? "Starting…",
            updatedAt: .now, computerID: computer?.deviceID, computerName: computer?.name,
            onCloudComputer: true
        )
        scheduleRebuild()
        Task {
            await connection.createCloud(
                id: id, spaceID: project?.id, branch: branch, computerID: computerID,
                model: model, access: access, prompt: prompt, attachments: attachments
            )
        }
        return id
    }

    func changeRequest(url: String, hostID: String, refresh: Bool, in workspace: Workspace) async throws -> ChangeRequestDetail {
        guard let connection = connection(hostID) else { throw WorkspaceError.notFound }
        let json = try await connection.call("GetChangeRequest", ["url": url, "refresh": refresh])
        return try Wire.decode(ChangeRequestDetail.self, json)
    }

    func postComment(url: String, body: String, hostID: String, in workspace: Workspace) async throws -> ChangeRequestComment {
        guard let connection = connection(hostID) else { throw WorkspaceError.notFound }
        let json = try await connection.call("PostChangeRequestComment", ["url": url, "body": body])
        return try Wire.decode(ChangeRequestComment.self, json)
    }

    // MARK: The Hive

    /// `HiveFiles {chatId}`: the bug's host answers; a computer that only
    /// relays the session sends it on.
    func hiveHome(threadID: String, in workspace: Workspace) async throws -> HiveHome {
        guard let connection = connection(forThread: threadID) else { throw WorkspaceError.notFound }
        return try parseHiveHome(json: try await connection.call("HiveFiles", ["chatId": threadID]))
    }

    func hiveFile(threadID: String, name: String, in workspace: Workspace) async throws -> HiveFileContent {
        guard let connection = connection(forThread: threadID) else { throw WorkspaceError.notFound }
        return try parseHiveFile(json: try await connection.call("HiveFiles", ["chatId": threadID, "file": name]))
    }

    /// `Mutate setHivePaused` (H11), to the computer that keeps the
    /// account's row (`connection(forHiveRow:)`). Its engine tells the bug's
    /// own host first and fails when it can't, so nothing changes here until
    /// the row does.
    func hivePaused(threadID: String, paused: Bool, in workspace: Workspace) async throws {
        guard let connection = connection(forHiveRow: threadID) else { throw WorkspaceError.notFound }
        _ = try await connection.call("Mutate", ["op": "setHivePaused", "chatId": threadID, "paused": paused])
    }

    /// An answer tapped under a "Needs you" line (H10): queued for the bug
    /// like any message of the person's, held while a turn runs. The reply
    /// (`{"id": <queue row>}`) says which message it becomes.
    func hiveAnswered(_ text: String, threadID: String, in workspace: Workspace) async throws -> String {
        guard let connection = connection(forThread: threadID) else { throw WorkspaceError.notFound }
        return try await connection.call("QueueMessage", ["chatId": threadID, "text": text, "holdForTurnEnd": true])
    }

    /// The bug's computer's automations (`ListAutomations`, H8), asked of
    /// the computer the bug runs on when the phone reaches it through
    /// another one.
    func hiveTimers(threadID: String, in workspace: Workspace) async throws -> String {
        guard let connection = connection(forThread: threadID) else { throw WorkspaceError.notFound }
        return try await connection.call("ListAutomations", ["targetDeviceId": connection.target(ofChat: threadID)])
    }

    /// `SetAutomationEnabled` (the `admin` scope), waking the bug's Cloud
    /// computer when it sleeps, as the desktop does.
    func hiveTimer(_ automationID: String, enabled: Bool, threadID: String, in workspace: Workspace) async throws {
        guard let connection = connection(forThread: threadID) else { throw WorkspaceError.notFound }
        let target = connection.target(ofChat: threadID)
        let wake: Bool? = target != nil && workspace.thread(threadID)?.onCloudComputer == true ? true : nil
        _ = try await connection.call("SetAutomationEnabled", [
            "id": automationID, "enabled": enabled, "targetDeviceId": target, "wakeCloudComputer": wake,
        ])
    }
}

/// One computer: a connect loop with backoff, the host's watch streams, and
/// the derived screen models. It is reached over Direct Link when the phone
/// paired with it, over the account relay when it is one of the signed-in
/// account's computers, and over whichever answers when it is both.
@MainActor
final class HostConnection {
    /// The computer's engine device id.
    let id: String
    /// The Direct Link pairing, when there is one.
    private(set) var paired: PairedHost?
    /// The account's row for it, when it is one of the account's computers.
    private(set) var device: AccountDevice?
    /// The computer took this phone's pairing away: don't dial it again.
    private var pairingRevoked = false
    private let route = AccountRoute()
    /// Weak: a connection's tasks (the Cloud poll) may outlive the backend.
    private(set) weak var backend: LiveBackend?

    private(set) var link: Link?
    private var grantedScopes: [String]?
    private var accessRead: Task<Void, Never>?
    private(set) var state = LinkState.connecting
    private(set) var error: String?
    private var lastSeen: Date?
    private var runTask: Task<Void, Never>?
    private var wake: CheckedContinuation<Void, Never>?

    // Host data, as the watches last sent it.
    private var deviceName: String?
    private var platform = "macos"
    private(set) var spaces: [String: WireSpace] = [:]
    /// Every chat the host listed; `chats` keeps the host's own and those of
    /// the devices it relays for this phone (its Cloud computers, MC1).
    private var allChats: [String: WireChat] = [:]
    private(set) var chats: [String: WireChat] = [:]
    /// Devices the host relays for this phone, by id: a Windows host's WSL
    /// distros, and, signed in to Halterio, its Cloud computers.
    private var relayed: [String: WireDevice] = [:]
    /// Every device the host said it relays, Cloud computers included.
    private var allRelayed: [WireDevice] = []
    /// Relayed devices whose diff stats are watched on this link.
    private var relayedStats: Set<String> = []
    /// Relayed Cloud computers whose agents are in `catalog`.
    private var relayedCatalogs: Set<String> = []
    /// Whether `loadCatalog` has run on this link: relayed devices' agents
    /// are added after it, never before (it replaces the catalog).
    private var hostCatalogLoaded = false
    /// The account's Cloud computers through this computer (MC1).
    private(set) var cloud = CloudState()
    private var cloudPoll: Task<Void, Never>?
    /// Sends in flight to a Cloud computer that was asleep: chat → its name.
    private var waking: [String: String] = [:]
    private var sessions: [String: WireSession] = [:]
    /// The sessions are the last launch's (`restore`): what runs or waits
    /// isn't known until the computer has sent these.
    private var savedUntil: Set<String> = []
    private var diffStats: [String: WireDiffStat] = [:]
    /// Diff stats of relayed devices' checkouts, kept apart so the host's
    /// own snapshots don't drop them (MC1).
    private var relayedDiffStats: [String: WireDiffStat] = [:]
    private var changeRequests: [String: WireCheckoutChangeRequest.Summary] = [:]
    private var subscriptions: [Subscription] = []
    /// The Hive's bugs as this computer last published them.
    private(set) var hive: [HiveMember] = []
    /// Sessions' sandbox records as this computer last published them.
    private(set) var sandboxRows: [SandboxRecord] = []
    /// Snoozed sessions as this computer last published them (`snooze:`
    /// rows), with the phone's own writes until the host echoes them.
    var snoozes: [String: Int64] = [:] {
        didSet { backend?.scheduleRebuild() }
    }
    private(set) var catalog = HostCatalog()
    private var modelLabels: [String: String] = [:]
    /// Each device's capabilities as `WatchDevices` lists them: this
    /// computer's own and the devices it relays.
    private(set) var capabilities: [String: [String]] = [:]

    // Transcripts: watched while open, and while a chat waits on a question.
    enum WatchReason { case open, pending }
    private(set) var transcripts: [String: WireTranscript] = [:]
    /// Each transcript's screen rows, mapped once per change of its wire
    /// form: a stream frame for one chat leaves the others' rows alone.
    private var mappedTranscripts: [String: [TranscriptEntry]] = [:]
    /// The title and preview words of a chat's last message, by its text:
    /// `isHiveKickoff` and `handoffPreview` cross into Rust.
    private var previewWordsCache: [String: (kickoff: Bool, handoff: String?)] = [:]
    private var transcriptWatches: [String: (subscription: Subscription?, reasons: Set<WatchReason>)] = [:]

    /// Threads created here, shown until the host's chat row arrives.
    var placeholders: [String: ThreadSummary] = [:]
    /// Model/access picked on the phone for a thread, used on its next send.
    var overrides: [String: (model: ModelChoice, access: AccessMode)] = [:]

    init(id: String, paired: PairedHost?, device: AccountDevice?, backend: LiveBackend) {
        self.id = id
        self.paired = paired
        self.device = device
        self.backend = backend
    }

    /// The account's row changed (signed in or out, the computer came
    /// online or went), or the pairing's saved details did. A different
    /// pairing gets a new connection instead (`LiveBackend.start`).
    func update(paired: PairedHost?, device: AccountDevice?) {
        let cameOnline = device?.online == true && self.device?.online != true
        let leftAccount = device == nil && self.device != nil
        self.paired = paired
        self.device = device
        updateRoute()
        if leftAccount, link?.isRelay() == true {
            // Signed out: the relay link isn't this phone's to keep.
            stop()
            start()
        } else if link == nil, cameOnline {
            reconnectNow()
        }
    }

    /// The paired Cloud computer's id (`cc-…`), when this is one.
    var cloudComputerID: String? { paired?.cloudComputerID }

    private var fallbackName: String { paired?.name ?? device?.name ?? "Computer" }
    /// What the phone calls this computer (not a Cloud computer's account name).
    private var hostName: String { deviceName?.isEmpty == false ? deviceName! : fallbackName }

    private var lastKnownSeen: Date {
        lastSeen ?? device?.lastSeenMs.map { Date(timeIntervalSince1970: Double($0) / 1000) } ?? paired?.pairedAt ?? .distantPast
    }

    // MARK: Lifecycle

    func start() {
        updateRoute()
        runTask = Task { await runLoop() }
    }

    /// Say whether the account has a way to this computer; a dial under way
    /// takes it up.
    private func updateRoute() {
        route.set(account: device?.online == true ? backend?.account : nil)
    }

    func stop() {
        runTask?.cancel()
        runTask = nil
        teardown()
        wake?.resume()
        wake = nil
    }

    func reconnectNow() {
        wake?.resume()
        wake = nil
    }

    private func runLoop() async {
        var delay: Double = 1
        while !Task.isCancelled {
            // Nothing to dial: a computer of the account that isn't online, a
            // revoked pairing, a Cloud computer that isn't running. Wait
            // until that changes (`update`, `reconnectNow`).
            guard let reason = idleReason else {
                await runOnce(&delay)
                continue
            }
            error = reason.isEmpty ? nil : reason
            // At launch the account hasn't said yet whether it is online.
            let asking = reason.isEmpty && device != nil && backend?.accountAsked == false
            state = asking ? .connecting : .offline(lastSeen: lastKnownSeen)
            backend?.scheduleRebuild()
            await sleep(seconds: 3600)
        }
    }

    /// Why there is no point dialing now (empty: just offline), or nil.
    private var idleReason: String? {
        let direct = paired != nil && !pairingRevoked
        let relay = device != nil && backend?.account != nil
        if let computer = cloudComputerID, let state = backend?.accountCloud?.computers.first(where: { $0.id == computer })?.state,
           state != "ready" {
            return ""
        }
        if direct || (relay && device?.online == true) { return nil }
        if paired != nil, pairingRevoked, !relay {
            return "\(fallbackName) no longer accepts this phone. Pair again from its Settings → Remote access."
        }
        return ""
    }

    /// A connection that held this long and then ended is dialed again at
    /// once: usually the phone slept or the network moved, not the computer.
    private static let heldSeconds: Double = 10

    private func runOnce(_ delay: inout Double) async {
        state = .connecting
        backend?.scheduleRebuild()
        do {
            let (link, path) = try await connectAny()
            guard !Task.isCancelled else { return }
            self.link = link
            error = nil
            state = .connected(path, rttMilliseconds: Int(link.roundTripMs()))
            let connected = ContinuousClock.now
            lastSeen = .now
            delay = 1
            refreshAccess()
            await bootstrap(link)
            backend?.scheduleRebuild()
            let reason = await link.closed()
            // Stopped meanwhile: a later run owns the connection's state.
            guard !Task.isCancelled else { return }
            // `stale`: it didn't survive the phone's sleep or a network change.
            if reason == "stale" || connected.duration(to: .now) > .seconds(Self.heldSeconds) {
                teardown()
                return
            }
            error = reason == "closed" ? nil : reason
        } catch let failure as LinkError {
            guard !Task.isCancelled else { return }
            error = Self.describe(failure)
        } catch {
            guard !Task.isCancelled else { return }
            self.error = error.localizedDescription
        }
        teardown()
        state = .offline(lastSeen: lastKnownSeen)
        backend?.scheduleRebuild()
        guard idleReason == nil else { return }
        await sleep(seconds: delay)
        delay = min(delay * 2, 30)
    }

    private func sleep(seconds: Double) async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            wake = continuation
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(seconds))
                if let wake = self.wake {
                    self.wake = nil
                    wake.resume()
                }
            }
        }
    }

    /// The fastest way that works (`connectComputer`): Direct Link where the
    /// phone paired with it, each address most recently successful first; for
    /// one of the account's computers also where the account lists it, and the
    /// account relay a moment later.
    private func connectAny() async throws -> (Link, LinkPath) {
        let account = backend?.account
        // WB-1: keep what it learned, even from a refused dial.
        defer { if let account { backend?.store.addDLPins(account.dlPins()) } }
        do {
            let link = try await connectComputer(
                deviceId: id,
                privateKey: try LinkIdentity.privateKey(),
                paired: pairingRevoked ? nil : paired.map { PairedRoute(addresses: $0.addresses, hostKey: $0.hostKey) },
                account: account,
                route: route
            )
            if link.pairingRefused() { pairingRevoked = true }
            if link.isRelay() { return (link, .relay) }
            let address = link.address()
            if paired?.addresses.contains(address) == true { backend?.store.promote(address, for: id) }
            return (link, LiveMapping.linkPath(address))
        } catch LinkError.Revoked {
            pairingRevoked = true
            throw LinkError.Revoked
        }
    }

    private func teardown() {
        accessRead?.cancel()
        accessRead = nil
        grantedScopes = nil
        if backend?.connections[id] === self { backend?.workspace?.projectAccess[id] = nil }
        for subscription in subscriptions { subscription.cancel() }
        subscriptions = []
        cloudPoll?.cancel()
        cloudPoll = nil
        cloud.access = .unknown
        relayedStats = []
        relayedCatalogs = []
        hostCatalogLoaded = false
        for (chatID, watch) in transcriptWatches {
            watch.subscription?.cancel()
            transcriptWatches[chatID]?.subscription = nil
        }
        for subscription in changeRequestWatches.values { subscription.cancel() }
        changeRequestWatches = [:]
        // Dropping the link isn't enough: a stopped run still waits on
        // `closed()`, which Swift can't cancel, and would keep it open.
        link?.disconnect()
        link = nil
    }

    /// Fetch beside the watches, never ahead of the first screen. Opening
    /// the detail page during connection shares the same read.
    @discardableResult
    func refreshAccess() -> Task<Void, Never>? {
        guard let link else { return nil }
        if let accessRead { return accessRead }
        let task = Task { [weak self] in
            let reply = try? await link.call(method: "EngineInfo", params: #"{"includeGrantedScopes":true}"#)
            guard let self, self.link === link, !Task.isCancelled else { return }
            self.accessRead = nil
            guard let reply, let info = try? Wire.decode(WirePhoneAccess.self, reply),
                  self.grantedScopes != info.grantedScopes else { return }
            self.grantedScopes = info.grantedScopes
            self.backend?.scheduleRebuild()
        }
        accessRead = task
        return task
    }

    static func describe(_ error: LinkError) -> String {
        switch error {
        case let .Unreachable(message): "Can’t reach it (\(message))."
        case let .Pairing(message), let .Rpc(message), let .Failed(message): message
        case .Revoked: "This phone was removed on the computer."
        case .Closed: "The connection closed."
        case .SignedOut: "Sign in to Halterio again."
        case let .Refused(_, message): message
        }
    }

    // MARK: Streams

    private func apply(devices: [WireDevice]) {
        if let device = devices.first(where: { $0.id == id }) {
            deviceName = device.name
            platform = device.platform
        }
        capabilities = Dictionary(devices.map { ($0.id, $0.capabilities) }, uniquingKeysWith: { $1 })
        allRelayed = devices.filter(\.isRelayed)
        refilterRelayed()
    }

    private func apply(spaces: [WireSpace]) {
        self.spaces = Dictionary(spaces.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
    }

    private func apply(chats: [WireChat]) {
        allChats = Dictionary(chats.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        refilterChats()
    }

    private func apply(preferences json: String) {
        hive = hiveBugs(preferencesJson: json)
        // Sessions' Cloud sandboxes (`cloud-sandbox:<chatId>` rows).
        sandboxRows = sandboxRecords(preferencesJson: json)
        snoozes = Dictionary(sidebarSnoozes(preferencesJson: json).map { ($0.sessionId, $0.untilMs) }, uniquingKeysWith: max)
    }

    /// Show what the last launch knew until the computer answers
    /// (`mobile-link`'s `saved`).
    func restore(_ last: SavedComputer) {
        if let devices = try? Wire.decode([WireDevice].self, last.devices) { apply(devices: devices) }
        if let spaces = try? Wire.decode([WireSpace].self, last.spaces) { apply(spaces: spaces) }
        if let chats = try? Wire.decode([WireChat].self, last.chats) { apply(chats: chats) }
        apply(preferences: last.preferences)
        savedUntil = ["WatchChats", "WatchSessions"]
    }

    /// For the next launch. Not from a connection that was replaced or
    /// forgotten meanwhile.
    private func keep(_ stream: SavedStream, _ json: String) {
        guard let backend, backend.connections[id] === self else { return }
        backend.saved?.keep(id: id, stream: stream, json: json)
    }

    private func bootstrap(_ link: Link) async {
        await watch(link, "WatchDevices", keep: .devices) { [weak self] (devices: [WireDevice]) in self?.apply(devices: devices) }
        await watch(link, "WatchSpaces", keep: .spaces) { [weak self] (spaces: [WireSpace]) in self?.apply(spaces: spaces) }
        await watch(link, "WatchChats", keep: .chats) { [weak self] (chats: [WireChat]) in self?.apply(chats: chats) }
        await watch(link, "WatchSessions") { [weak self] (sessions: [WireSession]) in
            guard let self else { return }
            self.sessions = Dictionary(sessions.map { ($0.chatId, $0) }, uniquingKeysWith: { $1 })
            self.followPendingQuestions()
        }
        await watch(link, "WatchCheckoutDiffStats") { [weak self] (stats: [WireDiffStat]) in
            self?.diffStats = Dictionary(stats.map { ($0.checkoutId, $0) }, uniquingKeysWith: { $1 })
        }
        // The Hive (H5): the bugs are rows of the sidebar preferences.
        let preferences = StreamBridge { [weak self] json in
            guard let self else { return }
            self.apply(preferences: json)
            self.keep(.preferences, json)
            self.backend?.scheduleRebuild()
        }
        if let subscription = try? await link.subscribe(method: "WatchSidebarPreferences", params: "{}", listener: preferences) {
            subscriptions.append(subscription)
        }
        await loadCatalog(link)
        // The distros' agents join only now: `loadCatalog` replaces the
        // whole catalog, so an earlier distro load would be lost (W7c).
        hostCatalogLoaded = true
        await loadDistroCatalogs(link)
        for chatID in transcriptWatches.keys { startTranscript(chatID) }
        await refreshCloud()
        pollCloud()
    }

    /// Cloud is the account's: a phone that only paired sees a computer's
    /// own sessions and its WSL distros', never its Cloud computers'.
    private var usesCloud: Bool { backend?.account != nil }

    private func refilterRelayed() {
        let shown = allRelayed.filter { usesCloud || !$0.isCloudComputer }
        relayed = Dictionary(shown.map { ($0.id, $0) }, uniquingKeysWith: { $1 })
        refilterChats()
        watchRelayedStats()
        if hostCatalogLoaded, let link, distros.contains(where: { !relayedCatalogs.contains($0.id) }) {
            Task { await loadDistroCatalogs(link) }
        }
    }

    /// The WSL distros this computer relays (W7c), by name: not its Cloud
    /// computers, which have their own flow.
    private var distros: [RelayedDevice] {
        relayedDistros(
            hostId: id,
            devices: relayed.values.map { RelayedDevice(id: $0.id, name: $0.name, capabilities: $0.capabilities) }
        )
    }

    /// A distro's agents and models join the catalog, as a Cloud
    /// computer's do, for New session's model menu.
    private func loadDistroCatalogs(_ link: Link) async {
        for distro in distros where !relayedCatalogs.contains(distro.id) {
            relayedCatalogs.insert(distro.id)
            await loadRelayedCatalog(link, device: distro.id)
        }
        backend?.scheduleRebuild()
    }

    /// Signed in to Halterio or out of it: Cloud comes or goes.
    func accountChanged() {
        refilterRelayed()
        if usesCloud {
            guard link != nil else { return }
            Task {
                await refreshCloud()
                pollCloud()
            }
        } else {
            cloudPoll?.cancel()
            cloudPoll = nil
            cloud = CloudState()
            waking = [:]
            backend?.scheduleRebuild()
        }
    }

    /// The host's own chats and its relayed devices' (MC1).
    private func refilterChats() {
        chats = allChats.filter { $0.value.deviceId == id || relayed[$0.value.deviceId] != nil }
        for id in placeholders.keys where chats[id] != nil { placeholders[id] = nil }
        syncChangeRequestWatches()
    }

    /// Diff stats are made on the device that holds the checkout: watch a
    /// relayed device's through the host.
    private func watchRelayedStats() {
        guard let link else { return }
        for device in relayed.keys where !relayedStats.contains(device) {
            relayedStats.insert(device)
            let listener = StreamBridge { [weak self] json in
                guard let self, let stats = try? Wire.decode([WireDiffStat].self, json) else { return }
                for stat in stats { self.relayedDiffStats[stat.checkoutId] = stat }
                self.backend?.scheduleRebuild()
            }
            Task {
                guard let subscription = try? await link.subscribe(
                    method: "WatchCheckoutDiffStats", params: Wire.json(["targetDeviceId": device]), listener: listener
                ) else { return }
                if self.link === link { self.subscriptions.append(subscription) } else { subscription.cancel() }
            }
        }
    }

    // MARK: Cloud (MC1)

    /// Ask the host for the account's Cloud computers; how it answers says
    /// whether this phone may use Cloud through it.
    func refreshCloud() async {
        guard let link else { return }
        // Cloud belongs to the signed-in account, and a Cloud computer has
        // no Cloud of its own to offer.
        guard usesCloud, cloudComputerID == nil else { return }
        let answer: CloudState
        do {
            let json = try await link.call(method: "CloudComputers", params: "{}")
            let list = try Wire.decode(WireCloudComputers.self, json)
            let computers = list.computers.map(\.model).filter { $0.state != "deleting" }
            answer = CloudState(
                access: !list.available ? .unavailable(.notSignedIn)
                    : computers.isEmpty ? .unavailable(.noCloudComputer) : .available,
                computers: computers
            )
        } catch let error as LinkError {
            switch error {
            case let .Rpc(message): answer = cloud.refused(cloudRefusal(message: message))
            default: answer = CloudState()
            }
        } catch {
            answer = CloudState()
        }
        guard self.link === link, usesCloud else { return }
        cloud = answer
        await loadCloudCatalogs(link)
        backend?.scheduleRebuild()
    }

    /// Refresh every few seconds while a Cloud computer is busy or a session
    /// waits on one, else now and then. Each refresh is a request from the
    /// computer to the edge, so none while the app is in the background, and
    /// none once the computer's answer can't change on this link: without
    /// `cloud`, or on an older Halterio (a grant or an update closes the link,
    /// and the reconnect asks again).
    private func pollCloud() {
        cloudPoll?.cancel()
        guard usesCloud, cloudComputerID == nil, !cloud.access.isFinalRefusal else { return }
        cloudPoll = Task { [weak self] in
            while !Task.isCancelled {
                // Hold the connection only while refreshing, never across the
                // sleep, so a forgotten computer's poll ends with it.
                let busy = self.map { $0.cloud.computers.contains { $0.status.busy } || !$0.waking.isEmpty } ?? false
                try? await Task.sleep(for: .seconds(busy ? 3 : 30))
                guard !Task.isCancelled, let self, self.backend != nil else { return }
                guard UIApplication.shared.applicationState != .background else { continue }
                await self.refreshCloud()
                if self.cloud.access.isFinalRefusal { return }
            }
        }
    }

    /// The agents of each running Cloud computer join the catalog, for New
    /// session's model menu (the host refuses an agent not signed in there).
    private func loadCloudCatalogs(_ link: Link) async {
        for computer in cloud.computers where computer.status.running {
            guard let device = computer.deviceID, !relayedCatalogs.contains(device) else { continue }
            relayedCatalogs.insert(device)
            await loadRelayedCatalog(link, device: device)
        }
    }

    /// `ListHarnesses` and `ListModels` on a device the host relays.
    private func loadRelayedCatalog(_ link: Link, device: String) async {
        guard let relayed = try? await fetchCatalog(link, target: device) else { return }
        catalog.merge(relayed)
    }

    /// `ListHarnesses`, then `ListModels` for each agent that is enabled and
    /// installed (`target`: a device the host relays).
    private func fetchCatalog(_ link: Link, target: String?) async throws -> HostCatalog {
        let json = try await link.call(method: "ListHarnesses", params: Wire.json(["targetDeviceId": target]))
        let harnesses = try Wire.decode([WireHarness].self, json)
        var catalog = HostCatalog(status: .loaded)
        for harness in harnesses {
            catalog.agents.append(AgentDescriptor(
                id: harness.id, name: harness.name, reasoningLevels: harness.reasoningLevels,
                enabled: harness.enabled, installed: harness.installed,
                enforcesSandbox: harness.enforcesSandbox
            ))
            guard harness.installed && harness.enabled,
                  let json = try? await link.call(method: "ListModels", params: Wire.json(["harness": harness.id, "targetDeviceId": target])),
                  let models = try? Wire.decode([WireModel].self, json) else { continue }
            catalog.models[harness.id] = models.map(\.model)
            for model in models { modelLabels[model.id] = model.label }
        }
        return catalog
    }

    /// The Cloud computer a chat runs on, when it runs on one.
    /// The device a chat runs on when it isn't this computer (a Cloud
    /// computer or a WSL distro it relays): a call about it carries
    /// `targetDeviceId`. nil for this computer's own.
    func target(ofChat chatID: String) -> String? {
        guard let device = chats[chatID]?.deviceId, !device.isEmpty, device != id else { return nil }
        return device
    }

    private func cloudComputer(ofChat chatID: String) -> CloudComputer? {
        guard let device = chats[chatID]?.deviceId ?? placeholders[chatID]?.computerID,
              device != id else { return nil }
        return cloud.computers.first { $0.deviceID == device }
    }

    /// `createChat {cloud: true}`: the host picks (or takes) the Cloud
    /// computer, wakes it, clones and fetches, and answers with the placement;
    /// the first run then goes to the computer in that worktree.
    /// `githubRepo`: a repository no project covers (`owner/name`), which the
    /// host clones on the Cloud computer (engine PR #218).
    func createCloud(
        id: String, spaceID: String?, branch: String, computerID: String?, model: ModelChoice, access: AccessMode, prompt: String,
        githubRepo: String? = nil, attachments: [ComposerAttachment] = []
    ) async {
        let config = Self.chatConfig(model, access: access)
        if let computer = cloud.computers.first(where: { $0.deviceID == (computerID ?? placeholders[id]?.computerID) }), !computer.status.running {
            waking[id] = computer.name
        }
        let placement: WireCloudPlacement
        do {
            let reply = try await call("Mutate", [
                "op": "createChat", "chatId": id, "cloud": true, "spaceId": spaceID, "deviceId": computerID,
                "githubRepo": spaceID == nil ? githubRepo : nil,
                "config": config, "branch": spaceID == nil && githubRepo == nil ? nil : branch,
            ])
            guard let parsed = WireCloudPlacement(reply) else { throw LiveError("The computer answered oddly.") }
            // An engine that doesn't know `githubRepo` yet places a session
            // with no project.
            if spaceID == nil, githubRepo != nil, parsed.spaceId == nil {
                throw LiveError("Halterio on \(host.name) needs an update to open GitHub repositories on a Cloud computer.")
            }
            placement = parsed
        } catch {
            waking[id] = nil
            placeholders[id]?.indicator = .errored
            placeholders[id]?.activity = cloudFailure(error)
            backend?.scheduleRebuild()
            return
        }
        waking[id] = nil
        placeholders[id]?.computerID = placement.deviceId
        placeholders[id]?.computerName = cloud.computers.first { $0.deviceID == placement.deviceId }?.name ?? placeholders[id]?.computerName
        placeholders[id]?.activity = "Starting…"
        backend?.scheduleRebuild()
        guard let paths = await uploadFirst(attachments, chatID: id, target: placement.deviceId) else { return }
        await run(
            chatID: id, prompt: prompt, thread: placeholders[id], worktree: placement.worktree,
            target: placement.deviceId, cwd: placement.cwd ?? "~", attachments: paths
        )
    }

    /// What a failed Cloud session start says on its row, in mobile-link's
    /// words: the host's own sentences that say what to do are kept, raw
    /// errors aren't.
    func cloudFailure(_ error: Error) -> String {
        cloudStartFailure(message: error.localizedDescription, computer: host.name, phone: Self.phoneName)
    }

    private static var phoneName: String { LiveBackend.deviceInfo.name }

    /// Subscribe, decoding each item as `T` (array snapshots).
    private func watch<T: Decodable & Sendable>(
        _ link: Link, _ method: String, keep stream: SavedStream? = nil, _ apply: @escaping @MainActor (T) -> Void
    ) async {
        let listener = StreamBridge { [weak self] json in
            guard let value = try? Wire.decode(T.self, json) else { return }
            apply(value)
            self?.savedUntil.remove(method)
            if let stream { self?.keep(stream, json) }
            self?.backend?.scheduleRebuild()
        }
        if let subscription = try? await link.subscribe(method: method, params: "{}", listener: listener) {
            subscriptions.append(subscription)
        }
    }

    /// `WatchCheckoutChangeRequest` is per checkout (`{cwd, branch}`): follow
    /// the checkouts of the most recent live chats, like the desktop sidebar.
    private var changeRequestWatches: [String: Subscription] = [:]

    private func syncChangeRequestWatches() {
        guard let link else { return }
        let recent = chats.values
            .filter { !$0.archived && $0.cwd != nil }
            .sorted { ($0.lastMessageAt ?? .distantPast) > ($1.lastMessageAt ?? .distantPast) }
            .prefix(20)
        var wanted: [String: (cwd: String, branch: String?, target: String?)] = [:]
        for chat in recent {
            // A relayed device's checkout is resolved there (MC1).
            let target = chat.deviceId == id ? nil : chat.deviceId
            wanted["\(target ?? "")\u{0}\(chat.cwd!)\u{0}\(chat.branch ?? "")"] = (chat.cwd!, chat.branch, target)
        }
        for (key, subscription) in changeRequestWatches where wanted[key] == nil {
            subscription.cancel()
            changeRequestWatches[key] = nil
        }
        for (key, checkout) in wanted where changeRequestWatches[key] == nil {
            let listener = StreamBridge { [weak self] json in
                guard let self, let status = try? Wire.decode(WireCheckoutChangeRequest.self, json) else { return }
                self.changeRequests[status.checkoutId] = status.changeRequest
                self.backend?.scheduleRebuild()
            }
            Task {
                guard let subscription = try? await link.subscribe(
                    method: "WatchCheckoutChangeRequest",
                    params: Wire.json(["cwd": checkout.cwd, "branch": checkout.branch, "targetDeviceId": checkout.target]),
                    listener: listener
                ) else { return }
                if self.link === link { self.changeRequestWatches[key] = subscription } else { subscription.cancel() }
            }
        }
    }

    private func loadCatalog(_ link: Link) async {
        if case .failed = catalog.status { catalog.status = .loading }
        do {
            catalog = try await fetchCatalog(link, target: nil)
        } catch let error as LinkError {
            catalog = HostCatalog(status: .failed("Couldn’t load the agents. \(Self.describe(error))"))
        } catch {
            catalog = HostCatalog(status: .failed("Couldn’t load the agents. \(error.localizedDescription)"))
        }
        backend?.scheduleRebuild()
    }

    // MARK: Transcripts

    /// The chat's transcript as the thread screen draws it, mapped again
    /// only after its wire form changed.
    func mappedTranscript(_ chatID: String) -> [TranscriptEntry]? {
        if let rows = mappedTranscripts[chatID] { return rows }
        guard let transcript = transcripts[chatID] else { return nil }
        let rows = LiveMapping.transcript(transcript.entries)
        mappedTranscripts[chatID] = rows
        return rows
    }

    /// Frames from the chat's watch, in order. A desync (the tripwire)
    /// resubscribes for a fresh reset and drops the rest: they belong to
    /// the stream being replaced.
    func receiveTranscript(_ frames: [WireTranscriptFrame], chatID: String) {
        var transcript = transcripts[chatID] ?? WireTranscript()
        for frame in frames where transcript.apply(frame) == .desync {
            transcriptWatches[chatID]?.subscription?.cancel()
            transcriptWatches[chatID]?.subscription = nil
            if transcriptWatches[chatID] != nil { startTranscript(chatID) }
            return
        }
        transcripts[chatID] = transcript
        mappedTranscripts[chatID] = nil
        backend?.scheduleRebuild()
    }

    private func previewWords(_ text: String) -> (kickoff: Bool, handoff: String?) {
        if let words = previewWordsCache[text] { return words }
        let words = (isHiveKickoff(text: text), handoffPreview(text: text))
        if previewWordsCache.count > 512 { previewWordsCache.removeAll() }
        previewWordsCache[text] = words
        return words
    }

    func isWatchingTranscript(_ chatID: String) -> Bool {
        transcriptWatches[chatID]?.reasons.contains(.open) == true
    }

    func watchTranscript(_ chatID: String, reason: WatchReason) {
        var watch = transcriptWatches[chatID] ?? (nil, [])
        watch.reasons.insert(reason)
        transcriptWatches[chatID] = watch
        if watch.subscription == nil { startTranscript(chatID) }
    }

    func unwatchTranscript(_ chatID: String, reason: WatchReason) {
        guard var watch = transcriptWatches[chatID] else { return }
        watch.reasons.remove(reason)
        if watch.reasons.isEmpty {
            watch.subscription?.cancel()
            transcriptWatches[chatID] = nil
        } else {
            transcriptWatches[chatID] = watch
        }
    }

    private func startTranscript(_ chatID: String) {
        guard let link else { return }
        // Frames decode off the main thread; each batch lands in one hop.
        let listener = DecodedStreamBridge<WireTranscriptFrame> { [weak self] frames in
            self?.receiveTranscript(frames, chatID: chatID)
        }
        Task {
            // `openingTail`: the last parts first, then the whole history
            // (`WireTranscript.apply`). Older engines ignore it.
            let params = Wire.json(["chatId": chatID, "knownParts": hiveKnownParts(), "openingTail": true])
            let subscription = try? await link.subscribe(method: "WatchDocMessages", params: params, listener: listener)
            if transcriptWatches[chatID] != nil {
                transcriptWatches[chatID]?.subscription = subscription
            } else {
                subscription?.cancel()
            }
        }
    }

    /// Chats waiting on a question get their transcript watched, so the
    /// question can be answered from the list.
    private func followPendingQuestions() {
        for (chatID, session) in sessions {
            let waiting = session.status == "awaitingInput"
            let following = transcriptWatches[chatID]?.reasons.contains(.pending) == true
            if waiting && !following { watchTranscript(chatID, reason: .pending) }
            if !waiting && following { unwatchTranscript(chatID, reason: .pending) }
        }
    }

    // MARK: Screen models

    var host: Host {
        // A Cloud computer goes by the name the account gave it.
        let cloudName = cloudComputerID.flatMap { computer in
            backend?.accountCloud?.computers.first { $0.id == computer }?.name
        }
        let platform = link == nil && deviceName == nil ? device?.platform ?? self.platform : self.platform
        let viaAccount = link?.isRelay() == true || (pairingRevoked && device != nil)
        let access = PhoneAccess(
            granted: grantedScopes, pairing: viaAccount ? nil : paired?.scopes, signedIn: usesCloud,
            cloudComputer: cloudComputerID != nil, cloud: cloud.access
        )
        return Host(
            id: id,
            name: cloudName ?? (cloudComputerID == nil && deviceName?.isEmpty == false ? deviceName! : fallbackName),
            kind: cloudComputerID != nil ? .cloud : platform == "linux" ? .server : .laptop,
            platform: platform == "macos" ? "macOS" : platform.capitalizedFirst,
            link: state,
            scopes: access.scopes,
            accessSource: access.source,
            projects: projects,
            addresses: paired?.addresses ?? [],
            fingerprint: paired?.fingerprint ?? "",
            paired: paired != nil,
            onAccount: device != nil,
            cloudComputerID: cloudComputerID,
            distros: distros.map { RelayedComputer(id: $0.id, name: $0.name) }
        )
    }

    /// Its own projects, then each WSL distro's under the distro's name
    /// (`projectSections`, W7c).
    private var projects: [Project] {
        let rows = spaces.values.map { ProjectRow(id: $0.id, deviceId: $0.deviceId, name: $0.displayName, deleted: $0.deleted) }
        return projectSections(hostId: id, distros: distros, projects: rows).flatMap { section in
            section.projectIds.compactMap { spaces[$0] }.map { project($0) }
        }
    }

    private func project(_ space: WireSpace) -> Project {
        let recentBranches = chats.values
            .filter { $0.spaceId == space.id }
            .sorted { ($0.lastMessageAt ?? .distantPast) > ($1.lastMessageAt ?? .distantPast) }
            .compactMap(\.branch)
            .filter { !$0.hasPrefix("halterio/") }
        var branches: [String] = []
        for branch in recentBranches where !branches.contains(branch) { branches.append(branch) }
        if branches.isEmpty { branches = ["main"] }
        let distro = space.deviceId == id ? nil : relayed[space.deviceId].flatMap { $0.isCloudComputer ? nil : $0 }
        return Project(
            id: space.id, name: space.displayName, branches: branches, githubRepo: space.githubRepo,
            computerID: distro?.id, computerName: distro?.name, path: space.path
        )
    }

    var threads: [ThreadSummary] {
        // One project per space, not one per chat (each reads every chat).
        var projectBySpace: [String: Project] = [:]
        return chats.values.compactMap { chat in
            let space = chat.spaceId.flatMap { spaces[$0] }
            let project = space.map { space in
                if let project = projectBySpace[space.id] { return project }
                let project = self.project(space)
                projectBySpace[space.id] = project
                return project
            } ?? .none
            let config = chat.config
            let harness = LiveMapping.harness(config?.harness ?? "claude-code")
            let modelID = config?.model
            let model = ModelChoice(
                harness: harness,
                model: modelID.flatMap { modelLabels[$0] } ?? modelID ?? "Default",
                reasoning: config?.reasoning,
                harnessID: config?.harness, modelID: modelID,
                modelOptions: config?.modelOptions ?? [:]
            )
            let stats = chat.checkoutId.flatMap { diffStats[$0] ?? relayedDiffStats[$0] }
            let pr = chat.checkoutId.flatMap { changeRequests[$0] }
            let transcript = transcripts[chat.id]
            let indicator = LiveMapping.indicator(sessions[chat.id], chat: chat)
            var activity: String?
            let computer = chat.deviceId == id ? nil : cloud.computers.first { $0.deviceID == chat.deviceId }
            if let name = waking[chat.id] ?? computer.flatMap({ $0.state == "starting" ? $0.name : nil }) {
                activity = cloudWakingText(computer: name)
            } else if indicator == .working, let entries = transcript?.entries, let line = LiveMapping.activity(entries) {
                activity = "\(line.verb.rawValue) \(line.subject)"
            }
            let waitingOnComputer = waking[chat.id] != nil
            return ThreadSummary(
                id: chat.id,
                hostID: id,
                project: project,
                title: chat.title.isEmpty ? (chat.lastMessagePreview.flatMap { previewWords($0).kickoff ? nil : Workspace.title(for: $0) } ?? "New session") : chat.title,
                branch: chat.branch,
                additions: stats?.additions ?? 0,
                deletions: stats?.deletions ?? 0,
                model: model,
                access: LiveMapping.access(sandbox: config?.sandbox ?? "workspace-write"),
                indicator: waitingOnComputer ? .working : indicator,
                activity: activity,
                updatedAt: chat.lastMessageAt ?? chat.createdAt ?? .distantPast,
                pending: indicator == .awaitingInput ? transcript.flatMap { LiveMapping.pendingRequest($0.entries, harness: harness) } : nil,
                pullRequest: pr?.number,
                pullRequestURL: pr?.url,
                archived: chat.archived,
                parentID: chat.parentChatId,
                continuedFrom: chat.continuedFrom,
                continuedTo: chat.continuedTo,
                computerID: chat.deviceId == id ? nil : chat.deviceId,
                computerName: computer?.name ?? relayed[chat.deviceId].map { device in
                    // "Ubuntu (WSL) on Gaming PC": every Windows computer may have one (W7c).
                    device.isCloudComputer ? device.name : relayedDeviceName(deviceName: device.name, hostName: hostName)
                },
                onCloudComputer: cloudComputerID != nil || computer != nil || relayed[chat.deviceId]?.isCloudComputer == true,
                // A hand-off reads "From <title>: …" (H16).
                preview: chat.lastMessagePreview.map { previewWords($0).handoff ?? $0 },
                rawTitle: chat.title,
                saved: !savedUntil.isEmpty
            )
        }
    }

    var pullRequestListings: [PullRequestListing] {
        var seen = Set<String>()
        return chats.values.compactMap { chat in
            guard let pr = chat.checkoutId.flatMap({ changeRequests[$0] }), seen.insert(pr.url).inserted else { return nil }
            return PullRequestListing(url: pr.url, hostID: id, number: pr.number, title: pr.title, updatedAt: chat.lastMessageAt ?? .distantPast)
        }
    }

    // MARK: Actions

    func call(_ method: String, _ params: [String: Any?]) async throws -> String {
        guard let link else { throw WorkspaceError.offline(host.name) }
        do {
            return try await link.call(method: method, params: Wire.json(params))
        } catch let error as LinkError {
            throw LiveError(Self.describe(error))
        }
    }

    /// `target`: the device the chat runs on when the host can't know it yet
    /// (a Cloud session just placed); otherwise the host routes by chat id.
    @discardableResult
    func command(chatID: String, _ payload: [String: Any], target: String? = nil) async -> Bool {
        guard let link else {
            self.error = WorkspaceError.offline(host.name).localizedDescription
            backend?.scheduleRebuild()
            return false
        }
        do {
            // Signed with this phone's key, so the chat's host can check it
            // came from here (one-connection-model.md §5.2). Without the
            // Keychain the command goes unsigned, as from an older app.
            let params = Wire.json(["chatId": chatID, "command": payload, "targetDeviceId": target])
            let sealed = (try? sealQueueCommand(
                privateKey: LinkIdentity.privateKey(),
                signingSeed: LinkIdentity.signingSeed(),
                params: params
            )) ?? params
            _ = try await link.call(method: "QueueCommand", params: sealed)
            return true
        } catch let error as LinkError {
            self.error = LiveError(Self.describe(error)).localizedDescription
            backend?.scheduleRebuild()
            return false
        } catch {
            self.error = error.localizedDescription
            backend?.scheduleRebuild()
            return false
        }
    }

    func send(_ text: String, chatID: String, steer: Bool, thread: ThreadSummary?) async {
        // A write to a session on an asleep Cloud computer wakes it (the
        // host starts it); say so on the row meanwhile.
        if let computer = cloudComputer(ofChat: chatID), !computer.status.running {
            waking[chatID] = computer.name
            backend?.scheduleRebuild()
            pollCloud()
        }
        defer {
            if waking.removeValue(forKey: chatID) != nil { backend?.scheduleRebuild() }
        }
        let busy = isRunning(chatID)
        if busy && steer {
            await command(chatID: chatID, ["kind": "steer", "prompt": text, "messageId": UUID().uuidString.lowercased()])
        } else if busy {
            _ = try? await call("QueueMessage", ["chatId": chatID, "text": text, "holdForTurnEnd": false])
        } else {
            await run(chatID: chatID, prompt: text, thread: thread, worktree: nil)
        }
    }

    /// Whether the chat's agent is in a turn now.
    func isRunning(_ chatID: String) -> Bool { sessions[chatID]?.status == "working" }

    func run(
        chatID: String, prompt: String, thread: ThreadSummary?, worktree: [String: Any]?,
        target: String? = nil, cwd: String? = nil, attachments: [String] = []
    ) async {
        let chat = chats[chatID]
        let space = (chat?.spaceId ?? thread?.project.id).flatMap { $0.isEmpty ? nil : spaces[$0] }
        var request = Self.runRequest(
            prompt: prompt, model: thread?.model, access: thread?.access, config: chat?.config,
            cwd: cwd ?? chat?.cwd ?? space?.path ?? "~", attachments: attachments
        )
        if let worktree { request["worktree"] = worktree }
        await command(chatID: chatID, ["kind": "run", "messageId": UUID().uuidString.lowercased(), "request": request], target: target)
        overrides[chatID] = nil
    }

    @discardableResult
    /// Only answer the request that was displayed, including on the lock screen.
    func respond(chatID: String, decision: Workspace.Decision, requestID: String) async -> Bool {
        guard let entries = transcripts[chatID]?.entries,
              let pending = LiveMapping.pendingRequest(entries, harness: .other),
              pending.id == requestID,
              let answers = pending.answers(for: decision), !answers.isEmpty else { return false }
        return await command(chatID: chatID, [
            "kind": "respondInput",
            "requestId": pending.id,
            "answers": answers.map { ["questionId": $0.questionID, "labels": $0.labels] as [String: Any] },
        ])
    }

    /// A session on GitHub repository `repo` on this Cloud computer, which
    /// the phone reaches itself: what a desktop does for it (the engine's
    /// `computer_checkout`). Clone it once (GitHub access comes from the
    /// vault through the computer's own identity), fetch, make it a project
    /// there, then run in a fresh worktree from GitHub's default branch.
    func createFromGithub(
        id: String, repo: GithubRepo, model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment] = []
    ) async {
        let config = Self.chatConfig(model, access: access)
        let space: WireSpace
        do {
            space = try await githubCheckout(repo.fullName)
            _ = try await call("Mutate", ["op": "createChat", "chatId": id, "spaceId": space.id, "config": config])
        } catch {
            placeholders[id]?.indicator = .errored
            placeholders[id]?.activity = "Couldn’t open \(repo.fullName): \(error.localizedDescription)"
            backend?.scheduleRebuild()
            return
        }
        placeholders[id]?.project = Project(id: space.id, name: space.displayName, branches: [repo.defaultBranch], githubRepo: repo.fullName)
        placeholders[id]?.activity = "Starting…"
        backend?.scheduleRebuild()
        let worktree: [String: Any] = ["repoPath": space.path, "base": "origin/\(repo.defaultBranch)", "spaceId": space.id]
        guard let paths = await uploadFirst(attachments, chatID: id, target: nil) else { return }
        await run(chatID: id, prompt: prompt, thread: placeholders[id], worktree: worktree, cwd: space.path, attachments: paths)
    }

    /// A Cloud computer gets GitHub access only to the repositories a
    /// person's app named (C-02), so that goes to Halterio before a clone
    /// there. Best effort: what is missing shows in the computer's own
    /// answer. Nothing for a computer of the person's own.
    func allowCloudRepo(_ url: String) async {
        guard let computer = cloudComputerID, let account = backend?.account else { return }
        try? await account.allowCloudRepo(id: computer, url: url)
    }

    /// The computer's project for `repo`: the one it has, else a fresh clone.
    private func githubCheckout(_ repo: String) async throws -> WireSpace {
        let known = { [self] (matches: (WireSpace) -> Bool) in
            spaces.values.filter { !$0.deleted && $0.deviceId == id && matches($0) }.min { $0.id < $1.id }
        }
        let url = "https://github.com/\(repo).git"
        await allowCloudRepo(url)
        var path = known { $0.githubRepo?.lowercased() == repo.lowercased() }?.path
        if path == nil {
            let json = try await call("CloneRepo", [
                "url": url, "targetDeviceId": id,
                // `acme/app` beside `me/app`, not refused.
                "ownerFallback": true,
            ])
            guard let object = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any],
                  let cloned = object["path"] as? String else { throw LiveError("The computer answered the clone oddly.") }
            path = cloned
        }
        guard let path else { throw LiveError("The computer answered the clone oddly.") }
        // The worktree then starts from what the clone had.
        _ = try? await call("FetchAll", ["repoPath": path, "targetDeviceId": id])
        if let space = known({ $0.path == path }) { return space }
        let minted = UUID().uuidString.lowercased()
        _ = try await call("Mutate", ["op": "createSpace", "spaceId": minted, "deviceId": id, "path": path, "gitDetected": true])
        // A project already at that path keeps its id: use the row the
        // computer shows once it does.
        for _ in 0 ..< 50 {
            if let space = known({ $0.path == path }) { return space }
            try? await Task.sleep(for: .milliseconds(200))
        }
        return WireSpace(id: minted, deviceId: id, path: path, githubRepo: repo)
    }

    /// `createChat` in a project, or project-less (`deviceId` only: the host
    /// runs it in `~`), then the first run.
    func create(
        id: String, spaceID: String?, branch: String, newWorktree: Bool, model: ModelChoice, access: AccessMode, prompt: String,
        attachments: [ComposerAttachment] = []
    ) async {
        let config = Self.chatConfig(model, access: access)
        do {
            if let spaceID {
                _ = try await call("Mutate", [
                    "op": "createChat", "chatId": id, "spaceId": spaceID, "config": config,
                    "branch": newWorktree ? nil : branch,
                ])
            } else {
                _ = try await call("Mutate", ["op": "createChat", "chatId": id, "deviceId": self.id, "config": config])
            }
        } catch {
            placeholders[id]?.indicator = .errored
            placeholders[id]?.activity = error.localizedDescription
            backend?.scheduleRebuild()
            return
        }
        let space = spaceID.flatMap { spaces[$0] }
        let worktree: [String: Any]? = newWorktree && space != nil ? ["repoPath": space!.path, "base": branch, "spaceId": spaceID!] : nil
        let placeholder = placeholders[id]
        // A distro's project (W7c): name the distro, as the Cloud placement
        // does, since the host may not have the new chat's row from it yet.
        guard let paths = await uploadFirst(attachments, chatID: id, target: placeholder?.computerID) else { return }
        await run(chatID: id, prompt: prompt, thread: placeholder, worktree: worktree, target: placeholder?.computerID, attachments: paths)
    }
}

struct LiveError: LocalizedError {
    var message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

/// Bridges a UniFFI stream (called on a link thread) to the main actor, in
/// order: transcript deltas only make sense applied one after another.
/// A watch whose frames decode off the main thread: JSON → `Item` on a
/// background task, then one hop to the main actor for every frame that
/// arrived meanwhile, in order. A frame that doesn't decode is skipped.
final class DecodedStreamBridge<Item: Decodable & Sendable>: StreamListener, @unchecked Sendable {
    private let lock = NSLock()
    private var pending: [String] = []
    private var draining = false
    private let deliver: @MainActor @Sendable ([Item]) -> Void

    init(_ deliver: @escaping @MainActor @Sendable ([Item]) -> Void) {
        self.deliver = deliver
    }

    func onItem(json: String) {
        lock.lock()
        pending.append(json)
        let start = !draining
        draining = true
        lock.unlock()
        guard start else { return }
        Task.detached(priority: .userInitiated) { await self.drain() }
    }

    func onEnd(error: String?) {}

    /// What arrived since the last batch; empty ends the drain.
    private func take() -> [String] {
        lock.lock()
        defer { lock.unlock() }
        let batch = pending
        pending = []
        if batch.isEmpty { draining = false }
        return batch
    }

    private func drain() async {
        while true {
            let batch = take()
            if batch.isEmpty { return }
            let items = batch.compactMap { try? Wire.decode(Item.self, $0) }
            if !items.isEmpty { await deliver(items) }
        }
    }
}

final class StreamBridge: StreamListener, @unchecked Sendable {
    private let continuation: AsyncStream<String>.Continuation
    private let consumer: Task<Void, Never>

    init(_ onItem: @escaping @MainActor (String) -> Void) {
        let (stream, continuation) = AsyncStream<String>.makeStream(bufferingPolicy: .unbounded)
        self.continuation = continuation
        consumer = Task { @MainActor in
            for await json in stream { onItem(json) }
        }
    }

    deinit {
        continuation.finish()
    }

    func onItem(json: String) {
        continuation.yield(json)
    }

    func onEnd(error: String?) {
        continuation.finish()
    }
}
