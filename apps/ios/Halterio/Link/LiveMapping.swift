import Foundation

/// Wire data → screen models. Pure, so it is tested without a host.
enum LiveMapping {
    // MARK: Catalog words

    static func harness(_ id: String) -> Harness {
        switch id {
        case "claude-code", "claude": .claudeCode
        case "codex": .codex
        case "pi": .pi
        case "grok", "grok-cli": .grok
        case "cursor", "cursor-agent": .cursor
        case "opencode": .opencode
        default: .other
        }
    }

    /// `SandboxLevel` + `autoApprove` → the composer's access words.
    static func access(sandbox: String) -> AccessMode {
        switch sandbox {
        case "read-only": .readOnly
        case "danger-full-access": .fullAccess
        default: .acceptEdits
        }
    }

    static func sandbox(_ access: AccessMode) -> (sandbox: String, autoApprove: Bool) {
        switch access {
        case .readOnly: ("read-only", false)
        case .acceptEdits: ("workspace-write", true)
        case .fullAccess: ("danger-full-access", true)
        }
    }

    /// Unread finished turns surface as Needs you (`ChatIndicator::Completed`).
    static func indicator(_ session: WireSession?, chat: WireChat) -> ChatIndicator {
        switch session?.status {
        case "working": return .working
        case "awaitingInput": return .awaitingInput
        case "errored": return .errored
        default:
            if let finished = session?.lastTurnFinishedAt, finished > (chat.lastSeenAt ?? .distantPast) {
                return .completed
            }
            return .idle
        }
    }

    static func linkPath(_ address: String) -> LinkPath {
        // A full URL is a public address (a Cloud computer's `wss://…`).
        if address.hasPrefix("wss://") || address.hasPrefix("ws://") { return .internet }
        let host = address.split(separator: ":").dropLast().joined(separator: ":")
            .trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if host == "127.0.0.1" || host == "localhost" || host == "::1" { return .loopback }
        let octets = host.split(separator: ".").compactMap { Int($0) }
        if octets.count == 4, octets[0] == 100, (64 ... 127).contains(octets[1]) { return .tailnet }
        if host.hasPrefix("fd7a:115c:a1e0") || host.hasSuffix(".ts.net") { return .tailnet }
        return .lan
    }

    // MARK: Transcript

    /// One engine entry → the transcript rows the thread screen draws. Tool
    /// parts in a row become one activity rail; reasoning stays on the host.
    static func transcript(_ entries: [WireEntry]) -> [TranscriptEntry] {
        var rows: [TranscriptEntry] = []
        for entry in entries {
            switch entry.role {
            case "user":
                let text = entry.parts.compactMap { $0.kind == "text" ? $0.text : nil }.joined(separator: "\n")
                if isHiveKickoff(text: text) {
                    rows.append(.kickoff(id: entry.id))
                } else if !text.isEmpty {
                    // Handed to a bug from another session (H16): "From
                    // <title>" over the body, not the header.
                    rows.append(.user(id: entry.id, text: handoffDisplay(text: text) ?? text))
                }
            case "system":
                // A bug proposes a bug (asked for with `knownParts`).
                for part in entry.parts where part.kind == "hiveProposal" && !(part.name ?? "").isEmpty {
                    rows.append(.hiveProposal(id: "\(entry.id)/\(part.id)", proposal: HiveProposal(
                        name: part.name ?? "", purpose: part.purpose, species: part.species,
                        spaceIDs: part.spaceIds, githubRepos: part.githubRepos
                    )))
                }
            case "assistant":
                var tools: [ToolLine] = []
                var toolsID = ""
                func flush() {
                    if !tools.isEmpty { rows.append(.tools(id: toolsID, lines: tools)) }
                    tools = []
                }
                for part in entry.parts {
                    switch part.kind {
                    case "tool":
                        if tools.isEmpty { toolsID = "\(entry.id)/\(part.id)" }
                        if let line = toolLine(part, in: entry) { tools.append(line) }
                    case "text":
                        flush()
                        if let text = part.text, !text.isEmpty {
                            rows.append(.assistant(id: "\(entry.id)/\(part.id)", text: text))
                        }
                    case "error":
                        flush()
                        rows.append(.assistant(id: "\(entry.id)/\(part.id)", text: "**Error:** \(part.message ?? "the run failed")"))
                    case "html":
                        // Pages need a web view and a file read, which this app doesn't have yet.
                        flush()
                        rows.append(.assistant(id: "\(entry.id)/\(part.id)", text: "Page: \(part.name ?? "untitled"). Open it on a computer."))
                    default:
                        break
                    }
                }
                flush()
            default:
                break
            }
        }
        return rows
    }

