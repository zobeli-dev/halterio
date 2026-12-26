import Foundation

// The composer's calls (docs/design/mobile-app.md §4.2 Composer): files
// uploaded to the session's computer (`UploadChunk` / `UploadCommit`), read
// back for the transcript (`ReadAttachmentChunk`), and the "/" list
// (`ListCommands`, `ListSkills`). Ports of the web app's `files.ts`,
// `session.ts` and `catalog.ts`.

extension LiveBackend {
    func sent(_ text: String, attachments: [ComposerAttachment], threadID: String, queue: Bool, in workspace: Workspace) async throws -> [String] {
        guard let connection = connection(forThread: threadID) else { throw WorkspaceError.notFound }
        let thread = workspace.thread(threadID)
        return try await connection.send(text, attachments: attachments, chatID: threadID, thread: thread, queue: queue) { fraction in
            workspace.uploads[threadID] = fraction
        }
    }

    func readAttachment(path: String, threadID: String, in workspace: Workspace) async throws -> Data {
        guard let connection = connection(forThread: threadID) else { throw WorkspaceError.notFound }
        return try await connection.readAttachment(path, chatID: threadID)
    }

    func slashCommands(hostID: String, harness: String, threadID: String?, spaceID: String?, in workspace: Workspace) async throws -> [SlashRow] {
        let connection = threadID.flatMap { connection(forThread: $0) } ?? connection(hostID)
        guard let connection else { throw WorkspaceError.notFound }
        return try await connection.slashRows(harness: harness, chatID: threadID, spaceID: spaceID)
    }
}

extension HostConnection {
    /// The capability a computer needs to queue a message with files.
    static let queueAttachmentsCapability = "message-queue-attachments-v1"

    /// A `createChat` config: the agent, model, effort, model options and access.
    nonisolated static func chatConfig(_ model: ModelChoice, access: AccessMode) -> [String: Any] {
        let (sandbox, _) = LiveMapping.sandbox(access)
        var config: [String: Any] = ["harness": model.wireHarness, "sandbox": sandbox, "modelOptions": model.modelOptions]
        config["model"] = model.modelID
        config["reasoning"] = model.wireReasoning
        return config
    }

    /// A `run` command's request: the phone's model, effort and options
    /// when it has them (a session's own come back in `model`), else the
    /// session's config; the prompt with the files' trailer.
    nonisolated static func runRequest(
        prompt: String, model: ModelChoice?, access: AccessMode?, config: WireChatConfig?, cwd: String, attachments: [String]
    ) -> [String: Any] {
        let access = access ?? LiveMapping.access(sandbox: config?.sandbox ?? "workspace-write")
        let (sandbox, autoApprove) = LiveMapping.sandbox(access)
        var request: [String: Any] = [
            "prompt": Attachments.withAttachments(prompt, paths: attachments),
            "harness": model?.wireHarness ?? config?.harness ?? "claude-code",
            // Fast mode, ultracode, the context window: dropped here before,
            // so a phone's send ran without them.
            "modelOptions": model?.modelOptions ?? config?.modelOptions ?? [:],
            "cwd": cwd,
            "sandbox": sandbox,
            "autoApprove": autoApprove,
        ]
        request["model"] = model?.modelID ?? config?.model
        request["reasoning"] = model?.wireReasoning ?? config?.reasoning
        if !attachments.isEmpty { request["attachments"] = attachments }
        return request
    }

    /// Why a message with files can't be queued on this chat's computer
    /// now; nil when it can. A computer the phone knows nothing about is
    /// taken at its word, as on the web.
    func queueAttachmentsBlocked(chatID: String) -> String? {
        let devices = [id] + [target(ofChat: chatID)].compactMap { $0 }
        for device in devices {
            if let capabilities = capabilities[device], !capabilities.contains(Self.queueAttachmentsCapability) {
                return "Halterio on \(host.name) can’t queue files yet. Send them when the agent finishes, or update Halterio there."
            }
        }
        return nil
    }

    /// Upload, then run the message with the files' paths, or queue it with
    /// them while a turn runs (`QueueMessage {attachments}`). The paths.
    func send(
        _ text: String, attachments: [ComposerAttachment], chatID: String, thread: ThreadSummary?, queue: Bool,
        progress: @escaping @MainActor (Double) -> Void
    ) async throws -> [String] {
        let busy = queue || isRunning(chatID)
        if busy, let blocked = queueAttachmentsBlocked(chatID: chatID) { throw LiveError(blocked) }
        let paths = try await upload(attachments, target: target(ofChat: chatID), progress: progress)
        if busy {
            // The computer writes the trailer itself when it sends the row.
            _ = try await call("QueueMessage", ["chatId": chatID, "text": text, "attachments": paths, "holdForTurnEnd": false])
        } else {
            await run(chatID: chatID, prompt: text, thread: thread, worktree: nil, attachments: paths)
        }
        return paths
    }

