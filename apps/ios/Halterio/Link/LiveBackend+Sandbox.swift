import Foundation

// Cloud sandboxes in the live backend (docs/design/cloud-sandboxes.md §10.1):
// a session's calls go to the computer its calls already go to, with
// `targetDeviceId` naming the sandbox's host when that is another device (a
// Cloud computer a paired computer relays); the account's list and its Start,
// Stop and Delete go to the edge, which answers while the host sleeps.

extension LiveBackend: SandboxBackend {
    /// The connection a session's sandbox calls go to, and the device they
    /// name.
    private func sandboxRoute(_ threadID: String, in workspace: Workspace) throws -> (HostConnection, String?) {
        guard let connection = connection(forThread: threadID) else {
            throw LiveError("\(workspace.sandboxHostName(threadID)) can’t be reached right now.")
        }
        let host = workspace.sandboxRecord(threadID)?.hostDeviceId
        let target = host.flatMap { $0 == connection.id ? nil : $0 } ?? connection.target(ofChat: threadID)
        return (connection, target)
    }

    private func sandboxCall(_ threadID: String, _ method: String, _ params: [String: Any?], in workspace: Workspace) async throws -> String {
        let (connection, target) = try sandboxRoute(threadID, in: workspace)
        var params = params
        params["chatId"] = threadID
        params["targetDeviceId"] = target
        return try await connection.call(method, params)
    }

    func sandboxRuns(threadID: String, sandbox: String?, in workspace: Workspace) async throws -> SandboxRuns {
        let json = try await sandboxCall(threadID, "CloudSandboxRuns", ["sandbox": sandbox], in: workspace)
        guard let runs = sandboxRunsReply(chatId: threadID, json: json) else {
            throw LiveError("The computer answered without the sandbox.")
        }
        return runs
    }

    func sandboxOutput(threadID: String, runID: String, offset: UInt64, limit: UInt64, fromEnd: Bool, in workspace: Workspace) async throws -> SandboxOutputPage {
        let json = try await sandboxCall(
            threadID, "CloudSandboxOutput",
            ["runId": runID, "offset": offset, "limit": limit, "fromEnd": fromEnd ? true : nil], in: workspace
        )
        guard let page = sandboxOutputPage(json: json, runId: runID, offset: offset) else {
            throw LiveError("The computer answered without the output.")
        }
        return page
    }

    func watchSandboxRun(
        threadID: String, runID: String, offset: UInt64, in workspace: Workspace,
        onItem: @escaping @MainActor (SandboxWatchItem) -> Void, onDown: @escaping @MainActor (String?) -> Void
    ) -> SandboxWatch {
        guard let (connection, target) = try? sandboxRoute(threadID, in: workspace), let link = connection.link else {
            Task { @MainActor in onDown("\(workspace.sandboxHostName(threadID)) can’t be reached.") }
            return SandboxWatch {}
        }
        let state = WatchState()
        let listener = SandboxStreamListener { json in
            guard !state.ended, let item = sandboxWatchItem(json: json) else { return }
            if case .end = item { state.ended = true }
            onItem(item)
        } onEnd: { error in
            if !state.ended { onDown(error) }
        }
        let params = Wire.json(["chatId": threadID, "runId": runID, "offset": offset, "targetDeviceId": target])
        state.task = Task { @MainActor in
            do {
                let made = try await link.subscribe(method: "WatchCloudSandboxRun", params: params, listener: listener)
                if state.cancelled { made.cancel() } else { state.subscription = made }
            } catch let error as LinkError {
                onDown(HostConnection.describe(error))
            } catch {
                onDown(error.localizedDescription)
            }
        }
        return SandboxWatch {
            MainActor.assumeIsolated {
                state.cancelled = true
                state.task?.cancel()
                state.subscription?.cancel()
            }
        }
    }

    func stopSandboxRun(threadID: String, runID: String, in workspace: Workspace) async throws -> SandboxRunInfo {
        let json = try await sandboxCall(threadID, "CloudSandboxStopRun", ["runId": runID], in: workspace)
        guard let run = sandboxRunReply(json: json) else { throw LiveError("The computer answered without the run.") }
        return run
    }