    /// The tool line a working session's row shows: the last line of the
    /// transcript's last row when that row is tools, the same as
    /// `transcript(entries).last`, read back from the end without mapping
    /// the rest (no Rust calls, no rows).
    static func activity(_ entries: [WireEntry]) -> ToolLine? {
        for entry in entries.reversed() {
            switch entry.role {
            case "user":
                // Any text makes a row (the message, or a Hive kickoff).
                let text = entry.parts.compactMap { $0.kind == "text" ? $0.text : nil }.joined(separator: "\n")
                if !text.isEmpty { return nil }
            case "system":
                if entry.parts.contains(where: { $0.kind == "hiveProposal" && !($0.name ?? "").isEmpty }) { return nil }
            case "assistant":
                for part in entry.parts.reversed() {
                    switch part.kind {
                    case "tool":
                        if let line = toolLine(part) { return line }
                    case "text":
                        if let text = part.text, !text.isEmpty { return nil }
                    case "error", "html":
                        return nil
                    default:
                        break
                    }
                }
            default:
                break
            }
        }
        return nil
    }

    /// `entry`: the message the part is in, which a sandbox run is matched by.
    static func toolLine(_ part: WirePart, in entry: WireEntry? = nil) -> ToolLine? {
        guard let call = part.call else { return nil }
        // The `halterio` server's sandbox tools read as what they do (§10.6).
        if call.kind == "mcp" || call.kind == "unknown" || call.name?.hasPrefix("mcp__halterio__") == true,
           let chip = sandboxTool(kind: call.kind, server: call.server, tool: call.tool, name: call.name, input: call.input?.model ?? SandboxToolInput(command: nil, cwd: nil, background: false, cores: nil, port: nil, run: nil, delete: false)) {
            let messageID = entry?.id ?? ""
            return ToolLine(
                id: part.id, verb: .sandbox, subject: chip.detail, detail: nil, failed: part.isError,
                sandbox: SandboxToolLine(
                    tool: chip.tool, detail: chip.detail, command: chip.command, messageID: messageID,
                    createdAt: entry?.createdAt ?? 0, failed: part.isError, key: "\(messageID)/\(part.id)",
                    sandbox: chip.sandbox
                )
            )
        }
        let additions = part.diffStats?.reduce(0) { $0 + $1.additions } ?? 0
        let deletions = part.diffStats?.reduce(0) { $0 + $1.deletions } ?? 0
        let (verb, subject): (ToolLine.Verb, String)
        switch call.kind {
        case "exec": (verb, subject) = (.ran, call.command ?? "command")
        case "readFile": (verb, subject) = (.read, call.path ?? "file")
        case "writeFile", "editFile", "applyPatch": (verb, subject) = (.edited, call.path ?? part.diffStats?.first?.path ?? "files")
        case "search", "glob": (verb, subject) = (.searched, call.pattern ?? "")
        case "webFetch": (verb, subject) = (.read, call.url ?? "page")
        case "webSearch": (verb, subject) = (.searched, call.query ?? "the web")
        case "todo": return nil
        case "mcp": (verb, subject) = (.ran, [call.server, call.tool].compactMap { $0 }.joined(separator: "."))
        default: (verb, subject) = (.ran, call.name ?? call.kind)
        }
        return ToolLine(
            id: part.id, verb: verb, subject: subject, detail: part.output,
            additions: additions, deletions: deletions, failed: part.isError
        )
    }

