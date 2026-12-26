import SwiftUI

/// A bug's face and name over its session while there is nothing in it to
/// read (desktop `render_hive_greeting`): "Setting up <name>…" while its first
/// turn answers the kickoff Halterio sent it, else a line on what to do.
struct HiveGreetingView: View {
    var species: String
    var name: String
    var greeting: HiveGreeting

    var body: some View {
        VStack(spacing: 16) {
            HiveFaceView(species: species, side: 112)
            Text(name)
                .font(.ui(22, .semibold))
                .foregroundStyle(Palette.text)
                .multilineTextAlignment(.center)
            switch greeting {
            case .settingUp:
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small).tint(Palette.muted)
                    Text("Setting up \(name)…")
                }
                .font(.ui(15))
                .foregroundStyle(Palette.muted)
            case .untouched:
                Text("Tell it what it’s for. The sessions it starts become its crew.")
                    .font(.ui(15))
                    .foregroundStyle(Palette.muted)
                    .multilineTextAlignment(.center)
            }
        }
        .padding(.horizontal, 32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityElement(children: .combine)
    }
}

/// A bug's Overview (docs/design/hive.md §6), as a sheet over its session:
/// who it is and where it lives, whether it is paused, what needs the
/// person (with answers to tap, H10), its other conversations (H13), its
/// crew, what its crew finished (H9), its timers (H8), and the files in its
/// home on its computer (`HiveFiles`). A crew row opens that session on top
/// of the bug; a conversation opens as its own session; a file opens whole,
/// with the way back. The phone shows and answers; it makes and edits
/// nothing of the bug.
struct HiveOverviewSheet: View {
    var bugID: String
    var openCrew: (String) -> Void
    var openConversation: (String) -> Void = { _ in }

    @Environment(Workspace.self) private var workspace
    @State private var file: HiveHomeFile?
    @State private var doneOpen = false

    var body: some View {
        NavigationStack {
            Group {
                if let row = workspace.hiveRow(bugID) {
                    content(row)
                } else {
                    ContentUnavailableView("Not in the Hive", systemImage: "ladybug", description: Text("This session isn’t a bug any more."))
                }
            }
            .background(Palette.panel)
            .navigationDestination(item: $file) { file in
                HiveFileScreen(bugID: bugID, file: file)
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Palette.panel)
        .presentationCornerRadius(Metrics.sheetRadius)
        .task(id: bugID) {
            // Read again while it is on screen, like the desktop pane: the
            // home every 8 s, the timers every 32 s.
            var round = 0
            while !Task.isCancelled {
                await workspace.loadHiveHome(bugID)
                if round % 4 == 0 { await workspace.loadHiveSchedule(bugID) }
                round += 1
                try? await Task.sleep(for: .seconds(8))
            }
        }
    }

    private func content(_ row: HiveBugRow) -> some View {
        let needsYou = row.needsYouIds.compactMap { workspace.thread($0) }
        let crew = row.crewIds.compactMap { workspace.thread($0) }
        let conversations = row.threadIds.compactMap { workspace.thread($0) }
        let bugWaits = workspace.thread(bugID)?.indicator == .awaitingInput
        return ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                header(row, crewCount: crew.count)

                if let error = workspace.hiveErrors[bugID] {
                    Text(error)
                        .font(.ui(14)).foregroundStyle(Palette.danger)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                if row.paused { pausedCard(row) }

                if !row.needs.isEmpty || !needsYou.isEmpty {
                    group("Needs you") {
                        // The digest's lines first (H3b); one that names a crew
                        // session stands for it and opens it; one another
                        // conversation listed opens that conversation.
                        ForEach(Array(row.needs.enumerated()), id: \.offset) { _, need in
                            needRow(need, bugWaits: bugWaits)
                        }
                        ForEach(needsYou) { child in
                            OverviewCrewRow(child: child, urgent: true, conversation: conversationTitle(of: child)) { openCrew(child.id) }
                        }
                    }
                }
                if !conversations.isEmpty {
                    group("Conversations", count: conversations.count) {
                        ForEach(conversations) { conversation in
                            OverviewConversationRow(conversation: conversation) { openConversation(conversation.id) }
                        }
                    }
                }
                group("Crew") {
                    if crew.isEmpty {
                        Text("No crew yet. The sessions it starts join it here.")
                            .font(.ui(14)).foregroundStyle(Palette.muted)
                    }
                    ForEach(crew) { child in
                        OverviewCrewRow(child: child, urgent: false, conversation: conversationTitle(of: child)) { openCrew(child.id) }
                    }
                }
                done
                schedule
                group("Hive’s mind") { files }
            }
            .padding(.horizontal, 18)
            .padding(.bottom, 24)
        }
    }

