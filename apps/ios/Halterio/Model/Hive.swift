import Foundation

/// The Hive (docs/design/hive.md): long-lived lead sessions, each with a bug
/// for a face; the sessions it starts are its crew. A bug is an ordinary
/// top-level session plus one row the computers publish in
/// `WatchSidebarPreferences`. The rules (which bugs are listed, each one's
/// line, face status, crew and order) are `crates/mobile-link`'s `hiveRows`,
/// shared with Android and ported from the desktop's `shell/hive.rs`.
enum Hive {
    static func rows(bugs: [HiveMember], threads: [ThreadSummary], now: Date = .now) -> [HiveBugRow] {
        guard !bugs.isEmpty else { return [] }
        return hiveRows(bugs: bugs, chats: chats(threads), nowMs: millis(now))
    }

    /// The sessions as `crates/mobile-link`'s Hive rules read them.
    static func chats(_ threads: [ThreadSummary]) -> [HiveChat] {
        threads.map { thread in
            HiveChat(
                node: ChatNode(
                    id: thread.id,
                    parentChatId: thread.parentID,
                    archived: thread.archived,
                    status: SideChats.status(thread.indicator),
                    branch: thread.branch,
                    activityMs: millis(thread.updatedAt)
                ),
                // The computer's own title, so the shared placeholders apply.
                title: thread.rawTitle ?? thread.title,
                preview: thread.preview,
                pullRequestUrl: thread.pullRequestURL
            )
        }
    }

    /// The phone's offset from UTC, for "today" and "tomorrow" in the
    /// shared rules.
    static var utcOffsetMinutes: Int32 { Int32(TimeZone.current.secondsFromGMT() / 60) }

    /// The button's words for pausing or resuming a bug (desktop
    /// `paused::pause_label`).
    static func pauseLabel(paused: Bool) -> String { paused ? "Resume" : "Pause" }

    /// What the Overview's paused card says under its line (H11).
    static let pausedExplanation = "Its crew keep working. What they report, and news about their pull requests, waits until you resume it. Its timers skip their runs until then."

    /// What a bug's session shows while there is nothing in it to read
    /// (desktop `render_hive_greeting`): "Setting up <name>…" while the
    /// kickoff Halterio sent it is all there is, else, for a bug nobody has
    /// written to, a line saying what to do.
    static func greeting(entries: [TranscriptEntry], preview: String?, indicator: ChatIndicator) -> HiveGreeting? {
        let kickoffs = entries.filter { if case .kickoff = $0 { true } else { false } }.count
        let previewIsKickoff = preview.map { isHiveKickoff(text: $0) } ?? false
        if !entries.isEmpty, kickoffs == entries.count { return .settingUp }
        // Live, the transcript arrives after the row: its preview says so first.
        if entries.isEmpty, previewIsKickoff { return .settingUp }
        if entries.isEmpty, preview == nil, indicator == .idle { return .untouched }
        return nil
    }

    static func faceStatus(_ status: ChatStatus) -> ChatIndicator { SideChats.indicator(status) }

    /// A crew session's status word, as its pill says it (the desktop's).
    static func word(_ indicator: ChatIndicator) -> String? {
        switch indicator {
        case .working: "Running"
        case .awaitingInput: "Needs you"
        case .errored: "Failed"
        case .completed: "Done"
        case .idle: nil
        }
    }

    /// The species' face, cached: the patterns never change.
    @MainActor static func face(_ species: String) -> HiveFace {
        if let face = faces[species] { return face }
        let face = hiveFace(species: species)
        faces[species] = face
        return face
    }

    @MainActor private static var faces: [String: HiveFace] = [:]

    static func millis(_ date: Date) -> Int64 {
        Int64((date.timeIntervalSince1970 * 1000).rounded())
    }
}

/// What a bug's Overview knows of its timers (H8).
enum HiveScheduleState: Sendable, Hashable {
    case reading
    case loaded(HiveSchedule)
    /// Its Cloud computer sleeps: the phone doesn't wake it to read.
    case asleep
    case failed
    /// Its computer's Halterio doesn't answer `ListAutomations` for a phone.
    case outdated
}

/// An answer the person tapped under a "Needs you" line (H10) is
/// mobile-link's `HiveAnswer`: kept while the line is there and the lead
/// hasn't had its turn with it (`hivePruneAnswers`), so it isn't sent twice.
extension HiveAnswer {
    /// `QueueMessage` hasn't answered yet.
    var sending: Bool { at == .sending }
}

/// Where a bug lives is away (asleep, waking, offline) and what a send
/// does meanwhile.
struct HiveAwayState: Sendable, Hashable {
    var away: HiveAway
    /// The computer as the line names it.
    var computer: String
    var reach: HiveReach
}

enum HiveGreeting: Sendable, Hashable {
    /// Its first turn, answering the kickoff, hasn't said anything yet.
    case settingUp
    /// Nobody has written to it yet (and no greeting was sent).
    case untouched
}

extension HiveBugRow: Identifiable {}
extension HiveCrewRow: Identifiable {}
extension HiveHomeFile: Identifiable {
    public var id: String { name }
}
