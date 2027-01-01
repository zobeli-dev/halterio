import Foundation

// Codable mirrors of the engine's RPC payloads, as sampled from a real engine
// (`WatchSpaces`, `WatchChats`, `WatchSessions`, `WatchDocMessages`, …).
// Every field tolerates absence, like the Rust side's `#[serde(default)]`.

struct WireSpace: Decodable, Sendable, Hashable {
    var id: String
    var deviceId: String
    var path: String
    var name: String?
    var githubRepo: String?
    var deleted: Bool

    enum CodingKeys: String, CodingKey { case id, deviceId, path, name, githubRepo, deletedAt }

    init(id: String, deviceId: String, path: String, name: String? = nil, githubRepo: String? = nil, deleted: Bool = false) {
        self.id = id
        self.deviceId = deviceId
        self.path = path
        self.name = name
        self.githubRepo = githubRepo
        self.deleted = deleted
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        deviceId = try c.lenient(.deviceId, "")
        path = try c.lenient(.path, "")
        name = try c.decodeIfPresent(String.self, forKey: .name)
        githubRepo = try c.decodeIfPresent(String.self, forKey: .githubRepo)
        deleted = try c.decodeIfPresent(String.self, forKey: .deletedAt) != nil
    }

    var displayName: String {
        if let name, !name.isEmpty { return name }
        // The computer's path, which may be a Windows one (`D:\Git\app`).
        let last = RemotePath.name(path)
        return last.isEmpty ? path : last
    }
}

struct WireChatConfig: Decodable, Sendable, Hashable {
    var harness: String
    var model: String?
    var reasoning: String?
    var sandbox: String
    /// Option id → choice id; a value that isn't a string is left out.
    var modelOptions: [String: String]

    init(harness: String, model: String?, reasoning: String?, sandbox: String, modelOptions: [String: String] = [:]) {
        self.harness = harness
        self.model = model
        self.reasoning = reasoning
        self.sandbox = sandbox
        self.modelOptions = modelOptions
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        harness = try c.lenient(.harness, "claude-code")
        model = try c.decodeIfPresent(String.self, forKey: .model)
        reasoning = try c.decodeIfPresent(String.self, forKey: .reasoning)
        sandbox = try c.lenient(.sandbox, "workspace-write")
        let options = (try? c.decodeIfPresent([String: LenientString].self, forKey: .modelOptions)) ?? nil
        modelOptions = options?.compactMapValues(\.value) ?? [:]
    }

    enum CodingKeys: String, CodingKey { case harness, model, reasoning, sandbox, modelOptions }
}

/// A JSON value kept only when it is a string.
struct LenientString: Decodable, Sendable, Hashable {
    var value: String?
    init(from decoder: Decoder) throws {
        value = try? decoder.singleValueContainer().decode(String.self)
    }
}

struct WireChat: Decodable, Sendable, Hashable {
    var id: String
    var deviceId: String
    var title: String
    var archived: Bool
    var cwd: String?
    var branch: String?
    var checkoutId: String?
    var config: WireChatConfig?
    var lastMessagePreview: String?
    var lastMessageAt: Date?
    var createdAt: Date?
    var lastSeenAt: Date?
    var spaceId: String?
    var parentChatId: String?
    var continuedFrom: ContinuationLink?
    var continuedTo: ContinuationLink?

    enum CodingKeys: String, CodingKey {
        case id, deviceId, title, archived, cwd, branch, checkoutId, config, lastMessagePreview
        case lastMessageAt, createdAt, lastSeenAt, spaceId, parentChatId
        case continuedFrom, continuedTo
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        deviceId = try c.lenient(.deviceId, "")
        title = try c.lenient(.title, "")
        archived = try c.lenient(.archived, false)
        cwd = try c.decodeIfPresent(String.self, forKey: .cwd)
        branch = try c.decodeIfPresent(String.self, forKey: .branch)
        checkoutId = try c.decodeIfPresent(String.self, forKey: .checkoutId)
        config = try c.decodeIfPresent(WireChatConfig.self, forKey: .config)
        lastMessagePreview = try c.decodeIfPresent(String.self, forKey: .lastMessagePreview)
        lastMessageAt = Wire.date(try c.decodeIfPresent(String.self, forKey: .lastMessageAt))
        createdAt = Wire.date(try c.decodeIfPresent(String.self, forKey: .createdAt))
        lastSeenAt = Wire.date(try c.decodeIfPresent(String.self, forKey: .lastSeenAt))
        spaceId = try c.decodeIfPresent(String.self, forKey: .spaceId)
        parentChatId = try c.decodeIfPresent(String.self, forKey: .parentChatId)
        // A link this build can't read costs the link, not the session.
        continuedFrom = (try? c.decodeIfPresent(WireChatLink.self, forKey: .continuedFrom))?.link
        continuedTo = (try? c.decodeIfPresent(WireChatLink.self, forKey: .continuedTo))?.link
    }
}