    /// Who it is: its face, name, what it is for (H6), its kind and crew,
    /// and where it lives; Pause or Resume behind the menu.
    private func header(_ row: HiveBugRow, crewCount: Int) -> some View {
        let face = Hive.face(row.species)
        let away = workspace.hiveAway(bugID)
        return HStack(alignment: .top, spacing: 14) {
            HiveFaceView(species: row.species, side: 56, status: Hive.faceStatus(row.status))
            VStack(alignment: .leading, spacing: 3) {
                Text(row.name).font(.ui(19, .semibold)).foregroundStyle(Palette.text).lineLimit(2)
                if let purpose = row.purpose {
                    Text(purpose)
                        .font(.ui(14)).foregroundStyle(Palette.text.opacity(0.86))
                        .lineLimit(2)
                        .accessibilityLabel("For: \(purpose)")
                }
                Text("\(face.label) · \(Self.crewSize(crewCount))")
                    .font(.ui(14)).foregroundStyle(Palette.muted)
                if let place = workspace.hiveHostLine(row) {
                    Text(place).font(.ui(13)).foregroundStyle(Palette.faint).lineLimit(2)
                }
                if let away {
                    Text(hiveReachText(reach: away.reach)).font(.ui(13)).foregroundStyle(Palette.faint)
                }
            }
            Spacer(minLength: 4)
            Menu {
                Button(Hive.pauseLabel(paused: row.paused), systemImage: row.paused ? "play" : "pause") {
                    Task { await workspace.setHivePaused(bugID, paused: !row.paused) }
                }
                .disabled(workspace.hivePausing.contains(bugID))
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Palette.muted)
                    .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("Actions for \(row.name)")
        }
        .padding(.top, 8)
    }

    /// While it is paused (H11): its line, what that means, and Resume.
    private func pausedCard(_ row: HiveBugRow) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(hivePausedLine(held: row.held)).font(.ui(15, .semibold)).foregroundStyle(Palette.text)
            Text(Hive.pausedExplanation).font(.ui(13.5)).foregroundStyle(Palette.muted)
            Button("Resume") {
                Task { await workspace.setHivePaused(bugID, paused: false) }
            }
            .buttonStyle(.bordered)
            .tint(Palette.accent)
            .font(.ui(14, .semibold))
            .disabled(workspace.hivePausing.contains(bugID))
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.selected, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    @ViewBuilder
    private func needRow(_ need: HiveNeed, bugWaits: Bool) -> some View {
        if let thread = need.threadId {
            // Another conversation's question opens it; its answers stay in
            // its words.
            let title = workspace.thread(thread)?.conversationTitle ?? hiveNewConversation
            DigestNeedRow(text: need.text, suffix: hiveInConversation(title: title), opens: true) { openConversation(thread) }
        } else {
            DigestNeedRow(text: need.text, suffix: nil, opens: need.crewId != nil) {
                if let crew = need.crewId { openCrew(crew) }
            }
            if !need.choices.isEmpty {
                AnswerButtons(
                    choices: need.choices, answered: workspace.hiveAnswer(bugID, need: need), bugWaits: bugWaits
                ) { choice in
                    Task { await workspace.answer(bugID, need: need, choice: choice) }
                }
            }
        }
    }

    /// "· in “Morning check”" for a crew session one of the bug's other
    /// conversations started.
    private func conversationTitle(of child: ThreadSummary) -> String? {
        guard let parent = child.parentID, parent != bugID, let conversation = workspace.thread(parent) else { return nil }
        return hiveInConversation(title: conversation.conversationTitle)
    }

    /// Done (H9): settled crew, newest first; five, then "Show N more".
    @ViewBuilder
    private var done: some View {
        let rows = workspace.hiveDone(bugID)
        if !rows.isEmpty {
            let shown = doneOpen ? rows.count : min(rows.count, Int(hiveDoneShown()))
            group("Done", count: rows.count) {
                ForEach(rows.prefix(shown), id: \.id) { row in
                    DoneRowView(row: row) { openCrew(row.id) }
                }
                if rows.count > Int(hiveDoneShown()) {
                    Button(doneOpen ? "Show fewer" : "Show \(rows.count - shown) more") { doneOpen.toggle() }
                        .font(.ui(13.5, .medium))
                        .foregroundStyle(Palette.muted)
                        .frame(minHeight: Metrics.minTarget)
                }
            }
        }
    }