    /// The open question the agent is waiting on: the last unresolved `input` part.
    static func pendingRequest(_ entries: [WireEntry], harness: Harness) -> PendingRequest? {
        for entry in entries.reversed() {
            for part in entry.parts.reversed() where part.kind == "input" && !part.resolved {
                guard let requestID = part.requestId, let question = part.questions?.first else { continue }
                let prompt = question.header.isEmpty ? question.question : "\(question.header): \(question.question)"
                let lowered = question.options.map { $0.lowercased() }
                let permission = lowered.contains { $0.hasPrefix("allow") || $0.hasPrefix("approve") || $0 == "yes" }
                    && lowered.contains { $0.hasPrefix("deny") || $0.hasPrefix("reject") || $0 == "no" }
                return PendingRequest(
                    id: requestID,
                    harness: harness,
                    kind: permission ? .permission(command: question.question) : .question(prompt: prompt, options: question.options),
                    questionID: question.id,
                    options: question.options
                )
            }
        }
        return nil
    }

    /// The host's option label for a phone decision on a permission prompt.
    static func label(for decision: Workspace.Decision, options: [String]) -> String? {
        let lowered = options.map { $0.lowercased() }
        func first(_ match: (String) -> Bool) -> String? {
            lowered.firstIndex(where: match).map { options[$0] }
        }
        switch decision {
        case let .answer(label): return label
        case .deny: return first { $0.hasPrefix("deny") || $0.hasPrefix("reject") || $0 == "no" }
        case .allowForThread:
            return first { ($0.hasPrefix("allow") || $0.hasPrefix("approve")) && ($0.contains("session") || $0.contains("always") || $0.contains("thread")) }
                ?? first { $0.hasPrefix("allow") || $0.hasPrefix("approve") || $0 == "yes" }
        case .allow:
            return first { ($0.hasPrefix("allow") || $0.hasPrefix("approve") || $0 == "yes") && !$0.contains("session") && !$0.contains("always") }
                ?? first { $0.hasPrefix("allow") || $0.hasPrefix("approve") || $0 == "yes" }
        }
    }

    // MARK: Diffs

    /// A unified `git diff` patch → per-file hunks for the Changes sheet.
    static func diffFiles(patch: String, summaries: [WireCheckoutDiff.File]) -> [DiffFile] {
        var files: [DiffFile] = []
        var current: DiffFile?
        var oldLine = 0, newLine = 0
        func flush() { if let current { files.append(current) } }
        for raw in patch.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(raw)
            if line.hasPrefix("diff --git ") {
                flush()
                let path = line.components(separatedBy: " b/").last ?? line
                let summary = summaries.first { $0.path == path }
                current = DiffFile(path: path, additions: summary?.additions ?? 0, deletions: summary?.deletions ?? 0, lines: [])
            } else if let file = current, file.lines.isEmpty, let status = DiffFile.Status(patchHeader: line) {
                current?.status = status
            } else if line.hasPrefix("@@") {
                // @@ -a,b +c,d @@
                let numbers = line.split(separator: " ").dropFirst().prefix(2)
                oldLine = Int(numbers.first?.dropFirst().split(separator: ",").first ?? "") ?? 0
                newLine = Int(numbers.dropFirst().first?.dropFirst().split(separator: ",").first ?? "") ?? 0
                current?.lines.append(DiffLine(kind: .hunk, number: nil, text: line))
            } else if current != nil, !(current!.lines.isEmpty && (line.hasPrefix("index ") || line.hasPrefix("--- ") || line.hasPrefix("+++ ") || line.hasPrefix("new file") || line.hasPrefix("deleted file") || line.hasPrefix("similarity") || line.hasPrefix("rename "))) {
                if line.hasPrefix("+") {
                    current?.lines.append(DiffLine(kind: .added, number: newLine, text: line)); newLine += 1
                } else if line.hasPrefix("-") {
                    current?.lines.append(DiffLine(kind: .removed, number: oldLine, text: line)); oldLine += 1
                } else if line.hasPrefix(" ") {
                    current?.lines.append(DiffLine(kind: .context, number: newLine, text: line)); oldLine += 1; newLine += 1
                }
            }
        }
        flush()
        // Files the patch left out (binary, truncated) still show their counts.
        for summary in summaries where !files.contains(where: { $0.path == summary.path }) {
            files.append(DiffFile(path: summary.path, additions: summary.additions, deletions: summary.deletions, lines: []))
        }
        return files
    }
}
