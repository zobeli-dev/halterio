import Foundation

/// The sidebar dot's state (`halterio_proto::view::ChatIndicator`).
enum ChatIndicator: Sendable, Hashable {
    case idle
    case working
    case awaitingInput
    case errored
    /// A finished turn nobody has looked at yet.
    case completed
}

enum Harness: String, Sendable, Hashable, CaseIterable, Identifiable {
    case claudeCode, codex, pi, grok, cursor, opencode
    /// A harness this app has no mark for (`mock`, newer adapters).
    case other

    var id: String { rawValue }

    var name: String {
        switch self {
        case .claudeCode: "Claude Code"
        case .codex: "Codex"
        case .pi: "Pi"
        case .grok: "Grok CLI"
        case .cursor: "Cursor"
        case .opencode: "OpenCode"
        case .other: "Agent"
        }
    }

    /// Asset name of the desktop's provider mark (`crates/ui/assets/icons`).
    var mark: String? {
        switch self {
        case .claudeCode: "claude-mark"
        case .codex: "openai-mark"
        case .pi: "pi-mark"
        case .grok: "grok-mark"
        case .cursor: "cursor-mark"
        case .opencode: "opencode-mark"
        case .other: nil
        }
    }

    /// The engine's `HarnessId`.
    var wireID: String {
        switch self {
        case .claudeCode: "claude-code"
        case .codex: "codex"
        case .pi: "pi"
        case .grok: "grok"
        case .cursor: "cursor"
        case .opencode: "opencode"
        case .other: "mock"
        }
    }
}

/// What the agent may do without asking. Labels follow the desktop composer.
///
/// No "Ask before edits": no agent asks over Halterio's connection, so it
/// ran exactly like Accept edits. Its wire value (`workspace-write` without
/// auto-approve) reads as Accept edits (`LiveMapping.access`).
enum AccessMode: String, Sendable, Hashable, CaseIterable {
    case readOnly = "Read only"
    case acceptEdits = "Accept edits"
    case fullAccess = "Full access"

    var short: String {
        switch self {
        case .readOnly: "Read only"
        case .acceptEdits: "Edits"
        case .fullAccess: "Full"
        }
    }

    /// The modes to offer: Read only only on an agent that holds it (the
    /// engine refuses it elsewhere), or when it is already chosen, so the
    /// menu never widens access by itself.
    static func offered(enforcesSandbox: Bool, current: AccessMode) -> [AccessMode] {
        allCases.filter { $0 != .readOnly || enforcesSandbox || current == .readOnly }
    }
}

/// The agent, model, effort and model options a session runs with (the
/// desktop's `ChatConfig` minus access).
struct ModelChoice: Sendable, Hashable {
    var harness: Harness
    /// Display label.
    var model: String
    /// The raw reasoning level from the agent's ladder (`low`, `xhigh`,
    /// `ultrathink`, `minimal`…); nil: the model's default.
    var reasoning: String?
    /// Wire values when they came from a host (harness and model ids); sent
    /// back unchanged so nothing is lost in translation.
    var harnessID: String?
    var modelID: String?
    /// Option id → choice id (`fastMode: on`, `contextWindow: 1m`, …).
    var modelOptions: [String: String]

    init(
        harness: Harness, model: String, reasoning: String? = nil, harnessID: String? = nil, modelID: String? = nil,
        modelOptions: [String: String] = [:]
    ) {
        self.harness = harness
        self.model = model
        self.reasoning = reasoning
        self.harnessID = harnessID
        self.modelID = modelID
        self.modelOptions = modelOptions
    }

    var wireHarness: String { harnessID ?? harness.wireID }
    var wireReasoning: String? { reasoning }
    /// "High", "X-High", "Ultrathink": the level's words, nil without one.
    var effortLabel: String? { reasoning.map(ModelPicking.reasoningLabel) }
}

struct Project: Sendable, Hashable, Identifiable {
    var id: String
    var name: String
    var branches: [String]
    /// The GitHub repository (`owner/name`) the project's checkout is of.
    var githubRepo: String?
    /// Set on a project of a WSL distro the computer relays (W7c): the
    /// distro's device id and name. New session lists it under that name;
    /// a session there runs on the distro, through the computer.
    var computerID: String? = nil
    var computerName: String? = nil
    /// Its folder on the computer, in the computer's own notation.
    var path: String? = nil

    /// A session outside any project: it runs in the computer's home folder.
    static let none = Project(id: "", name: "No project", branches: [])
    var isNone: Bool { id.isEmpty }