    /// Schedule (H8): the timers that message the bug, read from its
    /// computer. The switch only where the pairing allows it (`admin`).
    @ViewBuilder
    private var schedule: some View {
        let state = workspace.hiveSchedules[bugID] ?? .reading
        let count: Int? = if case let .loaded(schedule) = state { schedule.timers.count } else { nil }
        group("Schedule", count: count ?? 0) {
            if case let .loaded(schedule) = state {
                ForEach(schedule.timers, id: \.id) { timer in
                    TimerRowView(
                        timer: timer,
                        canSwitch: workspace.canSwitchTimers(bugID),
                        on: workspace.hiveTimerFlips[timer.id] ?? timer.on
                    ) { on in
                        Task { await workspace.setHiveTimer(bugID, timer: timer, on: on) }
                    }
                }
                ForEach(Array(schedule.waiting.enumerated()), id: \.offset) { _, name in
                    VStack(alignment: .leading, spacing: 3) {
                        Text(name).font(.ui(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                        Text("Waiting for your approval").font(.ui(13)).foregroundStyle(Palette.needsYou)
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                }
            }
            if let line = workspace.hiveScheduleLine(bugID) {
                Text(line).font(.ui(14)).foregroundStyle(Palette.muted)
            }
        }
    }

    @ViewBuilder
    private var files: some View {
        if let home = workspace.hiveHomes[bugID] {
            if home.files.isEmpty {
                Text("Nothing yet. Its rules, crew rules, notes and the crew’s reports land here.")
                    .font(.ui(14)).foregroundStyle(Palette.muted)
            }
            ForEach(home.files) { file in
                Button { self.file = file } label: {
                    FileCard(file: file)
                }
                .buttonStyle(.plain)
            }
        } else if let error = workspace.hiveHomeErrors[bugID] {
            Text(error).font(.ui(14)).foregroundStyle(Palette.danger)
        } else {
            ProgressView().tint(Palette.muted).frame(maxWidth: .infinity)
        }
    }

    private func group<Content: View>(_ title: String, count: Int = 0, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Text(title.uppercased())
                    .font(.sectionLabel)
                    .tracking(0.9)
                    .foregroundStyle(Palette.muted)
                if count > 0 {
                    Text("\(count)").font(.sectionLabel).foregroundStyle(Palette.faint)
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            content()
        }
    }

    static func crewSize(_ count: Int) -> String {
        switch count {
        case 0: "no crew yet"
        case 1: "1 in the crew"
        default: "\(count) in the crew"
        }
    }
}

/// What a conversation without a title is called (H13).
let hiveNewConversation = "New conversation"

extension ThreadSummary {
    /// A bug's conversation's title (desktop `threads::thread_title`): the
    /// computer's own on one line, else "New conversation".
    var conversationTitle: String {
        let own = (rawTitle ?? title).split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return own.isEmpty ? hiveNewConversation : own
    }
}

/// A "Needs you" line of the bug's digest.
private struct DigestNeedRow: View {
    var text: String
    /// "· in “Morning check”" for a line another conversation listed.
    var suffix: String?
    var opens: Bool
    var open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Circle().fill(Palette.needsYou).frame(width: 7, height: 7)
                VStack(alignment: .leading, spacing: 3) {
                    Text(text)
                        .font(.ui(14.5))
                        .foregroundStyle(Palette.text)
                        .multilineTextAlignment(.leading)
                    if let suffix {
                        Text(suffix).font(.ui(12.5)).foregroundStyle(Palette.faint).lineLimit(1)
                    }
                }
                Spacer(minLength: 6)
                if opens {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(Palette.faint)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .background(Palette.requestFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Palette.requestEdge))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // A line that names no crew session opens nothing, but reads as fully.
        .allowsHitTesting(opens)
    }
}

/// The answers a "Needs you" line offers (H10), as buttons under it. A tap
/// sends the bug the line and the answer, once; the chosen one stays
/// filled, the others go quiet. While the bug itself waits on an answer,
/// they take no tap.
private struct AnswerButtons: View {
    var choices: [String]
    var answered: HiveAnswer?
    var bugWaits: Bool
    var send: (String) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            FlowRow(spacing: 6) {
                ForEach(choices, id: \.self) { choice in
                    let chosen = answered?.choice == choice
                    Button { send(choice) } label: {
                        Text(choice)
                            .font(.ui(14, .medium))
                            .lineLimit(1)
                            .padding(.horizontal, 12)
                            .frame(minHeight: 34)
                            .foregroundStyle(chosen ? Palette.onPlate : Palette.text)
                            .background(chosen ? Palette.plate : Palette.selected, in: Capsule())
                            .overlay(Capsule().strokeBorder(Palette.edge))
                            .opacity(answered != nil && !chosen ? 0.45 : 1)
                    }
                    .buttonStyle(.plain)
                    // Answered: the chosen one stays filled (not dimmed), none take a tap.
                    .allowsHitTesting(answered == nil)
                    .disabled(answered == nil && bugWaits)
                    .accessibilityAddTraits(chosen ? .isSelected : [])
                }
            }
            if let answered {
                Text("Sent: \(answered.choice)").font(.ui(12.5)).foregroundStyle(Palette.faint)
            } else if bugWaits {
                Text("Answer its question first").font(.ui(12.5)).foregroundStyle(Palette.faint)
            }
        }
        .padding(.leading, 17)
        .padding(.bottom, 4)
    }
}

