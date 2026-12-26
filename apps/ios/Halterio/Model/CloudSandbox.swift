import Foundation
import Observation

// Cloud sandboxes on the phone (docs/design/cloud-sandboxes.md §10): a session's
// agent runs builds, tests and servers on a short-lived Cloud machine of the
// session's own. The phone shows what each sandbox does, follows a run's output,
// and stops or deletes what shouldn't run. The words and rules are
// `crates/mobile-link`'s (`sandboxLine`, `matchSandboxRuns`, `cloudSandboxPicture`,
// …), shared with Android and written from the web app's.
//
// Where things come from:
// - A session's record: the `cloud-sandbox:<chatId>` preferences rows, which each
//   computer publishes on `WatchSidebarPreferences` as `cloudSandboxes`.
// - Its runs, output, held changes, Stop and Delete: the session's host
//   (`CloudSandboxRuns`, … through the connection its calls go to).
// - The account's sandboxes, and Start/Stop/Delete while a host is asleep: the
//   edge, for a phone signed in to Halterio.

/// What the phone knows of sandboxes.
struct SandboxStore: Equatable {
    /// Each session's record, by session id: its first sandbox, the others
    /// it added by name in `others`.
    var records: [String: SandboxRecord] = [:]
    /// The account's sandboxes from the edge: nil signed out or not read yet.
    var account: AccountSandboxes?
    /// The host's answer for one of a session's sandboxes (`CloudSandboxRuns`),
    /// read while its sheet shows, by `sandboxDetailKey` (the session's id for
    /// its first, `<id>~<name>` for a named one).
    var details: [String: SandboxDetail] = [:]
    /// Computers' sandbox switches, by device id.
    var settings: [String: SandboxSettings] = [:]
    /// An action under way, by sandbox key (as `details`), run id or edge id:
    /// "Stopping…".
    var busy: [String: String] = [:]
    /// What the last action said went wrong, by the same keys.
    var errors: [String: String] = [:]
}

/// A session's sandbox as its host last answered.
struct SandboxDetail: Equatable {
    var runs: SandboxRuns?
    var loading = false
    /// The host couldn't be asked: asleep or offline.
    var unreachable = false
    var error: String?
}

/// The edge's three calls on a sandbox; they work while its host sleeps.
enum SandboxEdgeAction: Sendable {
    case start, stop, delete
}

/// A live `WatchCloudSandboxRun`; `cancel` ends it.
final class SandboxWatch {
    private let onCancel: () -> Void
    init(cancel: @escaping () -> Void) { onCancel = cancel }
    func cancel() { onCancel() }
    deinit { onCancel() }
}

/// The calls behind the sandbox screens. Live: the session's host and the edge;
/// the demo scripts them.
@MainActor
protocol SandboxBackend: AnyObject {
    /// `sandbox`: one the session added by name; nil asks for its first (and
    /// lists the named ones beside it).
    func sandboxRuns(threadID: String, sandbox: String?, in workspace: Workspace) async throws -> SandboxRuns
    /// A page of a run's output; `fromEnd` reads the last `limit` bytes (the
    /// answer's `offset` says where they start).
    func sandboxOutput(threadID: String, runID: String, offset: UInt64, limit: UInt64, fromEnd: Bool, in workspace: Workspace) async throws -> SandboxOutputPage
    func watchSandboxRun(
        threadID: String, runID: String, offset: UInt64, in workspace: Workspace,
        onItem: @escaping @MainActor (SandboxWatchItem) -> Void, onDown: @escaping @MainActor (String?) -> Void
    ) -> SandboxWatch
    func stopSandboxRun(threadID: String, runID: String, in workspace: Workspace) async throws -> SandboxRunInfo
    func sandboxPatch(threadID: String, sandbox: String?, apply: Bool, in workspace: Workspace) async throws
    func releaseSandbox(threadID: String, sandbox: String?, delete: Bool, in workspace: Workspace) async throws
    func sandboxSettings(deviceID: String, in workspace: Workspace) async throws -> SandboxSettings
    func setSandboxSettings(deviceID: String, enabled: Bool, in workspace: Workspace) async throws -> SandboxSettings
    func accountSandbox(_ action: SandboxEdgeAction, id: String, in workspace: Workspace) async throws
    func refreshAccountSandboxes(in workspace: Workspace) async
}

