import Foundation

/// The sidebar's attention groups, ported from `halterio_proto::view`
/// (`AttentionGroup`, `attention_group`). Declaration order is urgency order.
enum AttentionGroup: Int, Sendable, Hashable, CaseIterable, Comparable, Identifiable {
    /// Asking for input, failed, or finished and not seen yet.
    case needsYou
    case running
    /// Everything else.
    case recent

    var id: Int { rawValue }

    static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }

    static func of(_ indicator: ChatIndicator) -> Self {
        switch indicator {
        case .awaitingInput, .errored, .completed: .needsYou
        case .working: .running
        case .idle: .recent
        }
    }

    /// The open row stays in the group it was drawn in: it may move up to a more
    /// urgent group, never down, until another row is opened.
    static func of(_ indicator: ChatIndicator, held: Self?) -> Self {
        let current = of(indicator)
        if let held, held < current { return held }
        return current
    }

    var label: String {
        switch self {
        case .needsYou: "Needs you"
        case .running: "Running"
        case .recent: "Recent"
        }
    }
}

/// How the thread list is grouped (the desktop's View → Organize).
enum Organization: String, Sendable, CaseIterable, Identifiable {
    case attention = "By attention"
    case project = "By project"
    case computer = "By computer"

    var id: String { rawValue }
}

struct ThreadSection: Identifiable, Sendable {
    var id: String
    var title: String
    var group: AttentionGroup?
    var threads: [ThreadSummary]
}

enum ThreadSections {
    /// Groups in urgency (or name) order; rows by recency inside a group, id
    /// as the tiebreak (`view::sort_active`). `attention` overrides a row's
    /// own status for grouping (a parent blocked on a side chat, O4).
    static func make(
        _ threads: [ThreadSummary],
        organization: Organization,
        hosts: [Host],
        held: [String: AttentionGroup] = [:],
        attention: [String: ChatIndicator] = [:]
    ) -> [ThreadSection] {
        let sorted = threads.filter { !$0.archived }.sorted {
            $0.updatedAt != $1.updatedAt ? $0.updatedAt > $1.updatedAt : $0.id < $1.id
        }
        switch organization {
        case .attention:
            let grouped = Dictionary(grouping: sorted) { AttentionGroup.of(attention[$0.id] ?? $0.indicator, held: held[$0.id]) }
            return AttentionGroup.allCases.compactMap { group in
                guard let rows = grouped[group], !rows.isEmpty else { return nil }
                return ThreadSection(id: "attention-\(group.rawValue)", title: group.label, group: group, threads: rows)
            }
        case .project:
            let grouped = Dictionary(grouping: sorted) { $0.project.name }
            return grouped.keys.sorted().map {
                ThreadSection(id: "project-\($0)", title: $0, group: nil, threads: grouped[$0] ?? [])
            }
        case .computer:
            let grouped = Dictionary(grouping: sorted) { $0.hostID }
            return hosts.compactMap { host in
                guard let rows = grouped[host.id], !rows.isEmpty else { return nil }
                return ThreadSection(id: "computer-\(host.id)", title: host.name, group: nil, threads: rows)
            }
        }
    }
}
