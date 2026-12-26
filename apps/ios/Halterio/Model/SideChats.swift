import Foundation

/// Side chats reach the person (Phase 7 O4; docs/design/agent-orchestration.md
/// §4). A side chat is a chat with a parent, usually one an agent started. The
/// rules (what leaves the Sessions list, Needs you grouping, the rollup, the
/// side chats' order, pills, branches and Stop all) are `crates/mobile-link`'s
/// `chatFamilies`, shared with Android and ported from the desktop's
/// `shell/side_chat_attention.rs`. This turns its records into screen models.
struct SideChatFamily: Sendable, Hashable {
    struct Row: Sendable, Hashable, Identifiable {
        var id: String
        var indicator: ChatIndicator
        /// Running, Needs you, Failed, Done; nil while idle (the row shows its age).
        var pill: String?
        /// Its own worktree branch, when it isn't the parent's.
        var branch: String?
    }

    /// False for side chats: they are reached through their parent.
    var topLevel = true
    /// What grouping and the Needs you count use. A working or idle parent
    /// with a side chat waiting on an answer needs the person too; the row's
    /// own status stays the parent's.
    var attention: ChatIndicator
    /// Live side chats: waiting on an answer, then failed, then newest first.
    var sideChats: [Row] = []
    /// `3 side`, and `1 needs you` when one is blocked.
    var rollup: String?
    var rollupNeedsYou: String?
    /// Working or waiting on an answer: what Stop all interrupts.
    var stopAll: [String] = []
    /// The side chat a working or idle parent is in Needs you for, which its
    /// row's strip and its screen's notice open.
    var blocked: String?
}

enum SideChats {
    static func families(_ threads: [ThreadSummary]) -> [String: SideChatFamily] {
        let nodes = threads.map { thread in
            ChatNode(
                id: thread.id,
                parentChatId: thread.parentID,
                archived: thread.archived,
                status: status(thread.indicator),
                branch: thread.branch,
                activityMs: Int64((thread.updatedAt.timeIntervalSince1970 * 1000).rounded())
            )
        }
        var result: [String: SideChatFamily] = [:]
        for family in chatFamilies(chats: nodes) {
            let rows = family.sideChats.map {
                SideChatFamily.Row(id: $0.id, indicator: indicator($0.status), pill: $0.pill, branch: $0.branch)
            }
            result[family.id] = SideChatFamily(
                topLevel: family.topLevel,
                attention: indicator(family.attention),
                sideChats: rows,
                rollup: family.rollup,
                rollupNeedsYou: family.rollupNeedsYou,
                stopAll: family.stopAll,
                blocked: family.blocked
            )
        }
        return result
    }

    static func status(_ indicator: ChatIndicator) -> ChatStatus {
        switch indicator {
        case .idle: .idle
        case .working: .working
        case .awaitingInput: .awaitingInput
        case .errored: .errored
        case .completed: .completed
        }
    }

    static func indicator(_ status: ChatStatus) -> ChatIndicator {
        switch status {
        case .idle: .idle
        case .working: .working
        case .awaitingInput: .awaitingInput
        case .errored: .errored
        case .completed: .completed
        }
    }
}