/// A `sandbox_run` (or another sandbox tool) in the transcript: what the line
/// says, and what it is matched on (§10.6).
struct SandboxToolLine: Sendable, Hashable {
    var tool: SandboxToolKind
    /// The command, "status", "expose port 3000".
    var detail: String
    /// A `sandbox_run`'s command.
    var command: String?
    /// The message it is in, and when that message was made (ms).
    var messageID: String
    var createdAt: Int64
    /// The part's `isError`.
    var failed: Bool
    /// The part's own key: `messageID/partID`.
    var key: String
    /// The sandbox the call names (`sandbox`): nil for the session's first.
    var sandbox: String? = nil
}

extension Workspace {
    // MARK: Reads

    /// A session's record, all of its sandboxes: per sandbox the host's fresh
    /// answer when it is newer than the synced row (`sandboxSession`).
    func sandboxRecord(_ threadID: String) -> SandboxRecord? {
        let named = "\(threadID)~"
        let fresh = sandbox.details
            .filter { $0.key == threadID || $0.key.hasPrefix(named) }
            .sorted { $0.key < $1.key }
            .compactMap(\.value.runs?.sandbox)
        if fresh.isEmpty { return sandbox.records[threadID] }
        return sandboxSession(synced: sandbox.records[threadID], fresh: fresh)
    }

    /// One of a session's sandboxes: the one named `name` (nil: its first),
    /// else the top one. Its own `name` says which it is.
    func sandboxShown(_ threadID: String, _ name: String?) -> SandboxRecord? {
        sandboxRecord(threadID).map { sandboxPick(record: $0, name: name) }
    }

    /// Where what the host said of one sandbox is kept (`details`, `busy`,
    /// `errors`).
    func sandboxKey(_ threadID: String, _ name: String?) -> String {
        sandboxDetailKey(sessionId: threadID, name: name)
    }

    /// The phone's scopes on the computer a session's calls go to.
    func sandboxScopes(_ threadID: String) -> [Scope] {
        guard let thread = thread(threadID) else { return [] }
        return host(thread.hostID)?.scopes ?? []
    }

    /// The computer a session's host calls go to can be asked now.
    func sandboxHostReachable(_ threadID: String) -> Bool {
        guard let thread = thread(threadID), let host = host(thread.hostID), host.link.isOnline else { return false }
        if let computer = cloudComputer(of: thread) { return computer.status.running }
        return true
    }

    /// The name of the computer that owns a session's sandbox, for "Studio is
    /// asleep" and the scope line.
    func sandboxHostName(_ threadID: String) -> String {
        guard let thread = thread(threadID) else { return "its computer" }
        return placeName(of: thread) ?? "its computer"
    }

    /// The edge's view of one of a session's sandboxes, when signed in.
    func edgeSandbox(_ threadID: String, sandbox name: String? = nil) -> EdgeSandbox? {
        guard let list = sandbox.account, list.available else { return nil }
        if let id = sandboxShown(threadID, name)?.sandboxId, let edge = list.sandboxes.first(where: { $0.id == id }) { return edge }
        return list.sandboxes.first { $0.sessionId == threadID && $0.name == name }
    }

    /// The edge's view of a sandbox by id.
    func edgeSandbox(id: String) -> EdgeSandbox? {
        sandbox.account?.sandboxes.first { $0.id == id }
    }

    /// One sandbox's runs to list (nil: the session's first): the host's when
    /// it answered, else the record's own.
    func sandboxRunRows(_ threadID: String, sandbox name: String? = nil) -> [SandboxRunInfo] {
        sandboxOrderRuns(runs: sandbox.details[sandboxKey(threadID, name)]?.runs?.runs ?? sandboxShown(threadID, name)?.runs ?? [])
    }

    /// A run of any of the session's sandboxes, and which sandbox ran it.
    func sandboxRun(_ threadID: String, runID: String) -> (run: SandboxRunInfo, sandbox: String?)? {
        guard let record = sandboxRecord(threadID) else { return nil }
        for one in sandboxAll(record: record) {
            if let run = sandboxRunRows(threadID, sandbox: one.name).first(where: { $0.id == runID }) { return (run, one.name) }
        }
        return nil
    }