/// A row of buttons that wraps.
struct FlowRow: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        var x: CGFloat = 0, y: CGFloat = 0, line: CGFloat = 0, widest: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: width, height: nil))
            if x > 0, x + size.width > width {
                y += line + spacing
                x = 0
                line = 0
            }
            x += size.width + spacing
            line = max(line, size.height)
            widest = max(widest, x - spacing)
        }
        return CGSize(width: min(widest, width), height: y + line)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX, y = bounds.minY, line: CGFloat = 0
        for view in subviews {
            let size = view.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil))
            if x > bounds.minX, x + size.width > bounds.maxX {
                y += line + spacing
                x = bounds.minX
                line = 0
            }
            view.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: min(size.width, bounds.width), height: size.height))
            x += size.width + spacing
            line = max(line, size.height)
        }
    }
}

/// One of the bug's other conversations (H13): it opens as its own session.
private struct OverviewConversationRow: View {
    var conversation: ThreadSummary
    var open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(spacing: 10) {
                Image(systemName: "bubble.left")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(HiveFaceView.statusColor(conversation.indicator))
                    .frame(width: 22)
                Text(conversation.conversationTitle)
                    .font(.ui(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                Spacer(minLength: 8)
                if let pill = Hive.word(conversation.indicator) {
                    SideChatPill(indicator: conversation.indicator, label: pill)
                } else {
                    Text(Formatting.age(conversation.updatedAt)).font(.uiMono(12)).foregroundStyle(Palette.faint)
                }
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Palette.faint)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 50)
            .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }
}

/// A settled crew session (H9): its title, the first line of its report
/// (or "No report kept"), its pull request and when it finished.
private struct DoneRowView: View {
    var row: HiveDoneRow
    var open: () -> Void

    var body: some View {
        Button(action: open) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark.circle")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(Palette.success)
                    Text(row.title).font(.ui(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                    Spacer(minLength: 8)
                    Text(row.age).font(.uiMono(12)).foregroundStyle(Palette.faint)
                }
                Text(row.line ?? "No report kept")
                    .font(.ui(13.5))
                    .foregroundStyle(row.line == nil ? Palette.faint : Palette.muted)
                    .lineLimit(2)
                    .multilineTextAlignment(.leading)
                if let label = row.pullRequestLabel {
                    // Shown, not linked: it came from a report an agent wrote.
                    Label(label, systemImage: "arrow.triangle.pull")
                        .font(.uiMono(12, .medium))
                        .foregroundStyle(Palette.muted)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 3)
                        .background(Palette.selected, in: Capsule())
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }
}

/// One timer (H8): its name, when it fires, what it does next, and its
/// switch, or "On"/"Off" where the phone may not switch it.
private struct TimerRowView: View {
    var timer: HiveTimer
    var canSwitch: Bool
    var on: Bool
    var flip: (Bool) -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                Text(timer.name).font(.ui(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                Text(timer.when).font(.ui(13)).foregroundStyle(Palette.muted).lineLimit(2)
                Text(timer.line)
                    .font(.ui(13))
                    .foregroundStyle(timer.problem ? Palette.danger : Palette.faint)
                    .lineLimit(2)
            }
            Spacer(minLength: 8)
            if canSwitch {
                Toggle(isOn: Binding(get: { on }, set: { flip($0) })) { EmptyView() }
                    .labelsHidden()
                    .tint(Palette.accent)
                    .accessibilityLabel(on ? "Turn off \(timer.name)" : "Turn on \(timer.name)")
            } else if on {
                // Off, paused or stopped: its line already says so.
                Text("On").font(.ui(13, .medium)).foregroundStyle(Palette.text)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .accessibilityElement(children: .combine)
    }
}

/// A file of the bug's home: its name, kind and age ("playbook · 2d"),
/// and how it starts; a tidied `NOTES.md` says so first (H14).
private struct FileCard: View {
    var file: HiveHomeFile