    func sandboxPatch(threadID: String, sandbox: String?, apply: Bool, in workspace: Workspace) async throws {
        _ = try await sandboxCall(threadID, "CloudSandboxPatch", ["action": apply ? "apply" : "drop", "sandbox": sandbox], in: workspace)
    }

    func releaseSandbox(threadID: String, sandbox: String?, delete: Bool, in workspace: Workspace) async throws {
        _ = try await sandboxCall(threadID, "CloudSandboxRelease", ["delete": delete, "sandbox": sandbox], in: workspace)
    }

    /// A computer's switches: asked of the computer itself, or through the
    /// one that relays it.
    private func settingsCall(_ deviceID: String, _ method: String, _ params: [String: Any?]) async throws -> SandboxSettings {
        let direct = connection(deviceID)
        let relay = direct == nil ? connections.values.first { $0.target(ofDevice: deviceID) } : nil
        guard let connection = direct ?? relay else { throw WorkspaceError.notFound }
        var params = params
        if direct == nil { params["targetDeviceId"] = deviceID }
        let json = try await connection.call(method, params)
        guard let settings = Halterio.sandboxSettings(json: json) else { throw LiveError("The computer answered without its settings.") }
        return settings
    }

    func sandboxSettings(deviceID: String, in workspace: Workspace) async throws -> SandboxSettings {
        try await settingsCall(deviceID, "GetCloudSandboxSettings", [:])
    }

    func setSandboxSettings(deviceID: String, enabled: Bool, in workspace: Workspace) async throws -> SandboxSettings {
        try await settingsCall(deviceID, "SetCloudSandboxSettings", ["enabled": enabled])
    }

    func accountSandbox(_ action: SandboxEdgeAction, id: String, in workspace: Workspace) async throws {
        guard let account else { throw LiveError("Sign in to Halterio on this phone to do that.") }
        do {
            switch action {
            case .start: _ = try await account.startCloudSandbox(id: id)
            case .stop: _ = try await account.stopCloudSandbox(id: id)
            case .delete: try await account.deleteCloudSandbox(id: id)
            }
        } catch let error as LinkError {
            throw LiveError(HostConnection.describe(error))
        }
    }

    func refreshAccountSandboxes(in workspace: Workspace) async {
        await refreshAccountSandboxes()
    }

    /// Read the account's sandboxes again. A read that fails keeps what was
    /// known; an edge without sandboxes reads as none.
    func refreshAccountSandboxes() async {
        guard let account, let json = try? await account.cloudSandboxes() else { return }
        guard self.account === account else { return }
        let list = accountSandboxes(json: json)
        if workspace?.sandbox.account != list { workspace?.sandbox.account = list }
    }

    /// Whether the account poll should come back at the busy rate.
    var sandboxesBusy: Bool {
        guard let workspace else { return false }
        return accountSandboxesPollMs(account: workspace.sandbox.account, records: Array(workspace.sandbox.records.values)) <= 3_000
    }
}

/// A live watch's state, on the main actor.
@MainActor
private final class WatchState {
    var ended = false
    var cancelled = false
    var subscription: Subscription?
    var task: Task<Void, Never>?
}

extension HostConnection {
    /// It relays `deviceID` to this phone (a Cloud computer or a WSL distro).
    func target(ofDevice deviceID: String) -> Bool {
        chats.values.contains { $0.deviceId == deviceID }
    }
}

/// A stream's items and its end, on the main actor and in order (one consumer,
/// as `StreamBridge`).
final class SandboxStreamListener: StreamListener, @unchecked Sendable {
    private enum Event { case item(String), end(String?) }
    private let continuation: AsyncStream<Event>.Continuation
    private let consumer: Task<Void, Never>

    init(_ item: @escaping @MainActor (String) -> Void, onEnd end: @escaping @MainActor (String?) -> Void) {
        let (stream, continuation) = AsyncStream<Event>.makeStream(bufferingPolicy: .unbounded)
        self.continuation = continuation
        consumer = Task { @MainActor in
            for await event in stream {
                switch event {
                case let .item(json): item(json)
                case let .end(error): end(error)
                }
            }
        }
    }

    deinit { continuation.finish() }

    func onItem(json: String) { continuation.yield(.item(json)) }

    func onEnd(error: String?) {
        continuation.yield(.end(error))
        continuation.finish()
    }
}
