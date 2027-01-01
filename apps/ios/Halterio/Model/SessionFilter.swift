import Foundation

/// One search rule for the Sessions list, its shelves and the Hive. As on
/// the web, each word can match a different part of a session.
struct SessionFilter {
    private let hostID: String?
    private let words: [Substring]

    init(hostID: String?, search: String) {
        self.hostID = hostID
        words = search.lowercased().split(whereSeparator: \.isWhitespace)
    }

    var hasQuery: Bool { !words.isEmpty }

    func includes(_ thread: ThreadSummary) -> Bool {
        hostID == nil || hostID == thread.hostID
    }

    func matches(_ thread: ThreadSummary, name: String? = nil) -> Bool {
        guard includes(thread) else { return false }
        guard !words.isEmpty else { return true }
        let pr = thread.pullRequest.map { "#\($0)" } ?? ""
        let text = "\(name ?? thread.title)\n\(thread.project.name)\n\(thread.branch ?? "")\n\(pr)".lowercased()
        return words.allSatisfy { text.contains($0) }
    }
}

/// The full live Hive, prepared once per workspace snapshot when a search
/// needs it. Keep the shared titles (including untitled conversations and
/// side chats), statuses and order even for rows behind “more”.
struct HiveSearch {
    private let sessions: [String: ThreadSummary]
    private let rows: [HiveBugRow]

    init(rows: [HiveBugRow], bugs: [HiveMember], threads: [ThreadSummary]) {
        let ids = Set(rows.flatMap { [$0.id] + $0.threadIds + $0.crewIds })
        sessions = Dictionary(
            threads.lazy.filter { !$0.archived && ids.contains($0.id) }.map { ($0.id, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        self.rows = rows.contains { $0.more > 0 }
            ? hiveSearchRows(bugs: bugs, chats: Hive.chats(threads), nowMs: Hive.millis(.now))
            : rows
    }

    func matching(_ filter: SessionFilter) -> [HiveBugRow] {
        func hit(_ child: HiveCrewRow) -> Bool {
            guard let session = sessions[child.id] else { return false }
            return filter.matches(session, name: child.title)
        }
        return rows.compactMap { row in
            guard let lead = sessions[row.id], filter.includes(lead) else { return nil }
            var result = row
            result.threads = row.threads.filter(hit)
            result.crew = row.crew.filter(hit)
            result.more = 0
            guard !result.threads.isEmpty || !result.crew.isEmpty || filter.matches(lead, name: row.name) else { return nil }
            return result
        }
    }
}

/// Why an empty Sessions list has nothing to show. A saved list can
/// still be searched while offline. Without one, wait for a computer's
/// answer before suggesting the person start their first session.
enum EmptySessions {
    case noComputers, connecting, offline, noSessions, filtered
}

extension Workspace {
    func emptySessions(filtered: Bool) -> EmptySessions {
        if hosts.isEmpty { return .noComputers }
        if threads.isEmpty && !hosts.contains(where: { $0.link.isOnline }) {
            return hosts.contains { $0.link == .connecting } ? .connecting : .offline
        }
        return filtered ? .filtered : .noSessions
    }
}