    var body: some View {
        let now = Hive.millis(.now)
        let note = hiveCardNote(file: file, nowMs: now, utcOffsetMinutes: Hive.utcOffsetMinutes)
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Text(file.title).font(.ui(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                Spacer(minLength: 8)
                if !note.isEmpty {
                    Text(note).font(.uiMono(12)).foregroundStyle(Palette.faint).lineLimit(1)
                }
            }
            if let tidied = hiveTidyLine(file: file, nowMs: now, utcOffsetMinutes: Hive.utcOffsetMinutes) {
                Text(tidied).font(.ui(13.5, .medium)).foregroundStyle(Palette.muted)
            }
            if !file.preview.isEmpty {
                Text(file.preview)
                    .font(.ui(13.5)).foregroundStyle(Palette.muted)
                    .lineLimit(file.tidied == nil ? 3 : 2)
                    .multilineTextAlignment(.leading)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .contentShape(Rectangle())
    }
}

/// A crew row; a long press offers what the desktop's crew menu does that
/// a phone can (H3b): open it, stop it while it runs, settle it.
private struct OverviewCrewRow: View {
    var child: ThreadSummary
    var urgent: Bool
    /// "· in “Morning check”" when one of the bug's other conversations
    /// started it (H13).
    var conversation: String? = nil
    var open: () -> Void

    @Environment(Workspace.self) private var workspace

    var body: some View {
        row
            .contextMenu {
                Button("Open", systemImage: "arrow.up.right") { open() }
                if child.indicator == .working {
                    Button("Stop", systemImage: "stop.fill") { workspace.stop(child.id) }
                }
                Button("Settle", systemImage: "checkmark.circle") { workspace.archive(child.id) }
            }
    }

    private var row: some View {
        Button(action: open) {
            HStack(spacing: 10) {
                ProviderBadge(harness: child.model.harness)
                VStack(alignment: .leading, spacing: 3) {
                    Text(child.title).font(.ui(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                    if let conversation {
                        Text(conversation).font(.ui(12.5)).foregroundStyle(Palette.faint).lineLimit(1)
                    }
                    if urgent, let ask = SideChatNotice.ask(child.pending) {
                        Text(ask).font(.ui(13)).foregroundStyle(Palette.muted).lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                if let pill = Hive.word(child.indicator) {
                    SideChatPill(indicator: child.indicator, label: pill)
                } else {
                    Text(Formatting.age(child.updatedAt)).font(.uiMono(12)).foregroundStyle(Palette.faint)
                }
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Palette.faint)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 54)
            .background(urgent ? Palette.requestFill : Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay {
                if urgent {
                    RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Palette.requestEdge)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }
}

/// One file of a bug's home, whole, drawn as Markdown like the desktop's.
private struct HiveFileScreen: View {
    var bugID: String
    var file: HiveHomeFile

    @Environment(Workspace.self) private var workspace
    @State private var content: String?
    @State private var error: String?

    var body: some View {
        ScrollView {
            Group {
                if let content {
                    // Drawn as the transcript draws Markdown (H3b).
                    MarkdownBlocks(text: content, bodySize: 15)
                        .textSelection(.enabled)
                } else if let error {
                    Text(error).font(.ui(14)).foregroundStyle(Palette.danger)
                } else {
                    ProgressView().tint(Palette.muted)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(18)
        }
        .background(Palette.panel)
        .navigationTitle(file.title)
        .navigationBarTitleDisplayMode(.inline)
        .task(id: file.name) {
            do {
                content = try await workspace.hiveFile(bugID, name: file.name).content
            } catch {
                self.error = "Couldn’t read \(file.title). \(error.localizedDescription)"
            }
        }
    }
}
