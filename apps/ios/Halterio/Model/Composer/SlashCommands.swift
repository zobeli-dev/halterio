import Foundation

/// One row of the composer's "/" list: a command the agent has, or a skill
/// it runs as a command.
struct SlashRow: Hashable, Sendable, Identifiable {
    var name: String
    var description: String
    var inputHint: String?
    var isSkill = false

    var id: String { name }
    var label: String { "/\(name)" }
}

/// The "/" list's rules, after the web composer (`invocationRows`, the "/"
/// popup in `Pill.tsx`) and the desktop's `catalog_params`.
enum SlashCommands {
    /// The token being typed: the draft starts with "/" and its first word
    /// has no space after it yet. The text after "/", or nil.
    static func query(_ draft: String) -> String? {
        guard draft.hasPrefix("/") else { return nil }
        let rest = draft.dropFirst()
        guard !rest.contains(where: \.isWhitespace) else { return nil }
        return String(rest)
    }

    /// Commands, then skills that have a command, each name once.
    static func rows(commands: [WireSlashCommand], skills: [WireSkill]) -> [SlashRow] {
        var rows: [SlashRow] = []
        var seen = Set<String>()
        for command in commands where !command.name.isEmpty && seen.insert(command.name).inserted {
            rows.append(SlashRow(name: command.name, description: command.description, inputHint: command.inputHint))
        }
        for skill in skills where skill.enabled {
            guard let name = skill.command?.name, !name.isEmpty, seen.insert(name).inserted else { continue }
            rows.append(SlashRow(name: name, description: skill.description, isSkill: true))
        }
        return rows
    }

    /// The rows for what is typed, best match first.
    static func filter(_ rows: [SlashRow], query: String) -> [SlashRow] {
        ModelPicking.filterRank(query, rows) { $0.name }
    }

    /// The draft with its first token replaced by `/name ` (the rest kept).
    static func apply(_ row: SlashRow, to draft: String) -> String {
        guard draft.hasPrefix("/") else { return "\(row.label) \(draft)" }
        let end = draft.firstIndex(where: \.isWhitespace) ?? draft.endIndex
        let rest = draft[end...].drop { $0 == " " }
        return "\(row.label) \(rest)"
    }

    /// "/" put at the start of the draft by the + menu's Slash command.
    static func start(_ draft: String) -> String {
        draft.hasPrefix("/") ? draft : "/" + draft
    }

    /// The cache key: one list per computer, agent and folder while the app runs.
    static func cacheKey(hostID: String, harness: String, place: String?) -> String {
        "\(hostID)\u{0}\(harness)\u{0}\(place ?? "")"
    }
}

/// `SlashCommand` (`crates/proto/src/agent.rs`).
struct WireSlashCommand: Decodable, Sendable, Hashable {
    var name: String
    var description: String
    var inputHint: String?

    init(name: String, description: String = "", inputHint: String? = nil) {
        self.name = name
        self.description = description
        self.inputHint = inputHint
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        description = try c.lenient(.description, "")
        inputHint = try c.decodeIfPresent(String.self, forKey: .inputHint)
    }

    enum CodingKeys: String, CodingKey { case name, description, inputHint }
}

/// `Skill` (`crates/proto/src/invocation.rs`).
struct WireSkill: Decodable, Sendable, Hashable {
    struct Command: Decodable, Sendable, Hashable { var name: String }

    var name: String
    var description: String
    var enabled: Bool
    var command: Command?

    init(name: String, description: String = "", enabled: Bool = true, command: String? = nil) {
        self.name = name
        self.description = description
        self.enabled = enabled
        self.command = command.map(Command.init(name:))
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        description = try c.lenient(.description, "")
        enabled = try c.lenient(.enabled, true)
        command = try? c.decodeIfPresent(Command.self, forKey: .command)
    }

    enum CodingKeys: String, CodingKey { case name, description, enabled, command }
}
