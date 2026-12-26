import Foundation

// What a bug's row and Overview show beyond its row (docs/design/hive.md
// §4, §6) and what the phone may do with a bug: pause or resume it (H11),
// answer a "Needs you" line (H10), switch a timer (H8, with `admin`). A
// phone shows and answers; it doesn't make or edit a bug. The words and
// rules are `crates/mobile-link`'s, shared with Android.
extension Workspace {
    // MARK: Where it lives

    /// Where `thread` runs, as the Hive's lines name a computer: "the Cloud
    /// computer" while its computer lists only one, else the computer's
    /// name. A phone is never "this computer".
    func hivePlace(_ thread: ThreadSummary) -> String {
        if thread.onCloudComputer, cloud(thread.hostID).computers.count <= 1,
           cloudComputer(of: thread) != nil || thread.computerName == nil {
            return "the Cloud computer"
        }
        return placeName(of: thread) ?? "another computer"
    }

    /// Whether `bugID`'s computer is away from the phone, and what a send
    /// does meanwhile. nil while it can be reached.
    func hiveAway(_ bugID: String) -> HiveAwayState? {
        guard let thread = thread(bugID), let host = host(thread.hostID) else { return nil }
        let place = hivePlace(thread)
        if thread.onCloudComputer, host.link.isOnline, let computer = cloudComputer(of: thread) {
            if computer.status.running { return nil }
            let waking = ["starting", "provisioning", "updating"].contains(computer.state)
            return HiveAwayState(away: waking ? .waking : .asleep, computer: place, reach: .wakesOnSend)
        }
        guard !host.link.isOnline else { return nil }
        // A Cloud computer the phone reaches itself (MC2) sleeps.
        if host.kind == .cloud {
            return HiveAwayState(away: .asleep, computer: place, reach: .wakesOnSend)
        }
        // Everything the phone knows of the bug comes through this computer.
        return HiveAwayState(away: .offline, computer: host.name, reach: host.onAccount ? .runsWhenBack : .unreachable)
    }

    /// A bug row's line: its computer's state replaces what is stale while
    /// it is away (desktop `away::mark_rows`).
    func hiveLine(_ row: HiveBugRow) -> HiveLine {
        let line = HiveLine(attention: row.lineAttention, quiet: row.lineQuiet)
        guard let away = hiveAway(row.id), let bug = thread(row.id) else { return line }
        // Crew elsewhere that finished since the bug's last message: their
        // reports reach it when it's back.
        let reports = threads.filter { crew in
            crew.parentID == row.id && !crew.archived && crew.indicator != .working
                && crew.updatedAt > bug.updatedAt && hivePlace(crew) != hivePlace(bug)
                && (host(crew.hostID)?.link.isOnline ?? false)
        }.count
        return hiveAwayLine(
            line: line, away: away.away, computer: away.computer,
            messageWaits: !(queued[row.id] ?? []).isEmpty, reports: UInt32(reports), paused: row.paused
        )
    }

    /// "Lives on Studio · crew on Studio and the Cloud computer", with the
    /// computer's state when it is away.
    func hiveHostLine(_ row: HiveBugRow) -> String? {
        guard let bug = thread(row.id) else { return nil }
        let crew = row.crewIds.compactMap { thread($0) }.map(hivePlace)
        return Halterio.hiveHostLine(home: hivePlace(bug), crew: crew, away: hiveAway(row.id)?.away)
    }

    // MARK: Done

    /// The bug's settled crew with their reports (H9), newest first: its
    /// conversations' crew too (H13), a settled conversation's included.
    func hiveDone(_ bugID: String) -> [HiveDoneRow] {
        let conversations = bug(bugID)?.threads.map(\.sessionId) ?? []
        let parents = Set([bugID] + conversations)
        let children = threads.filter { thread in
            guard thread.archived, let parent = thread.parentID else { return false }
            return parents.contains(parent)
        }
        guard !children.isEmpty else { return [] }
        return Halterio.hiveDone(
            bugId: bugID, threadIds: conversations, chats: Hive.chats(children),
            files: hiveHomes[bugID]?.files ?? [], nowMs: Hive.millis(.now)
        )
    }

    /// What a failed Hive action says after "Couldn’t …": the link's own
    /// errors in the Hive's words (`WorkspaceError`'s are about pull
    /// requests), the computer's text otherwise.
    nonisolated static func hiveRaw(_ error: Error) -> String {
        switch error {
        case let WorkspaceError.offline(host): "\(host) is offline."
        case WorkspaceError.notFound: "This phone doesn’t reach the bug’s computer right now."
        default: error.localizedDescription
        }
    }

    // MARK: Pause (H11)