/// One end of a continuation (`ChatLink`, crates/proto/src/entities.rs).
struct WireChatLink: Decodable {
    var link: ContinuationLink

    enum CodingKeys: String, CodingKey { case chatId, deviceName, title, at, dismissedAt }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        guard let at = Wire.date(try c.decode(String.self, forKey: .at)) else {
            throw DecodingError.dataCorruptedError(forKey: .at, in: c, debugDescription: "not a date")
        }
        link = ContinuationLink(
            chatId: try c.decode(String.self, forKey: .chatId),
            deviceName: try c.lenient(.deviceName, ""),
            title: try c.lenient(.title, ""),
            atMs: Int64((at.timeIntervalSince1970 * 1000).rounded()),
            dismissed: try c.decodeIfPresent(String.self, forKey: .dismissedAt) != nil
        )
    }
}

struct WireSession: Decodable, Sendable, Hashable {
    var chatId: String
    var deviceId: String
    /// `idle`, `working`, `awaitingInput`, `errored`.
    var status: String
    var updatedAt: Date?
    var lastTurnFinishedAt: Date?

    enum CodingKeys: String, CodingKey { case chatId, deviceId, status, updatedAt, lastTurnOutcome }
    enum OutcomeKeys: String, CodingKey { case finishedAt }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        chatId = try c.decode(String.self, forKey: .chatId)
        deviceId = try c.lenient(.deviceId, "")
        status = try c.lenient(.status, "idle")
        updatedAt = Wire.date(try c.decodeIfPresent(String.self, forKey: .updatedAt))
        if let outcome = try? c.nestedContainer(keyedBy: OutcomeKeys.self, forKey: .lastTurnOutcome) {
            lastTurnFinishedAt = Wire.date(try outcome.decodeIfPresent(String.self, forKey: .finishedAt))
        }
    }
}

struct WireDevice: Decodable, Sendable, Hashable {
    var id: String
    var name: String
    var platform: String
    /// `relayed-device`: the host reaches it for this phone (a WSL distro,
    /// or with `cloud-computer` one of its Cloud computers, MC1).
    var capabilities: [String]
    var lastSeenAt: Date?

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.lenient(.name, "")
        platform = try c.lenient(.platform, "")
        capabilities = try c.lenient(.capabilities, [])
        lastSeenAt = Wire.date(try c.decodeIfPresent(String.self, forKey: .lastSeenAt))
    }

    enum CodingKeys: String, CodingKey { case id, name, platform, capabilities, lastSeenAt }

    var isRelayed: Bool { capabilities.contains("relayed-device") }
    var isCloudComputer: Bool { capabilities.contains("cloud-computer") }
}

/// `CloudComputers` (MC1): the account's Cloud computers, through a paired
/// computer. `available` is false when that computer isn't signed in.
struct WireCloudComputers: Decodable, Sendable, Hashable {
    var computers: [Computer]
    var available: Bool
    /// From Halterio itself: no cloud provider is connected and no Cloud
    /// computer is left, so one the phone still knows is gone.
    var nothingLeft: Bool
    /// From Halterio itself (the signed-in account, MC2): how many an account
    /// may have, at an edge that doesn't say how agents use Cloud
    /// (`readCloudUse`), and the sizes a new one may have.
    var limit: Int
    var machines: [Machine]

    /// It says which Cloud computers the account has, if only that it has
    /// none. An edge without Cloud says nothing about them.
    var saysWhatIsLeft: Bool { available || nothingLeft }

