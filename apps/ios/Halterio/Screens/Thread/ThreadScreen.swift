import SwiftUI

struct ThreadScreen: View {
    var threadID: String
    var showChangesOnAppear = false
    var showSideChatsOnAppear = false

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @State private var showChanges = false
    @State private var showSideChats = false
    @State private var sandboxSheet: SandboxSheetRequest?

    /// The composer's text, kept by the app so a resize keeps it.
    private var draft: Binding<String> {
        Binding(get: { app.drafts[threadID] ?? "" }, set: { app.drafts[threadID] = $0.isEmpty ? nil : $0 })
    }

    var body: some View {
        content
            .onAppear {
                workspace.open(threadID)
                if showChangesOnAppear { showChanges = true }
                if showSideChatsOnAppear { showSideChats = true }
                if let request = app.demoSandboxSheet, request.threadID == threadID {
                    app.demoSandboxSheet = nil
                    sandboxSheet = request
                }
            }
            .onDisappear {
                workspace.close(threadID)
            }
    }

    /// Close the bug's Overview. An error it showed goes with it, so the
    /// Hive row doesn't raise it again as an alert.
    private func closeOverview() {
        workspace.hiveErrors[threadID] = nil
        app.hiveOverview = nil
    }

    /// Project, branch and where it runs; on a Cloud computer its name goes
    /// before the (long, generated) branch, so it isn't cut off (MC1).
    private func placeLine(_ thread: ThreadSummary) -> [String?] {
        let place = workspace.placeName(of: thread)
        return thread.onCloudComputer
            ? [thread.project.name, place, thread.branch]
            : [thread.project.name, thread.branch, place]
    }