    /// The first message's files for a session just created: uploaded to
    /// the device it runs on. nil when that failed, which the session's row
    /// then says.
    func uploadFirst(_ attachments: [ComposerAttachment], chatID: String, target: String?) async -> [String]? {
        guard !attachments.isEmpty else { return [] }
        do {
            return try await upload(attachments, target: target) { _ in }
        } catch {
            placeholders[chatID]?.indicator = .errored
            placeholders[chatID]?.activity = "Couldn’t send the files. \(error.localizedDescription)"
            backend?.scheduleRebuild()
            return nil
        }
    }

    /// `UploadChunk` × n per file (three in flight, each tried up to three
    /// times on a connection error), then `UploadCommit`: the paths on the
    /// device that runs the session (`target`, when the host relays it).
    func upload(
        _ attachments: [ComposerAttachment], target: String?, progress: @escaping @MainActor (Double) -> Void
    ) async throws -> [String] {
        guard let link else { throw WorkspaceError.offline(host.name) }
        let total = attachments.reduce(0) { $0 + Attachments.chunkCount(size: $1.size) }
        var done = 0
        var paths: [String] = []
        progress(0)
        do {
            for attachment in attachments {
                if let problem = Attachments.problem(name: attachment.name, size: attachment.size) { throw LiveError(problem) }
                let uploadID = UUID().uuidString.lowercased()
                let count = Attachments.chunkCount(size: attachment.size)
                try await withThrowingTaskGroup(of: Void.self) { group in
                    var next = 0
                    while next < min(Attachments.window, count) {
                        let params = Self.chunkParams(attachment.data, uploadID: uploadID, seq: next, target: target)
                        group.addTask { try await Self.uploadChunk(link, params: params) }
                        next += 1
                    }
                    while try await group.next() != nil {
                        done += 1
                        progress(Double(done) / Double(max(total, 1)))
                        if next < count {
                            let params = Self.chunkParams(attachment.data, uploadID: uploadID, seq: next, target: target)
                            group.addTask { try await Self.uploadChunk(link, params: params) }
                            next += 1
                        }
                    }
                }
                let reply = try await link.call(
                    method: "UploadCommit",
                    params: Wire.json(["uploadId": uploadID, "fileName": attachment.name, "targetDeviceId": target])
                )
                guard let object = (try? JSONSerialization.jsonObject(with: Data(reply.utf8))) as? [String: Any],
                      let path = object["path"] as? String else { throw LiveError("The computer answered the upload oddly.") }
                paths.append(path)
            }
        } catch let error as LinkError {
            throw LiveError(Self.describe(error))
        }
        return paths
    }

    private static func chunkParams(_ data: Data, uploadID: String, seq: Int, target: String?) -> String {
        Wire.json([
            "uploadId": uploadID, "seq": seq, "data": Attachments.chunk(data, seq: seq).base64EncodedString(),
            "targetDeviceId": target,
        ])
    }

    private nonisolated static func uploadChunk(_ link: Link, params: String) async throws {
        var attempt = 1
        while true {
            do {
                _ = try await link.call(method: "UploadChunk", params: params)
                return
            } catch let error as LinkError {
                guard attempt < Attachments.attempts, isConnectionError(error) else { throw error }
                try await Task.sleep(for: .milliseconds(50 * attempt))
                attempt += 1
            }
        }
    }

    private nonisolated static func isConnectionError(_ error: LinkError) -> Bool {
        switch error {
        case .Unreachable, .Closed, .Failed: true
        default: false
        }
    }

    /// `ReadAttachmentChunk` from offset 0 until `done`, on the device that
    /// runs the session.
    func readAttachment(_ path: String, chatID: String) async throws -> Data {
        var data = Data()
        var offset = 0
        let target = target(ofChat: chatID)
        for _ in 0 ..< 1000 {
            let json = try await call("ReadAttachmentChunk", ["path": path, "offset": offset, "targetDeviceId": target])
            let chunk = try Wire.decode(WireAttachmentChunk.self, json)
            guard let bytes = Data(base64Encoded: chunk.data) else { throw LiveError("The computer sent the file oddly.") }
            data.append(bytes)
            guard chunk.done != true, let next = chunk.nextOffset, next > offset else { return data }
            offset = next
        }
        throw LiveError("That file is too large to show here.")
    }

    /// The "/" list: the agent's commands, then its skills that run as one.
    /// For a session, where it runs (`chatId`, and its device when the host
    /// relays it); on New session, the project (`spaceId`).
    func slashRows(harness: String, chatID: String?, spaceID: String?) async throws -> [SlashRow] {
        // A WSL distro's project is answered by the distro (W7c).
        let spaceDevice = spaceID.flatMap { spaces[$0]?.deviceId }.flatMap { $0 == id ? nil : $0 }
        let target = chatID.map { target(ofChat: $0) } ?? spaceDevice
        let params: [String: Any?] = ["harness": harness, "chatId": chatID, "spaceId": chatID == nil ? spaceID : nil, "targetDeviceId": target]
        let commands = try Wire.decode([WireSlashCommand].self, try await call("ListCommands", params))
        let skills = (try? Wire.decode([WireSkill].self, try await call("ListSkills", params))) ?? []
        return SlashCommands.rows(commands: commands, skills: skills)
    }
}