    struct Machine: Decodable, Sendable, Hashable {
        var id: String
        var vcpu: Int
        var memoryGb: Int

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            vcpu = try c.lenient(.vcpu, 0)
            memoryGb = try c.lenient(.memoryGb, 0)
        }

        enum CodingKeys: String, CodingKey { case id, vcpu, memoryGb }
    }

    struct Computer: Decodable, Sendable, Hashable {
        var id: String
        var name: String
        var state: String
        var machine: String
        var deviceId: String?
        var failedAction: String?

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            name = try c.lenient(.name, "Cloud computer")
            state = try c.lenient(.state, "stopped")
            machine = try c.lenient(.machine, "default")
            deviceId = try c.decodeIfPresent(String.self, forKey: .deviceId)
            failedAction = try c.decodeIfPresent(String.self, forKey: .failedAction)
        }

        enum CodingKeys: String, CodingKey { case id, name, state, machine, deviceId, failedAction }

        var model: CloudComputer {
            CloudComputer(id: id, deviceID: deviceId, name: name, machine: machine, state: state, failedAction: failedAction)
        }
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        computers = try c.lenient(.computers, [])
        available = try c.lenient(.available, false)
        nothingLeft = try c.lenient(.nothingLeft, false)
        limit = try c.lenient(.limit, 0)
        machines = try c.lenient(.machines, [])
    }

    enum CodingKeys: String, CodingKey { case computers, available, nothingLeft, limit, machines }
}

/// `AgentAccountsSnapshot` (`ListAgentAccounts` and the sign-in calls'
/// replies): who each agent is signed in as on a computer.
struct WireAgentAccounts: Decodable, Sendable, Hashable {
    var accounts: [Account]

    struct Account: Decodable, Sendable, Hashable {
        var id: String
        var harness: String
        var email: String?
        var displayName: String?
        var planLabel: String?
        var active: Bool

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            harness = try c.lenient(.harness, "")
            email = try? c.decodeIfPresent(String.self, forKey: .email)
            displayName = try? c.decodeIfPresent(String.self, forKey: .displayName)
            planLabel = try? c.decodeIfPresent(String.self, forKey: .planLabel)
            active = try c.lenient(.active, false)
        }

        enum CodingKeys: String, CodingKey { case id, harness, email, displayName, planLabel, active }

        var model: AgentAccountRow {
            AgentAccountRow(
                id: id, harness: LiveMapping.harness(harness),
                label: [email ?? displayName, planLabel].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · "),
                active: active
            )
        }
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        accounts = try c.lenient(.accounts, [])
    }

    enum CodingKeys: String, CodingKey { case accounts }
}

/// `AgentLoginStart`: a sign-in under way on a computer.
struct WireAgentLogin: Decodable, Sendable, Hashable {
    var loginId: String
    var url: String
    var mode: String
    var pasteUrl: String?
    var userCode: String?

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        loginId = try c.decode(String.self, forKey: .loginId)
        url = try c.lenient(.url, "")
        mode = try c.lenient(.mode, "browser")
        pasteUrl = try? c.decodeIfPresent(String.self, forKey: .pasteUrl)
        userCode = try? c.decodeIfPresent(String.self, forKey: .userCode)
    }

    enum CodingKeys: String, CodingKey { case loginId, url, mode, pasteUrl, userCode }

    /// The page to open on the phone. A sign-in that expects a loopback
    /// callback on the computer can't finish in a phone's browser: its
    /// paste page is the one that works from anywhere.
    var page: String { mode == "browser" ? pasteUrl ?? url : url }
}

/// `AgentLoginPoll`.
struct WireAgentLoginPoll: Decodable, Sendable, Hashable {
    var status: String
    var message: String?

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        status = try c.lenient(.status, "pending")
        message = try? c.decodeIfPresent(String.self, forKey: .message)
    }

    enum CodingKeys: String, CodingKey { case status, message }
}

/// `Mutate createChat {cloud: true}`'s reply: where the computer placed the
/// session, and the worktree its first run creates (`CloudChatPlacement`).
struct WireCloudPlacement {
    var deviceId: String
    var cwd: String?
    /// The project it runs in on the Cloud computer; nil when it has none.
    var spaceId: String?
    /// Sent back as is in the first run's `worktree`.
    var worktree: [String: Any]?