    @ViewBuilder
    private var content: some View {
        if let thread = workspace.thread(threadID) {
            let host = workspace.host(thread.hostID)
            let entries = workspace.transcripts[threadID] ?? []
            let family = workspace.family(threadID)
            let parent = thread.parentID.flatMap { workspace.thread($0) }
            let continuation = workspace.continuation(threadID)
            let bug = workspace.bug(threadID)
            let greeting = workspace.hiveGreeting(threadID)
            // In the Hive (not settled): its crew is in its Overview.
            let hiveRow = workspace.hiveRow(threadID)
            let sandbox = workspace.sandboxRecord(threadID)
            // Which run each `sandbox_run` line is (§10.6).
            let matches = sandbox == nil ? [:] : workspace.sandboxMatches(threadID)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    ForEach(entries) { entry in
                        TranscriptRow(entry: entry, streaming: thread.indicator == .working && entry.id == entries.last?.id, sessionID: threadID, sandboxMatches: matches)
                    }
                    if greeting == nil, thread.indicator == .working, entries.last.map(\.isUser) ?? true {
                        ThinkingRow(activity: thread.activity)
                    }
                    // Why it couldn't start (a Cloud computer's refusal, MC1).
                    if thread.indicator == .errored, let failure = thread.activity {
                        Text(failure).font(.ui(14)).foregroundStyle(Palette.danger)
                    }
                }
                .padding(.horizontal, 18)
                .padding(.top, 14)
                .padding(.bottom, 12)
                // On an iPad the lines stay a readable length.
                .readableWidth()
            }
            .overlay {
                // A bug with nothing to read yet: its face, its name, and
                // "Setting up" while it answers the kickoff (H3).
                if let bug, let greeting {
                    HiveGreetingView(species: bug.species, name: hiveRow?.name ?? thread.title, greeting: greeting)
                        .background(Palette.canvas)
                }
            }
            .defaultScrollAnchor(.bottom)
            // Stay at the end when the dock grows (a side chat's notice or a
            // request card arriving while the session is open).
            .defaultScrollAnchor(.bottom, for: .sizeChanges)
            .scrollDismissesKeyboard(.interactively)
            .safeAreaInset(edge: .bottom, spacing: 0) {
                VStack(spacing: 0) {
                    if let id = family?.blocked, let child = workspace.thread(id) {
                        SideChatNotice(child: child) { app.openSideChat(id, parent: threadID) }
                            .padding(.horizontal, 10)
                            .padding(.top, 6)
                            .transition(.move(edge: .bottom).combined(with: .opacity))
                    }
                    ThreadDock(thread: thread, host: host, draft: draft)
                }
                .animation(.easeInOut(duration: 0.22), value: family?.blocked)
            }
            .background(Palette.canvas)
            .screenHeader(ScreenHeader(
                title: thread.title,
                subtitle: (parent.map { ["Side chat of \($0.title)", thread.branch] } ?? [continuation?.from] + placeLine(thread))
                    .compactMap { $0 }.joined(separator: " · ")
            ) {
                if let hiveRow {
                    Button { app.hiveOverview = threadID } label: {
                        HiveFaceView(species: hiveRow.species, side: 30, status: Hive.faceStatus(hiveRow.status))
                            .frame(minWidth: Metrics.minTarget, minHeight: Metrics.minTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Overview")
                }
                if hiveRow == nil, let family, !family.sideChats.isEmpty {
                    Button { showSideChats = true } label: {
                        HStack(spacing: 5) {
                            Image(systemName: "bubble.left.and.bubble.right")
                                .font(.system(size: 11, weight: .semibold))
                            Text("\(family.sideChats.count)")
                            if family.rollupNeedsYou != nil {
                                Circle().fill(Palette.needsYou).frame(width: 6, height: 6)
                            }
                        }
                        .font(.uiMono(12.5, .medium))
                        .foregroundStyle(family.rollupNeedsYou == nil ? Palette.text : Palette.needsYou)
                        .fixedSize()
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .frame(minHeight: 30)
                        .background(Palette.panel, in: Capsule())
                        .overlay(Capsule().strokeBorder(Palette.edge))
                        .frame(minHeight: Metrics.minTarget)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Side chats, \(family.sideChats.count)\(family.rollupNeedsYou.map { ", \($0)" } ?? "")")
                }
                if let number = thread.pullRequest, let url = thread.pullRequestURL {
                    Button { app.push(.pullRequest(url: url, hostID: thread.hostID)) } label: {
                        Label("#\(number)", systemImage: "arrow.triangle.pull")
                            .labelStyle(.titleAndIcon)
                            .font(.uiMono(12.5, .medium))
                            .foregroundStyle(Palette.text)
                            .fixedSize()
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .frame(minHeight: 30)
                            .background(Palette.panel, in: Capsule())
                            .overlay(Capsule().strokeBorder(Palette.edge))
                            .frame(minHeight: Metrics.minTarget)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Pull request \(number)")
                }
                if thread.additions + thread.deletions > 0 {
                    Button { showChanges = true } label: {
                        DiffCounts(additions: thread.additions, deletions: thread.deletions, font: .uiMono(12.5, .medium))
                            .fixedSize()
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .frame(minHeight: 30)
                            .background(Palette.panel, in: Capsule())
                            .overlay(Capsule().strokeBorder(Palette.edge))
                            .frame(minHeight: Metrics.minTarget)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Changes")
                }
                Menu {
                    if hiveRow != nil {
                        Button("Overview", systemImage: "square.grid.2x2") { app.hiveOverview = threadID }
                    }
                    Button("Changes", systemImage: "plusminus") { showChanges = true }
                    if sandbox != nil {
                        Button("Sandbox", systemImage: "server.rack") { sandboxSheet = SandboxSheetRequest(threadID: threadID) }
                    }
                    if let family, !family.sideChats.isEmpty {
                        Button("Side chats", systemImage: "bubble.left.and.bubble.right") { showSideChats = true }
                    }
                    if let parent {
                        Button("Open \(parent.title)", systemImage: "arrow.turn.left.up") { app.openThread(parent.id) }
                    }
                    ForEach(continuation?.open ?? [], id: \.chatId) { other in
                        Button(other.label, systemImage: "laptopcomputer.and.arrow.down") { app.openThread(other.chatId) }
                    }
                    if let number = thread.pullRequest, let url = thread.pullRequestURL {
                        Button("Pull request #\(number)", systemImage: "arrow.triangle.pull") {
                            app.push(.pullRequest(url: url, hostID: thread.hostID))
                        }
                    }
                    Button("Copy link", systemImage: "link") {
                        UIPasteboard.general.string = "halterio://thread/\(thread.hostID)/\(thread.id)"
                    }
                    // A bug in the Hive never settles (docs/design/hive.md §2).
                    if workspace.bug(thread.id) == nil {
                        Button("Settle", systemImage: "checkmark.circle") { workspace.archive(thread.id) }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(Palette.text)
                        .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("More")
            })
            .environment(\.openSandbox) { sandboxSheet = $0 }
            .sheet(item: $sandboxSheet) { SandboxSheet(request: $0) }
            .sheet(isPresented: $showSideChats) {
                SideChatsSheet(parentID: threadID) { child in
                    showSideChats = false
                    app.openSideChat(child, parent: threadID)
                }
            }
            .sheet(isPresented: Binding(
                get: { app.hiveOverview == threadID },
                set: { if !$0, app.hiveOverview == threadID { closeOverview() } }
            )) {
                HiveOverviewSheet(bugID: threadID) { child in
                    closeOverview()
                    app.openSideChat(child, parent: threadID)
                } openConversation: { conversation in
                    // A bug's other conversation (H13) is a session of its own.
                    closeOverview()
                    app.openThread(conversation)
                }
            }
            .sheet(isPresented: $showChanges) {
                ChangesSheet(threadID: threadID, draft: draft) {
                    showChanges = false
                    if let url = thread.pullRequestURL {
                        app.push(.pullRequest(url: url, hostID: thread.hostID))
                    }
                }
            }
        } else if workspace.isDemo || !workspace.hosts.isEmpty && workspace.hosts.allSatisfy({ $0.link.isOnline }) {
            ContentUnavailableView("Session not found", systemImage: "questionmark.bubble", description: Text("It may have been archived on its computer."))
                .background(Palette.canvas)
        } else {
            ProgressView("Connecting…").tint(Palette.muted).frame(maxWidth: .infinity, maxHeight: .infinity).background(Palette.canvas)
        }
    }
}

private extension TranscriptEntry {
    var isUser: Bool {
        switch self {
        case .user, .kickoff: true
        default: false
        }
    }
}

struct TranscriptRow: View {
    var entry: TranscriptEntry
    var streaming: Bool
    /// The session it is in: a bug's proposal names the bug (§7).
    var sessionID = ""
    /// Which run each `sandbox_run` line is, by the line's key.
    var sandboxMatches: [String: SandboxRunInfo] = [:]

    var body: some View {
        switch entry {
        case let .user(_, text):
            // Files ride in a trailer the agent reads: shown as chips.
            let message = Attachments.split(text)
            VStack(alignment: .trailing, spacing: 6) {
                Text(message.text)
                    .font(.chatBody)
                    .foregroundStyle(Palette.text)
                    .lineSpacing(3)
                    .padding(.horizontal, 15)
                    .padding(.vertical, 10)
                    .background(Palette.selected, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
                    .textSelection(.enabled)
                if !message.paths.isEmpty {
                    MessageAttachments(paths: message.paths, threadID: sessionID)
                }
            }
            .frame(maxWidth: .infinity, alignment: .trailing)
            .padding(.leading, 48)
        case let .assistant(_, text):
            VStack(alignment: .leading, spacing: 4) {
                MarkdownBlocks(text: text, bodySize: 16)
                if streaming {
                    Rectangle().fill(Palette.running).frame(width: 2, height: 17)
                        .accessibilityHidden(true)
                }
            }
        case let .tools(_, lines):
            if lines.contains(where: { $0.sandbox?.tool == .run }) {
                ToolSteps(lines: lines, threadID: sessionID, matches: sandboxMatches)
            } else {
                ToolRail(lines: lines)
            }
        case .kickoff:
            EmptyView()
        case let .hiveProposal(_, proposal):
            HiveProposalCard(proposal: proposal, sessionID: sessionID)
        }
    }
}

/// Inline markdown (code, bold, links) in Hanken Grotesk, with code in JetBrains Mono.
struct MarkdownText: View {
    var text: String

    var body: some View {
        Text(Self.attributed(text))
            // MB-4: http(s) links only, never `halterio://pair` or another app's scheme.
            .environment(\.openURL, SafeLinks.webLinksOnly)
            .font(.chatBody)
            .foregroundStyle(Palette.text)
            .lineSpacing(5)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Cached by text and size (`MarkdownCache`): a row draws again on
    /// every streamed frame.
    static func attributed(_ text: String, codeSize: CGFloat = 14) -> AttributedString {
        MarkdownCache.attributed(text, codeSize: codeSize, make: parse)
    }

    private static func parse(_ text: String, codeSize: CGFloat) -> AttributedString {
        var result = (try? AttributedString(
            markdown: text,
            options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        )) ?? AttributedString(text)
        for run in result.runs {
            let intent = run.inlinePresentationIntent ?? []
            if intent.contains(.code) {
                result[run.range].font = .uiMono(codeSize, .medium)
                result[run.range].backgroundColor = Palette.codeWash
            } else if intent.contains(.stronglyEmphasized) {
                result[run.range].font = .ui(codeSize + 2, .semibold)
            }
        }
        return result
    }
}

/// The desktop's activity rail, collapsed on the phone: one quiet summary
/// line per group ("Read 3 files · Ran 2 commands"). Tap to list the steps,
/// tap a step for its output.
struct ToolRail: View {
    var lines: [ToolLine]
    @State private var open = false
    @State private var expanded: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button {
                withAnimation(.easeInOut(duration: 0.2)) { open.toggle() }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: failed > 0 ? "exclamationmark.triangle" : "square.stack.3d.up")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(failed > 0 ? Palette.danger : Palette.faint)
                        .frame(width: 14)
                    Text(Self.summary(lines))
                        .foregroundStyle(Palette.muted)
                        .lineLimit(1)
                    if failed > 0 {
                        Text("· \(failed) failed").foregroundStyle(Palette.danger)
                    }
                    Spacer(minLength: 6)
                    DiffCounts(additions: lines.reduce(0) { $0 + $1.additions }, deletions: lines.reduce(0) { $0 + $1.deletions }, font: .uiMono(12))
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .semibold))
                        .foregroundStyle(Palette.faint)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .font(.ui(13.5))
                .frame(minHeight: 32)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Self.summary(lines))
            .accessibilityHint(open ? "Hides the steps" : "Shows the steps")

            if open {
                ForEach(lines) { line in step(line) }
                    .transition(.opacity)
            }
        }
        .padding(.leading, 12)
        .overlay(alignment: .leading) {
            Rectangle().fill(Palette.selected).frame(width: 2)
        }
        .padding(.leading, 2)
    }

    private var failed: Int { lines.filter(\.failed).count }

    /// "Read 3 files · Edited 2 files · Ran 4 commands"; a lone step reads as itself.
    static func summary(_ lines: [ToolLine]) -> String {
        if lines.count == 1, let line = lines.first {
            return line.verb == .sandbox ? "Sandbox · \(line.subject)" : "\(line.verb.rawValue) \(line.subject)"
        }
        var counts: [(ToolLine.Verb, Int)] = []
        for line in lines {
            if let index = counts.firstIndex(where: { $0.0 == line.verb }) { counts[index].1 += 1 } else { counts.append((line.verb, 1)) }
        }
        return counts.map { verb, count in
            switch verb {
            case .read: "Read \(count) \(count == 1 ? "file" : "files")"
            case .edited: "Edited \(count) \(count == 1 ? "file" : "files")"
            case .ran: "Ran \(count) \(count == 1 ? "step" : "steps")"
            case .searched: "Searched \(count) \(count == 1 ? "time" : "times")"
            case .sandbox: "Used the sandbox \(count) \(count == 1 ? "time" : "times")"
            }
        }.joined(separator: " · ")
    }

    private func step(_ line: ToolLine) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Button {
                guard line.detail != nil else { return }
                withAnimation(.easeInOut(duration: 0.18)) {
                    if expanded.contains(line.id) { expanded.remove(line.id) } else { expanded.insert(line.id) }
                }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: symbol(line))
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(line.failed ? Palette.danger : Palette.faint)
                        .frame(width: 14)
                    Text(line.verb.rawValue).foregroundStyle(line.failed ? Palette.danger : Palette.muted)
                    Text(line.subject)
                        .font(.uiMono(12.5))
                        .foregroundStyle(Palette.text)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer(minLength: 6)
                    DiffCounts(additions: line.additions, deletions: line.deletions, font: .uiMono(12))
                }
                .font(.ui(13.5))
                .frame(minHeight: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if expanded.contains(line.id), let detail = line.detail {
                Text(detail)
                    .font(.uiMono(12))
                    .foregroundStyle(Palette.muted)
                    .padding(10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Palette.toolOutput, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .textSelection(.enabled)
            }
        }
    }

    private func symbol(_ line: ToolLine) -> String {
        switch line.verb {
        case .read: "doc.text"
        case .edited: "pencil"
        case .ran: "terminal"
        case .searched: "magnifyingglass"
        case .sandbox: "server.rack"
        }
    }
}

private struct ThinkingRow: View {
    var activity: String?
    @State private var phase = false

    var body: some View {
        HStack(spacing: 8) {
            Circle().fill(Palette.running).frame(width: 6, height: 6).opacity(phase ? 0.3 : 1)
            Text(activity ?? "Thinking…").font(.ui(14)).foregroundStyle(Palette.faint)
        }
        .onAppear {
            withAnimation(.easeInOut(duration: 0.8).repeatForever()) { phase = true }
        }
    }
}