    /// Which run each `sandbox_run` line of a session's transcript is, by the
    /// line's key (the web's rule, `matchSandboxRuns`).
    func sandboxMatches(_ threadID: String) -> [String: SandboxRunInfo] {
        guard let record = sandboxRecord(threadID) else { return [:] }
        var calls: [String: (createdAt: Int64, calls: [SandboxCall])] = [:]
        var order: [String] = []
        for entry in transcripts[threadID] ?? [] {
            guard case let .tools(_, lines) = entry else { continue }
            for line in lines {
                guard let tool = line.sandbox, tool.tool == .run, let command = tool.command else { continue }
                if calls[tool.messageID] == nil { order.append(tool.messageID) }
                calls[tool.messageID, default: (tool.createdAt, [])].calls.append(
                    SandboxCall(id: tool.key, command: command, failed: tool.failed, sandbox: tool.sandbox)
                )
            }
        }
        var out: [String: SandboxRunInfo] = [:]
        for message in order {
            guard let group = calls[message] else { continue }
            // Each call in the runs of the sandbox it names.
            for match in matchSessionSandboxRuns(createdAt: group.createdAt, calls: group.calls, record: record) {
                out[match.id] = match.run
            }
        }
        return out
    }

    /// The Computers tab's picture: each computer's agents and their
    /// sandboxes, then the sandboxes no listed session owns.
    func cloudSandboxPicture(now: Date) -> CloudSandboxPicture {
        let cloudDevices = Set(hosts.filter(\.isCloudComputer).map(\.id))
            .union(cloudStates.values.flatMap(\.computers).compactMap(\.deviceID))
            .union(accountCloud?.computers.compactMap(\.deviceID) ?? [])
        let sessions = threads.filter { $0.parentID == nil || sandbox.records[$0.id] != nil }.map { thread in
            CloudAgentSession(
                id: thread.id, title: thread.title,
                agent: "\(thread.model.harness.name) · \(thread.model.model)",
                deviceId: thread.computerID ?? thread.hostID,
                deviceName: placeName(of: thread),
                activity: Self.activity(thread.indicator),
                workingSince: nil,
                updatedAt: Int64(thread.updatedAt.timeIntervalSince1970 * 1000),
                settled: thread.archived
            )
        }
        // A computer has a page here when the phone reaches it: its own, or
        // one a paired computer relays (its sessions open from Sessions).
        let openable = hosts.map(\.id)
        return Halterio.cloudSandboxPicture(
            sessions: sessions, cloudDeviceIds: Array(cloudDevices), openableDeviceIds: openable,
            records: Array(sandbox.records.values), account: sandbox.account,
            nowMs: Int64(now.timeIntervalSince1970 * 1000)
        )
    }

    private static func activity(_ indicator: ChatIndicator) -> AgentActivity {
        switch indicator {
        case .working: .working
        case .awaitingInput: .waitingOnYou
        case .errored: .errored
        case .idle, .completed: .done
        }
    }

    private var sandboxBackend: (any SandboxBackend)? { backend as? any SandboxBackend }

    // MARK: Actions

    /// Ask the session's host for one of its sandboxes and its runs (nil:
    /// the first, with the named ones beside it). A host that can't be asked
    /// keeps the last known state.
    func loadSandbox(_ threadID: String, sandbox name: String? = nil) async {
        guard let backend = sandboxBackend else { return }
        let key = sandboxKey(threadID, name)
        sandbox.details[key, default: SandboxDetail()].loading = true
        do {
            let runs = try await backend.sandboxRuns(threadID: threadID, sandbox: name, in: self)
            sandbox.details[key] = SandboxDetail(runs: runs)
        } catch {
            var detail = sandbox.details[key] ?? SandboxDetail()
            detail.loading = false
            detail.unreachable = !sandboxHostReachable(threadID)
            detail.error = detail.unreachable ? nil : "Couldn’t load the sandbox’s runs. \(error.localizedDescription)"
            sandbox.details[key] = detail
        }
    }

    /// Stop one of the session's sandboxes now (it wakes on the next run):
    /// through its host, or the edge while the host sleeps.
    func stopSandbox(_ threadID: String, sandbox name: String? = nil) async {
        await sandboxAction(threadID, name, busy: "Stopping…", failure: "Couldn’t stop the sandbox.") { backend in
            if self.sandboxHostReachable(threadID), self.sandboxScopes(threadID).contains(.drive) {
                try await backend.releaseSandbox(threadID: threadID, sandbox: name, delete: false, in: self)
            } else if let id = self.sandboxShown(threadID, name)?.sandboxId, self.signedIn {
                try await backend.accountSandbox(.stop, id: id, in: self)
            } else {
                throw LiveError("\(self.sandboxHostName(threadID)) can’t be reached right now.")
            }
        }
    }