    init?(_ json: String) {
        guard let object = (try? JSONSerialization.jsonObject(with: Data(json.utf8))) as? [String: Any],
              let device = object["deviceId"] as? String else { return nil }
        deviceId = device
        cwd = object["cwd"] as? String
        spaceId = object["spaceId"] as? String
        worktree = object["worktree"] as? [String: Any]
    }
}

struct WireDiffStat: Decodable, Sendable, Hashable {
    var checkoutId: String
    var cwd: String
    var additions: Int
    var deletions: Int
}

struct WireHarness: Decodable, Sendable, Hashable {
    var id: String
    var name: String
    var installed: Bool
    var enabled: Bool
    var reasoningLevels: [String]
    /// Holds Read only at the agent level; absent (false) from older engines.
    var enforcesSandbox: Bool

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.lenient(.name, id)
        installed = try c.lenient(.installed, true)
        enabled = try c.lenient(.enabled, true)
        reasoningLevels = try c.lenient(.reasoningLevels, [])
        enforcesSandbox = try c.lenient(.enforcesSandbox, false)
    }

    enum CodingKeys: String, CodingKey { case id, name, installed, enabled, reasoningLevels, enforcesSandbox }
}

struct WireModel: Decodable, Sendable, Hashable {
    var id: String
    var label: String
    var description: String?
    var reasoningLevels: [String]
    var options: [ModelOption]

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        label = try c.lenient(.label, id)
        description = try? c.decodeIfPresent(String.self, forKey: .description)
        reasoningLevels = (try? c.decodeIfPresent([String].self, forKey: .reasoningLevels)) ?? []
        options = (try? c.decodeIfPresent([ModelOption].self, forKey: .options)) ?? []
    }

    enum CodingKeys: String, CodingKey { case id, label, description, reasoningLevels, options }

    var model: CatalogModel {
        CatalogModel(id: id, label: label, description: description, reasoningLevels: reasoningLevels, options: options)
    }
}

/// `ReadAttachmentChunk`'s reply.
struct WireAttachmentChunk: Decodable, Sendable {
    var data: String
    var mimeType: String?
    var nextOffset: Int?
    var done: Bool?
}

/// `CheckoutChangeRequestStatus`: the PR resolved for one checkout.
struct WireCheckoutChangeRequest: Decodable, Sendable, Hashable {
    var checkoutId: String
    var changeRequest: Summary?

    struct Summary: Decodable, Sendable, Hashable {
        var number: Int
        var title: String
        var url: String
    }
}

struct WireCheckoutDiff: Decodable, Sendable {
    var patch: String
    var files: [File]
    var truncated: Bool

    struct File: Decodable, Sendable {
        var path: String
        var additions: Int
        var deletions: Int
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        patch = try c.lenient(.patch, "")
        files = try c.lenient(.files, [])
        truncated = try c.lenient(.truncated, false)
    }

    enum CodingKeys: String, CodingKey { case patch, files, truncated }
}

// MARK: Transcripts (`WatchDocMessages`)

struct WireToolCall: Decodable, Sendable, Hashable {
    var kind: String
    var command: String?
    var path: String?
    var pattern: String?
    var url: String?
    var query: String?
    var server: String?
    var tool: String?
    var name: String?
    /// An MCP call's input: the fields the sandbox tools use
    /// (docs/design/cloud-sandboxes.md §10.6).
    var input: WireToolInput?
}

