import SwiftUI

/// What sits under the transcript: a pending request, queued follow-ups, then
/// the composer, or an offline notice in its place.
struct ThreadDock: View {
    var thread: ThreadSummary
    var host: Host?
    @Binding var draft: String

    @Environment(Workspace.self) private var workspace
    @Environment(\.openSandbox) private var openSandbox

    var body: some View {
        VStack(spacing: 10) {
            if let pending = thread.pending {
                RequestCard(threadID: thread.id, request: pending)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            if let queue = workspace.queued[thread.id], !queue.isEmpty {
                QueueChips(threadID: thread.id, queue: queue)
            }
            // Its Cloud sandbox, when it has one (docs/design/cloud-sandboxes.md §10.3).
            if let record = workspace.sandboxRecord(thread.id) {
                SandboxDockLine(threadID: thread.id, record: record) { openSandbox?($0) }
            }
            if let host, !host.link.isOnline {
                OfflineNotice(host: host)
            } else {
                if let computer = workspace.cloudComputer(of: thread), !computer.status.running, !computer.status.busy,
                   thread.indicator != .working {
                    // MC1: sending to a stopped Cloud computer starts it.
                    Label("\(computer.name) is stopped. Sending starts it.", systemImage: "cloud")
                        .font(.ui(12.5))
                        .foregroundStyle(Palette.muted)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 8)
                }
                SlashSuggestions(draft: $draft, hostID: thread.hostID, harness: thread.model.wireHarness, threadID: thread.id)
                ThreadComposer(thread: thread, draft: $draft)
            }
        }
        // As wide as the transcript's text on an iPad; the fade spans the screen.
        .readableWidth(Metrics.readableWidth + 16)
        .padding(.horizontal, 10)
        .padding(.top, 6)
        .padding(.bottom, 6)
        .background {
            LinearGradient(stops: [.init(color: Palette.canvas.opacity(0), location: 0), .init(color: Palette.canvas, location: 0.22)], startPoint: .top, endPoint: .bottom)
                .ignoresSafeArea()
        }
        .animation(.easeInOut(duration: 0.22), value: thread.pending)
    }
}

/// Permission and question requests (`respondInput`).
struct RequestCard: View {
    var threadID: String
    var request: PendingRequest

    @Environment(Workspace.self) private var workspace
    @State private var answered = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            switch request.kind {
            case let .permission(command):
                Label("\(request.harness.name) wants to run a command", systemImage: "shield")
                    .font(.ui(13, .semibold))
                    .foregroundStyle(Palette.needsYou)
                Text(command)
                    .font(.uiMono(13, .medium))
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 11)
                    .padding(.vertical, 9)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Palette.codeBlock, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.hairline))
                    .textSelection(.enabled)
                HStack(spacing: 8) {
                    Button("Deny") { respond(.deny) }
                        .buttonStyle(CapsuleButtonStyle(kind: .ghost))
                    Button("Allow for thread") { respond(.allowForThread) }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, expand: true))
                    Button("Allow") { respond(.allow) }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary, expand: true))
                }
            case let .question(prompt, options):
                Label("\(request.harness.name) asks", systemImage: "questionmark.bubble")
                    .font(.ui(13, .semibold))
                    .foregroundStyle(Palette.needsYou)
                Text(prompt).font(.ui(15)).foregroundStyle(Palette.text)
                ForEach(options, id: \.self) { option in
                    Button(option) { respond(.answer(option)) }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 40, expand: true))
                }
                Text("Or reply below.").font(.ui(12.5)).foregroundStyle(Palette.faint)
            }
        }
        .padding(14)
        .background(Palette.requestFill, in: RoundedRectangle(cornerRadius: 22, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 22, style: .continuous).strokeBorder(Palette.requestEdge))
        .sensoryFeedback(.success, trigger: answered)
        .accessibilityElement(children: .contain)
    }

    private func respond(_ decision: Workspace.Decision) {
        answered += 1
        workspace.respond(to: threadID, decision)
    }
}

private struct QueueChips: View {
    var threadID: String
    var queue: [String]
    @Environment(Workspace.self) private var workspace

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                Text("Queued").font(.ui(12, .semibold)).foregroundStyle(Palette.faint)
                ForEach(Array(queue.enumerated()), id: \.offset) { offset, text in
                    HStack(spacing: 6) {
                        let message = Attachments.split(text)
                        if !message.paths.isEmpty {
                            Image(systemName: "paperclip").font(.system(size: 10, weight: .semibold)).foregroundStyle(Palette.muted)
                        }
                        Text(message.text).lineLimit(1).frame(maxWidth: 180)
                        Button {
                            workspace.unqueue(threadID, at: offset)
                        } label: {
                            // A 9 pt glyph, tapped within 44 pt.
                            Image(systemName: "xmark").font(.system(size: 9, weight: .bold))
                                .frame(width: 14, height: 14)
                                .hitArea(width: 14)
                        }
                        .accessibilityLabel("Remove from queue")
                    }
                    .font(.ui(12.5))
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 10)
                    .padding(.vertical, 5)
                    .frame(minHeight: 28)
                    .background(Palette.panel, in: Capsule())
                }
            }
            .padding(.horizontal, 4)
        }
    }
}