    /// Delete one of the session's sandboxes; its build caches go, the
    /// session's files stay.
    func deleteSandbox(_ threadID: String, sandbox name: String? = nil) async {
        await sandboxAction(threadID, name, busy: "Deleting…", failure: "Couldn’t delete the sandbox.") { backend in
            if self.sandboxHostReachable(threadID), self.sandboxScopes(threadID).contains(.drive) {
                try await backend.releaseSandbox(threadID: threadID, sandbox: name, delete: true, in: self)
            } else if let id = self.sandboxShown(threadID, name)?.sandboxId, self.signedIn {
                try await backend.accountSandbox(.delete, id: id, in: self)
            } else {
                throw LiveError("\(self.sandboxHostName(threadID)) can’t be reached right now.")
            }
        }
    }

    /// Apply or drop the changes a run left held in one of the session's
    /// sandboxes.
    func resolveHeldChanges(_ threadID: String, sandbox name: String? = nil, apply: Bool) async {
        await sandboxAction(
            threadID, name, busy: apply ? "Applying…" : "Dropping…",
            failure: apply ? "Couldn’t apply the sandbox’s changes." : "Couldn’t drop the sandbox’s changes."
        ) { backend in
            try await backend.sandboxPatch(threadID: threadID, sandbox: name, apply: apply, in: self)
        }
    }

    /// Stop one run (its whole process group), whichever sandbox runs it.
    func stopSandboxRun(_ threadID: String, runID: String) async {
        let owner = sandboxRun(threadID, runID: runID)?.sandbox
        await sandboxAction(threadID, owner, key: runID, busy: "Stopping…", failure: "Couldn’t stop the run.") { backend in
            _ = try await backend.stopSandboxRun(threadID: threadID, runID: runID, in: self)
        }
    }

    /// Start, stop or delete a sandbox at the edge (the Computers tab).
    func accountSandbox(_ action: SandboxEdgeAction, id: String) async {
        guard let backend = sandboxBackend else { return }
        let (busy, failure) = switch action {
        case .start: ("Starting…", "Couldn’t start the sandbox.")
        case .stop: ("Stopping…", "Couldn’t stop the sandbox.")
        case .delete: ("Deleting…", "Couldn’t delete the sandbox.")
        }
        sandbox.busy[id] = busy
        sandbox.errors[id] = nil
        do {
            try await backend.accountSandbox(action, id: id, in: self)
        } catch {
            sandbox.errors[id] = "\(failure) \(error.localizedDescription)"
        }
        sandbox.busy[id] = nil
        await backend.refreshAccountSandboxes(in: self)
    }

    func refreshAccountSandboxes() async {
        await sandboxBackend?.refreshAccountSandboxes(in: self)
    }

    /// A computer's sandbox switch, read once per screen.
    func loadSandboxSettings(_ deviceID: String) async {
        guard let backend = sandboxBackend else { return }
        if let settings = try? await backend.sandboxSettings(deviceID: deviceID, in: self) {
            sandbox.settings[deviceID] = settings
        }
    }

    func setSandboxesEnabled(_ enabled: Bool, deviceID: String) async {
        guard let backend = sandboxBackend else { return }
        let before = sandbox.settings[deviceID]
        sandbox.settings[deviceID] = SandboxSettings(enabled: enabled, localSessions: before?.localSessions ?? false)
        sandbox.errors[deviceID] = nil
        do {
            sandbox.settings[deviceID] = try await backend.setSandboxSettings(deviceID: deviceID, enabled: enabled, in: self)
        } catch {
            sandbox.settings[deviceID] = before
            sandbox.errors[deviceID] = "Couldn’t change the sandbox setting. \(error.localizedDescription)"
        }
    }

    /// Runs `work` on one of a session's sandboxes with `key` (the sandbox's
    /// own unless given: a run's id) marked busy; a failure is kept under
    /// `key` in words, a scope refusal as where to allow it. Then the sandbox
    /// is read again.
    private func sandboxAction(
        _ threadID: String, _ name: String?, key given: String? = nil, busy: String, failure: String,
        _ work: @escaping @MainActor (any SandboxBackend) async throws -> Void
    ) async {
        guard let backend = sandboxBackend else { return }
        let key = given ?? sandboxKey(threadID, name)
        sandbox.busy[key] = busy
        sandbox.errors[key] = nil
        do {
            try await work(backend)
        } catch {
            let said = error.localizedDescription
            sandbox.errors[key] = sandboxScopeText(error: said, computer: sandboxHostName(threadID)) ?? "\(failure) \(said)"
        }
        sandbox.busy[key] = nil
        await loadSandbox(threadID, sandbox: name)
        if signedIn { await backend.refreshAccountSandboxes(in: self) }
    }
}