/// The parts of a tool call's `input` the sandbox lines read. Anything else in
/// it is left alone.
struct WireToolInput: Decodable, Sendable, Hashable {
    var command: String?
    var cwd: String?
    var background: Bool
    var cores: UInt32?
    var port: Int64?
    var run: String?
    var delete: Bool
    /// Which of the session's sandboxes (its name; none: the first).
    var sandbox: String?

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        command = try? c.decodeIfPresent(String.self, forKey: .command)
        cwd = try? c.decodeIfPresent(String.self, forKey: .cwd)
        background = (try? c.decodeIfPresent(Bool.self, forKey: .background)) ?? false
        cores = (try? c.decodeIfPresent(Needs.self, forKey: .needs))?.cores
        port = try? c.decodeIfPresent(Int64.self, forKey: .port)
        run = (try? c.decodeIfPresent(String.self, forKey: .run)) ?? (try? c.decodeIfPresent(String.self, forKey: .runId))
        delete = (try? c.decodeIfPresent(Bool.self, forKey: .delete)) ?? false
        sandbox = try? c.decodeIfPresent(String.self, forKey: .sandbox)
    }

    private struct Needs: Decodable { var cores: UInt32? }
    enum CodingKeys: String, CodingKey { case command, cwd, background, needs, port, run, runId, delete, sandbox }

    var model: SandboxToolInput {
        SandboxToolInput(command: command, cwd: cwd, background: background, cores: cores, port: port, run: run, delete: delete, sandbox: sandbox)
    }
}

struct WireQuestion: Decodable, Sendable, Hashable {
    var id: String
    var header: String
    var question: String
    var options: [String]
    var multiSelect: Bool
    var optionDetails: [RequestOptionDetail]
    var multiline: Bool
    var prefill: String?

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.lenient(.id, "")
        header = try c.lenient(.header, "")
        question = try c.lenient(.question, "")
        options = try c.lenient(.options, [])
        multiSelect = try c.lenient(.multiSelect, false)
        optionDetails = try c.lenient(.optionDetails, [])
        multiline = try c.lenient(.multiline, false)
        prefill = try c.decodeIfPresent(String.self, forKey: .prefill)
    }

    enum CodingKeys: String, CodingKey { case id, header, question, options, multiSelect, optionDetails, multiline, prefill }

    var page: RequestQuestion {
        RequestQuestion(
            id: id, prompt: header.isEmpty ? question : "\(header): \(question)", options: options,
            optionDetails: optionDetails, multiSelect: multiSelect, multiline: multiline, prefill: prefill
        )
    }
}

struct WireDiffStatLine: Decodable, Sendable, Hashable {
    var path: String
    var additions: Int
    var deletions: Int
}

/// `MessagePart`, tagged by `kind`.
struct WirePart: Decodable, Sendable, Hashable {
    var kind: String
    var id: String
    var text: String?
    var message: String?
    var call: WireToolCall?
    var isError: Bool
    var output: String?
    var diffStats: [WireDiffStatLine]?
    var requestId: String?
    var questions: [WireQuestion]?
    var resolved: Bool
    /// A page's title (`kind: "html"`), a proposed bug's name
    /// (`kind: "hiveProposal"`).
    var name: String?
    /// A proposed bug's (`kind: "hiveProposal"`).
    var purpose: String?
    var species: String?
    var spaceIds: [String]
    var githubRepos: [String]

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        kind = try c.lenient(.kind, "")
        id = try c.lenient(.id, "")
        text = try c.decodeIfPresent(String.self, forKey: .text)
        message = try c.decodeIfPresent(String.self, forKey: .message)
        call = try? c.decodeIfPresent(WireToolCall.self, forKey: .call)
        isError = try c.lenient(.isError, false)
        output = try c.decodeIfPresent(String.self, forKey: .output)
        diffStats = try? c.decodeIfPresent([WireDiffStatLine].self, forKey: .diffStats)
        requestId = try c.decodeIfPresent(String.self, forKey: .requestId)
        questions = try? c.decodeIfPresent([WireQuestion].self, forKey: .questions)
        resolved = try c.lenient(.resolved, false)
        name = try c.decodeIfPresent(String.self, forKey: .name)
        purpose = try? c.decodeIfPresent(String.self, forKey: .purpose)
        species = try? c.decodeIfPresent(String.self, forKey: .species)
        spaceIds = (try? c.decodeIfPresent([String].self, forKey: .spaceIds)) ?? []
        githubRepos = (try? c.decodeIfPresent([String].self, forKey: .githubRepos)) ?? []
    }

    enum CodingKeys: String, CodingKey {
        case kind, id, text, message, call, isError, output, diffStats, requestId, questions, resolved, name
        case purpose, species, spaceIds, githubRepos
    }
}