    var monogram: String {
        let parts = name.split(whereSeparator: { $0 == "-" || $0 == "_" || $0 == " " })
        let letters = parts.count > 1 ? parts.prefix(2).compactMap(\.first) : Array(name.prefix(2))
        return String(letters).uppercased()
    }
}

enum HostKind: Sendable, Hashable {
    case desktop, laptop, server
    /// A Cloud computer this phone reaches itself (MC2).
    case cloud

    var symbol: String {
        switch self {
        case .desktop: "desktopcomputer"
        case .laptop: "laptopcomputer"
        case .server: "server.rack"
        case .cloud: "cloud"
        }
    }
}

enum LinkPath: String, Sendable, Hashable {
    case lan = "LAN"
    case tailnet = "Tailnet"
    /// Through the signed-in Halterio account (the account relay).
    case relay = "Halterio account"
    case loopback = "This Mac"
    /// Direct Link to a public address (a Cloud computer's).
    case internet = "Internet"
}

enum LinkState: Sendable, Hashable {
    case connected(LinkPath, rttMilliseconds: Int)
    case connecting
    case offline(lastSeen: Date)

    var isOnline: Bool {
        if case .connected = self { return true }
        return false
    }
}

/// Remote-control scopes (docs/design/remote-control.md §5.3).
enum Scope: String, Sendable, Hashable, CaseIterable {
    case observe, drive, review, workspace, terminal, admin
    /// Start Cloud sessions, start and stop Cloud computers (§5.3a).
    case cloud
}

struct Host: Sendable, Hashable, Identifiable {
    var id: String
    var name: String
    var kind: HostKind
    var platform: String
    var link: LinkState
    var scopes: [Scope]
    var accessSource: PhoneAccess.Source = .pairing
    var projects: [Project]
    var addresses: [String]
    /// `halterio_remote::fingerprint`: four groups of four hex digits; empty
    /// without a pairing.
    var fingerprint: String
    /// This phone paired with it (Direct Link): `addresses` and `fingerprint`
    /// are that pairing's. Its current connection can have different scopes.
    var paired = true
    /// It is one of the signed-in Halterio account's computers, reachable
    /// through the account.
    var onAccount = false
    /// The Cloud computer's id (`cc-…`) when this is one the phone paired
    /// with through the account (MC2).
    var cloudComputerID: String? = nil
    /// The WSL distros it relays to this phone (W7c), by name. They belong
    /// to it: listed under it, never renamed or forgotten from the phone.
    var distros: [RelayedComputer] = []

    var isCloudComputer: Bool { cloudComputerID != nil }
}

/// A computer another computer relays to this phone: a Windows computer's
/// WSL distro (docs/design/wsl.md §2.9).
struct RelayedComputer: Sendable, Hashable, Identifiable {
    var id: String
    /// "Ubuntu (WSL)".
    var name: String
}

struct PendingRequest: Sendable, Hashable, Identifiable {
    enum Kind: Sendable, Hashable {
        case permission(command: String)
        case question(prompt: String, options: [String])
    }

    var id: String
    var harness: Harness
    var kind: Kind
    /// Wire ids for `respondInput` (live hosts only).
    var questionID: String? = nil
    var options: [String] = []
    var questions: [RequestQuestion]

    init(id: String, harness: Harness, kind: Kind, questionID: String? = nil,
         options: [String] = [], questions: [RequestQuestion]? = nil) {
        self.id = id
        self.harness = harness
        self.kind = kind
        self.questionID = questionID
        self.options = options
        switch kind {
        case .permission:
            self.questions = []
        case let .question(prompt, labels):
            self.questions = questions ?? [RequestQuestion(id: questionID ?? id, prompt: prompt, options: labels)]
        }
    }
}