private struct OfflineNotice: View {
    var host: Host
    @Environment(Workspace.self) private var workspace

    var body: some View {
        // One of the account's Cloud computers (MC2): it says what it is
        // doing, and Start brings it back.
        let computer = workspace.accountComputer(host)
        HStack(spacing: 10) {
            Image(systemName: computer == nil ? "wifi.slash" : "cloud").foregroundStyle(Palette.muted)
            VStack(alignment: .leading, spacing: 2) {
                if let computer, !computer.status.running {
                    Text("\(host.name): \(computer.status.label.lowercased())").font(.ui(15, .medium))
                    if let error = workspace.cloudErrors[computer.id] {
                        Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger)
                    }
                } else if computer != nil {
                    Text("Connecting to \(host.name)…").font(.ui(15, .medium))
                } else {
                    Text("\(host.name) is offline").font(.ui(15, .medium))
                    if case let .offline(lastSeen) = host.link {
                        Text(Formatting.lastSeen(lastSeen).capitalizedFirst).font(.ui(12.5)).foregroundStyle(Palette.faint)
                    }
                }
            }
            Spacer()
            if let computer {
                if computer.status.busy {
                    ProgressView().controlSize(.small)
                } else if computer.status.canStart {
                    Button("Start") { Task { await workspace.accountCloudComputer(.start, computer.id) } }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary))
                        .accessibilityLabel("Start \(host.name)")
                }
            }
        }
        .padding(.horizontal, 16)
        .frame(minHeight: 58)
        .matteGlass(.flat, cornerRadius: Metrics.composerRadius)
    }
}

extension String {
    var capitalizedFirst: String { prefix(1).uppercased() + dropFirst() }
}

extension Harness {
    /// The session composer's placeholder (identity §8): "Reply to Codex…", or
    /// "Reply to your agent…" for an agent the app has no name for.
    var replyPlaceholder: String { self == .other ? "Reply to your agent…" : "Reply to \(name)…" }
}

/// The desktop composer pill: files, text, model and access chips, stop
/// while running, and send (which queues while running; long-press steers
/// now, except with files, which need a new request).
struct ThreadComposer: View {
    var thread: ThreadSummary
    @Binding var draft: String

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @FocusState private var focused: Bool
    @State private var sent = 0
    /// Why a file wasn't attached, or why the send failed.
    @State private var problem: String?
    @State private var sending = false
    @State private var dictation = DictationStage()

    private var attachments: [ComposerAttachment] { workspace.draftAttachments[thread.id] ?? [] }