    /// Pause or resume a bug. The row changes when its computer's row does,
    /// never before: the engine refuses when the bug's computer can't be
    /// told.
    func setHivePaused(_ bugID: String, paused: Bool) async {
        guard let backend, !hivePausing.contains(bugID) else { return }
        hivePausing.insert(bugID)
        defer { hivePausing.remove(bugID) }
        do {
            try await backend.hivePaused(threadID: bugID, paused: paused, in: self)
            hiveErrors[bugID] = nil
            if !backend.isLive, let index = hive.firstIndex(where: { $0.sessionId == bugID }) {
                hive[index].paused = paused
                if !paused { hive[index].held = 0 }
            }
        } catch {
            hiveErrors[bugID] = hiveActionError(
                action: paused ? "pause the bug" : "resume the bug", raw: Self.hiveRaw(error)
            )
        }
    }

    // MARK: Answers (H10)

    /// The answer tapped under `need`, while its line is there.
    func hiveAnswer(_ bugID: String, need: HiveNeed) -> HiveAnswer? {
        guard let answers = hiveAnswers[bugID], !answers.isEmpty else { return nil }
        let line = hiveAnswerKey(text: need.text)
        return answers.first { $0.line == line }
    }

    /// Send `choice` as the answer to `need`: once, until the lead has had
    /// its turn with it.
    func answer(_ bugID: String, need: HiveNeed, choice: String) async {
        guard let backend, need.threadId == nil, need.choices.contains(choice),
              hiveAnswer(bugID, need: need) == nil else { return }
        let sent = hiveAnswerSending(text: need.text, choice: choice, needsAtMs: bug(bugID)?.needsAtMs)
        hiveAnswers[bugID, default: []].append(sent)
        hiveErrors[bugID] = nil
        let text = hiveAnswerMessage(text: need.text, choice: choice)
        do {
            let reply = try await backend.hiveAnswered(text, threadID: bugID, in: self)
            if let at = hiveAnswers[bugID]?.firstIndex(where: { $0.line == sent.line }), let answer = hiveAnswers[bugID]?[at] {
                hiveAnswers[bugID]?[at] = hiveAnswerQueued(answer: answer, replyJson: reply)
            }
        } catch {
            // The buttons come back.
            hiveAnswers[bugID]?.removeAll { $0.line == sent.line }
            hiveErrors[bugID] = hiveActionError(action: "send your answer", raw: Self.hiveRaw(error))
        }
    }

    // MARK: Schedule (H8)

    /// Whether the phone may switch `bugID`'s timers: its pairing granted
    /// `admin` (an account computer always may).
    func canSwitchTimers(_ bugID: String) -> Bool {
        thread(bugID).flatMap { host($0.hostID) }?.scopes.contains(.admin) ?? false
    }

    /// Read the bug's timers from its computer again. An asleep Cloud
    /// computer isn't asked (a read never wakes one).
    func loadHiveSchedule(_ bugID: String) async {
        guard let backend else { return }
        if let away = hiveAway(bugID) {
            hiveSchedules[bugID] = away.away == .offline ? .failed : .asleep
            return
        }
        if hiveSchedules[bugID] == nil { hiveSchedules[bugID] = .reading }
        do {
            let json = try await backend.hiveTimers(threadID: bugID, in: self)
            let schedule = try hiveSchedule(
                snapshotJson: json, bugId: bugID, nowMs: Hive.millis(.now), utcOffsetMinutes: Hive.utcOffsetMinutes,
                paused: bug(bugID)?.paused ?? false
            )
            hiveSchedules[bugID] = .loaded(schedule)
        } catch {
            let words = hiveActionError(action: "read the timers", raw: Self.hiveRaw(error))
            let outdated = words.hasSuffix("needs an update.")
            // Keep what was read when a refresh fails.
            if case .loaded = hiveSchedules[bugID], !outdated { return }
            hiveSchedules[bugID] = outdated ? .outdated : .failed
        }
    }

    /// Turn a timer on or off (`admin`). The switch shows the flip at once
    /// and goes back when the computer refuses.
    func setHiveTimer(_ bugID: String, timer: HiveTimer, on: Bool) async {
        guard let backend, canSwitchTimers(bugID), hiveTimerFlips[timer.id] == nil else { return }
        hiveTimerFlips[timer.id] = on
        defer { hiveTimerFlips[timer.id] = nil }
        do {
            try await backend.hiveTimer(timer.id, enabled: on, threadID: bugID, in: self)
            hiveErrors[bugID] = nil
            await loadHiveSchedule(bugID)
        } catch {
            hiveErrors[bugID] = hiveActionError(
                action: on ? "turn the timer on" : "turn the timer off", raw: Self.hiveRaw(error)
            )
        }
    }

    /// The line a Schedule block shows while it lists no timers.
    func hiveScheduleLine(_ bugID: String) -> String? {
        let computer = thread(bugID).map(hivePlace) ?? "another computer"
        let status: HiveScheduleStatus
        switch hiveSchedules[bugID] ?? .reading {
        case .reading: status = .reading
        case .asleep: status = .asleep
        case .failed: status = .failed
        case .outdated: status = .outdated
        case let .loaded(schedule):
            guard schedule.timers.isEmpty, schedule.waiting.isEmpty else { return nil }
            status = .empty
        }
        return hiveScheduleStatusLine(status: status, computer: computer)
    }
}