/// A run's output as the Output screen holds it: lines between two byte offsets
/// of the host's mirror, grown at the end by the live stream and at the start by
/// "Load earlier output". At most `maxLines` are kept; the oldest go first, so a
/// long log stays light.
@MainActor
@Observable
final class SandboxOutputBuffer {
    static let maxLines = 20_000
    /// A page read from the host's mirror.
    static let page: UInt64 = 64 * 1024

    /// Complete lines, ANSI stripped.
    private(set) var lines: [String] = []
    /// The last line, still open (no newline yet), stripped.
    private(set) var tail = ""
    /// Byte offset of `lines[0]`'s start.
    private(set) var start: UInt64
    /// Byte offset just past the last byte held.
    private(set) var end: UInt64
    /// Lines dropped from the start to stay under `maxLines`.
    private(set) var dropped = 0
    /// Bumped on every change, for scrolling to the end.
    private(set) var version = 0

    @ObservationIgnored private var rawTail = ""
    @ObservationIgnored private var lineBytes: [UInt64] = []

    init(offset: UInt64 = 0) {
        start = offset
        end = offset
    }

    var hasEarlier: Bool { start > 0 }
    var isEmpty: Bool { lines.isEmpty && tail.isEmpty }
    /// Everything held, for Copy.
    var text: String { (lines + (tail.isEmpty ? [] : [tail])).joined(separator: "\n") }

    /// Output from byte `offset`. What is held already is skipped; a gap is
    /// taken as it comes. `next` is where the host says the next output
    /// starts (a watch item's `nextOffset`).
    func append(offset: UInt64, _ data: String, next: UInt64? = nil) {
        guard !data.isEmpty else { return }
        var text = data
        if offset < end {
            let bytes = Array(data.utf8)
            let skip = Int(end - offset)
            guard skip < bytes.count else { return }
            text = String(decoding: bytes[skip...], as: UTF8.self)
        }
        let parts = (rawTail + text).split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        rawTail = parts.last ?? ""
        let complete = parts.dropLast()
        if !complete.isEmpty {
            let stripped = sandboxStripAnsi(text: complete.joined(separator: "\n")).split(separator: "\n", omittingEmptySubsequences: false)
            lines.append(contentsOf: stripped.map(String.init))
            lineBytes.append(contentsOf: complete.map { UInt64($0.utf8.count) + 1 })
        }
        tail = sandboxStripAnsi(text: rawTail)
        if let next, next >= end {
            end = next
        } else {
            end = max(end, offset) + UInt64(text.utf8.count)
        }
        trim()
        version += 1
    }

    /// Earlier output, ending at `start`.
    func prepend(offset: UInt64, _ data: String) {
        guard !data.isEmpty, offset < start else { return }
        let bytes = Array(data.utf8)
        let keep = min(bytes.count, Int(start - offset))
        let text = String(decoding: bytes[..<keep], as: UTF8.self)
        var parts = text.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let head = parts.removeLast()
        let joinedHead = sandboxStripAnsi(text: head)
        if lines.isEmpty {
            tail = joinedHead + tail
            rawTail = head + rawTail
        } else {
            lines[0] = joinedHead + lines[0]
            lineBytes[0] += UInt64(head.utf8.count)
        }
        if !parts.isEmpty {
            let stripped = sandboxStripAnsi(text: parts.joined(separator: "\n")).split(separator: "\n", omittingEmptySubsequences: false)
            lines.insert(contentsOf: stripped.map(String.init), at: 0)
            lineBytes.insert(contentsOf: parts.map { UInt64($0.utf8.count) + 1 }, at: 0)
        }
        start = offset
        version += 1
    }

    private func trim() {
        guard lines.count > Self.maxLines else { return }
        let cut = lines.count - Self.maxLines
        start += lineBytes[..<cut].reduce(0, +)
        lines.removeFirst(cut)
        lineBytes.removeFirst(cut)
        dropped += cut
    }
}