    var body: some View {
        let running = thread.indicator == .working
        VStack(alignment: .leading, spacing: 0) {
            DictationFold(stage: dictation) {
                AttachmentStrip(key: thread.id, problem: $problem)
                TextField(running ? "Steer, or queue a follow-up…" : thread.model.harness.replyPlaceholder, text: $draft, axis: .vertical)
                    .font(.ui(16))
                    .foregroundStyle(Palette.text)
                    .lineLimit(1 ... 6)
                    .focused($focused)
                DictationNotice(composer: thread.id)
            }
            DictationRow(stage: dictation, spacing: 6) {
                AddMenu(key: thread.id, problem: $problem, cancel: dictation.cancel) {
                    draft = SlashCommands.start(draft)
                    focused = true
                }
                ModelButton(choice: Binding(
                    get: { thread.model },
                    set: { workspace.setModel($0, for: thread.id) }
                ), hostID: thread.hostID)
                .hiddenWhileDictating(dictation)
                .layoutPriority(-1)
                AccessMenu(access: Binding(
                    get: { thread.access },
                    set: { workspace.setAccess($0, for: thread.id) }
                ), enforcesSandbox: workspace.catalog(host: thread.hostID)?.agent(thread.model.wireHarness)?.enforcesSandbox ?? false,
                compact: true)
                .hiddenWhileDictating(dictation)
                Spacer()
                if running {
                    Button {
                        workspace.stop(thread.id)
                    } label: {
                        // Drawn at 34 pt beside Send, tapped within 44 pt.
                        RoundedRectangle(cornerRadius: 2.5).fill(Palette.text).frame(width: 11, height: 11)
                            .frame(width: 34, height: 34)
                            .background(Color.white.opacity(0.08), in: Circle())
                            .hitArea(width: 34)
                    }
                    .buttonStyle(.plain)
                    .hiddenWhileDictating(dictation)
                    // "Stop agent": the sandbox's line above has its own Stop run.
                    .accessibilityLabel("Stop agent")
                }
                DictationButton(stage: dictation)
                SendButton(
                    enabled: canSend(draft),
                    action: { send(draft, steer: false) },
                    steer: running && attachments.isEmpty ? { send(draft, steer: true) } : nil
                )
                .hiddenWhileDictating(dictation)
            }
        }
        .padding(.leading, 16)
        .padding(.trailing, 12)
        .padding(.vertical, 12)
        .matteGlass(.flat, cornerRadius: Metrics.composerRadius)
        .dictates(
            dictation, key: thread.id, draft: $draft,
            steers: running && attachments.isEmpty, takesAnother: attachments.isEmpty
        ) { text, delivery in
            guard canSend(text) else { return false }
            // Files need a new request: no steering while they're attached.
            send(text, steer: delivery == .steer && attachments.isEmpty)
            return true
        }
        .sensoryFeedback(.success, trigger: sent)
        .loadsSlashCommands(draft: draft, hostID: thread.hostID, harness: thread.model.wireHarness, threadID: thread.id, spaceID: nil)
        .onAppear {
            // Captures: the keyboard up under the dock.
            if app.demoFocusComposer {
                app.demoFocusComposer = false
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) { focused = true }
            }
        }
    }

    private func canSend(_ text: String) -> Bool {
        !sending && (!Dictation.isBlank(text) || !attachments.isEmpty)
    }

    /// `text`: the draft, or a dictated message with the draft in it.
    private func send(_ text: String, steer: Bool) {
        let files = attachments
        app.voice.releaseHold(.sent)
        guard !files.isEmpty else {
            // A dictated message goes out beside whatever the draft holds by now.
            if draft == text { draft = "" }
            sent += 1
            workspace.send(text, to: thread.id, steer: steer)
            return
        }
        // Files go up first; a failure keeps the draft and the files.
        draft = text
        sending = true
        problem = nil
        Task {
            do {
                try await workspace.send(text, attachments: files, to: thread.id)
                workspace.draftAttachments[thread.id] = nil
                if draft == text { draft = "" }
                sent += 1
            } catch {
                problem = "Couldn’t send the message. \(error.localizedDescription)"
            }
            sending = false
        }
    }
}

struct SendButton: View {
    var enabled: Bool
    var action: () -> Void
    /// While a turn runs, a long press sends now instead of queueing.
    var steer: (() -> Void)?

    var body: some View {
        Image(systemName: "arrow.up")
            .font(.system(size: 15, weight: .bold))
            .foregroundStyle(Palette.onPlate)
            .frame(width: 34, height: 34)
            .background(Palette.plate, in: Circle())
            .opacity(enabled ? 1 : 0.35)
            .frame(width: Metrics.minTarget, height: Metrics.minTarget)
            .contentShape(Circle())
            .onTapGesture { if enabled { action() } }
            .onLongPressGesture(minimumDuration: 0.4) { if enabled, let steer { steer() } }
            .accessibilityElement()
            .accessibilityLabel(steer == nil ? "Send" : "Queue")
            .accessibilityAddTraits(.isButton)
            .accessibilityAction(named: "Steer now") { if enabled { steer?() } }
            .accessibilityAction { if enabled { action() } }
    }
}

struct AccessMenu: View {
    @Binding var access: AccessMode
    /// The agent holds Read only (`AgentDescriptor.enforcesSandbox`).
    var enforcesSandbox = false
    var compact = false

    var body: some View {
        Menu {
            Picker("Access", selection: $access) {
                ForEach(AccessMode.offered(enforcesSandbox: enforcesSandbox, current: access), id: \.self) {
                    Text($0.rawValue).tag($0)
                }
            }
        } label: {
            HStack(spacing: 5) {
                Image(systemName: access == .fullAccess ? "exclamationmark.shield" : "shield")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(access == .fullAccess ? Palette.warning : Palette.muted)
                Text(compact ? access.short : access.rawValue)
                if !compact { Chevron() }
            }
            .font(.ui(compact ? 12.5 : 14, .medium))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, compact ? 10 : 12)
            .frame(height: compact ? 30 : 34)
            .background {
                if compact {
                    Capsule().fill(Color.white.opacity(0.06))
                } else {
                    Color.clear.matteGlass(.overArt, in: Capsule())
                }
            }
            .frame(minHeight: Metrics.minTarget)
        }
        .accessibilityLabel("Access: \(access.rawValue)")
    }
}