struct WireEntry: Decodable, Sendable, Hashable {
    var id: String
    var role: String
    var parts: [WirePart]
    var status: String
    /// Epoch ms: a `sandbox_run` call's run started at or after it (§10.6).
    var createdAt: Int64

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        role = try c.lenient(.role, "")
        parts = try c.lenient(.parts, [])
        status = try c.lenient(.status, "complete")
        createdAt = (try? c.decodeIfPresent(Int64.self, forKey: .createdAt)) ?? 0
    }

    enum CodingKeys: String, CodingKey { case id, role, parts, status, createdAt }
}

/// One `WatchDocMessages` frame: a full `reset`, or a delta
/// (`transcript_delta.rs::TranscriptFrame`). Asked with `openingTail`, the
/// first frame is a `reset` of only the transcript's last parts with
/// `historyPending` set; the full `reset` follows, then deltas
/// (`opening_doc_messages_stream` in the engine).
struct WireTranscriptFrame: Decodable, Sendable {
    struct Upsert: Decodable, Sendable { var after: String?; var entry: WireEntry }
    struct Append: Decodable, Sendable { var entry: String; var part: String; var text: String; var len: Int }

    var reset: [WireEntry]?
    var upsert: [Upsert]
    var append: [Append]
    var remove: [String]
    var count: Int?
    var historyPending: Bool

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        reset = try c.decodeIfPresent([WireEntry].self, forKey: .reset)
        historyPending = try c.lenient(.historyPending, false)
        upsert = try c.lenient(.upsert, [])
        append = try c.lenient(.append, [])
        remove = try c.lenient(.remove, [])
        count = try c.decodeIfPresent(Int.self, forKey: .count)
    }

    enum CodingKeys: String, CodingKey { case reset, upsert, append, remove, count, historyPending }
}

/// A transcript kept in wire form, so deltas apply exactly as the engine
/// sends them; `entries` is derived for the screens.
struct WireTranscript: Sendable {
    private(set) var entries: [WireEntry] = []
    /// Whether a full `reset` has arrived; until then `entries` may be only
    /// the opening tail.
    private(set) var complete = false

    enum Outcome { case applied, desync }

    mutating func apply(_ frame: WireTranscriptFrame) -> Outcome {
        if let reset = frame.reset {
            // The opening tail shows until the full history arrives, and
            // never replaces one already here (a resubscribe after a
            // desync): the full reset right behind it does.
            if frame.historyPending, complete { return .applied }
            entries = reset
            complete = !frame.historyPending
            return .applied
        }
        for id in frame.remove {
            entries.removeAll { $0.id == id }
        }
        for upsert in frame.upsert {
            entries.removeAll { $0.id == upsert.entry.id }
            if let after = upsert.after, let at = entries.firstIndex(where: { $0.id == after }) {
                entries.insert(upsert.entry, at: at + 1)
            } else if upsert.after == nil {
                entries.insert(upsert.entry, at: 0)
            } else {
                entries.append(upsert.entry)
            }
        }
        for append in frame.append {
            guard let e = entries.firstIndex(where: { $0.id == append.entry }),
                  let p = entries[e].parts.firstIndex(where: { $0.id == append.part }) else { return .desync }
            let text = (entries[e].parts[p].text ?? "") + append.text
            entries[e].parts[p].text = text
            if text.utf8.count != append.len { return .desync }
        }
        if let count = frame.count, count != entries.count { return .desync }
        return .applied
    }
}

enum Wire {
    static func date(_ text: String?) -> Date? {
        guard let text, !text.isEmpty else { return nil }
        if let date = try? Date(text, strategy: Date.ISO8601FormatStyle(includingFractionalSeconds: true)) { return date }
        return try? Date(text, strategy: .iso8601)
    }

    static func decode<T: Decodable>(_ type: T.Type, _ json: String) throws -> T {
        try JSONDecoder().decode(T.self, from: Data(json.utf8))
    }

    static func json(_ value: [String: Any?]) -> String {
        let cleaned = value.compactMapValues { $0 }
        let data = (try? JSONSerialization.data(withJSONObject: cleaned)) ?? Data("{}".utf8)
        return String(decoding: data, as: UTF8.self)
    }
}