struct ThreadSummary: Sendable, Hashable, Identifiable {
    var id: String
    var hostID: String
    var project: Project
    var title: String
    var branch: String?
    var additions: Int
    var deletions: Int
    var model: ModelChoice
    var access: AccessMode
    var indicator: ChatIndicator
    /// The latest tool step while running ("Editing src/…", "$ cargo test").
    var activity: String?
    var updatedAt: Date
    var pending: PendingRequest?
    var pullRequest: Int?
    /// The PR's URL, the key for `GetChangeRequest`.
    var pullRequestURL: String?
    var archived = false
    /// Set on a side chat: the session that started it (Phase 7 O4).
    var parentID: String? = nil
    /// The session this one continues, on another computer (DAN-130), and
    /// where its own work last went on.
    var continuedFrom: ContinuationLink? = nil
    var continuedTo: ContinuationLink? = nil
    /// Set on a session that runs on a device the host relays: one of its
    /// Cloud computers (MC1) or a Windows host's WSL distro. That device's id
    /// and name; `hostID` stays the paired computer the phone reaches it
    /// through.
    var computerID: String? = nil
    var computerName: String? = nil
    /// Whether that device is a Cloud computer (`cloud-computer`), which
    /// its row and header mark as Cloud; a WSL distro is not.
    var onCloudComputer = false
    /// Its last message as the computer previews it (a bug's line quotes it).
    var preview: String? = nil
    /// The computer's own title, empty while the session has none: `title`
    /// fills that from the preview or "New session", where the Hive's
    /// shared rules say "New conversation", "New bug" or quote the preview
    /// themselves (H13). `nil` where the two are the same (the demo).
    var rawTitle: String? = nil
    /// From the last launch: its computer hasn't answered yet, so whether it
    /// runs or waits isn't known.
    var saved = false
}

struct ToolLine: Sendable, Hashable, Identifiable {
    enum Verb: String, Sendable, Hashable {
        case read = "Read", edited = "Edited", ran = "Ran", searched = "Searched"
        /// A sandbox tool (docs/design/cloud-sandboxes.md §10.6).
        case sandbox = "Sandbox"
    }

    var id: String
    var verb: Verb
    var subject: String
    var detail: String?
    var additions = 0
    var deletions = 0
    var failed = false
    /// Set on the `halterio` server's sandbox tools (docs/design/cloud-sandboxes.md §10.6).
    var sandbox: SandboxToolLine? = nil
}

enum TranscriptEntry: Sendable, Hashable, Identifiable {
    case user(id: String, text: String)
    case assistant(id: String, text: String)
    case tools(id: String, lines: [ToolLine])
    /// The message Halterio sends a new bug so it speaks first. Nobody typed
    /// it, so it isn't shown; it is kept so the session can say "Setting up".
    case kickoff(id: String)
    /// A bug proposes another bug (docs/design/hive.md §7). The phone shows
    /// it and says where to make it: it doesn't make bugs.
    case hiveProposal(id: String, proposal: HiveProposal)

    var id: String {
        switch self {
        case let .user(id, _), let .assistant(id, _), let .tools(id, _), let .kickoff(id), let .hiveProposal(id, _): id
        }
    }
}

/// A `hiveProposal` part: agent text the host clipped, shown as text only.
struct HiveProposal: Sendable, Hashable {
    var name: String
    var purpose: String?
    var species: String?
    var spaceIDs: [String]
    var githubRepos: [String]
}

struct DiffLine: Sendable, Hashable {
    enum Kind: Sendable, Hashable { case hunk, context, added, removed }
    var kind: Kind
    var number: Int?
    var text: String
}

struct DiffFile: Sendable, Hashable, Identifiable {
    var path: String
    var additions: Int
    var deletions: Int
    var lines: [DiffLine]
    var status: Status = .modified

    /// What happened to the file as a whole. A plain edit is `modified`.
    enum Status: Sendable, Hashable {
        case modified, added, deleted, renamed

        /// The word after the file's name, as on the desktop; none for a plain edit.
        var word: String? {
            switch self {
            case .modified: nil
            case .added: "New"
            case .deleted: "Deleted"
            case .renamed: "Renamed"
            }
        }

        /// A line of a patch's file header that says what happened to the file.
        init?(patchHeader line: String) {
            if line.hasPrefix("new file") { self = .added }
            else if line.hasPrefix("deleted file") { self = .deleted }
            else if line.hasPrefix("rename from") || line.hasPrefix("rename to") { self = .renamed }
            else { return nil }
        }
    }

    /// The lines a file's card draws before "Show all": thousands of rows,
    /// each with a menu, stall the sheet.
    static let lineCap = 400

    var id: String { path }
    var directory: String {
        guard let slash = path.lastIndex(of: "/") else { return "" }
        return String(path[...slash])
    }
    var fileName: String {
        guard let slash = path.lastIndex(of: "/") else { return path }
        return String(path[path.index(after: slash)...])
    }
    /// Lockfiles and generated files start folded, like the desktop.
    var startsCollapsed: Bool {
        fileName.hasSuffix(".lock") || fileName.hasSuffix("-lock.yaml") || fileName == "package-lock.json" || lines.count > 400
    }
}
