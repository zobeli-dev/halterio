import SwiftUI

/// A session's sandbox (docs/design/cloud-sandboxes.md §10.7): what it is and
/// how long it ran, Stop and Delete, held changes, public links, and its runs,
/// each opening its Output. A session with several has a switcher at the top
/// (the first is "Sandbox", the others by name); the rest is the one picked,
/// and every call carries its name.
struct SandboxSheet: View {
    var request: SandboxSheetRequest

    @Environment(Workspace.self) private var workspace
    @State private var path: [String] = []
    /// The sandbox shown: its name, nil for the session's first.
    @State private var selected: String?

    init(request: SandboxSheetRequest) {
        self.request = request
        _selected = State(initialValue: request.sandbox)
    }
    /// A run's output wants the whole height.
    @State private var detent: PresentationDetent = .medium

    var body: some View {
        NavigationStack(path: $path) {
            SandboxSheetContent(threadID: request.threadID, selected: $selected, scrollToHeld: request.held) { runID in path.append(runID) }
                .navigationDestination(for: String.self) { runID in
                    SandboxOutputScreen(threadID: request.threadID, runID: runID, sandbox: selected)
                }
        }
        .tint(Palette.text)
        .presentationDetents([.medium, .large], selection: $detent)
        .presentationDragIndicator(.visible)
        .presentationSizing(.page)
        .presentationBackground(Palette.panel)
        .presentationCornerRadius(Metrics.sheetRadius)
        .onAppear {
            // A run opened from elsewhere is shown in the sandbox that ran it.
            if request.sandbox == nil, let runID = request.runID {
                selected = workspace.sandboxRun(request.threadID, runID: runID)?.sandbox
            }
            if let runID = request.runID, path.isEmpty { path = [runID] }
            if request.runID != nil || request.held { detent = .large }
        }
        .onChange(of: path) { if !path.isEmpty { withAnimation { detent = .large } } }
    }
}

/// The sheet's page: also what a Cloud computer's sandbox row opens.
struct SandboxSheetContent: View {
    var threadID: String
    /// The sandbox shown (its name; nil: the session's first).
    @Binding var selected: String?
    var scrollToHeld = false
    var openRun: (String) -> Void

    @Environment(Workspace.self) private var workspace
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dismiss) private var dismiss
    @State private var confirmDelete = false
    @State private var confirmDrop = false
    @State private var copied: Int?

    /// The one shown, its name (nil: the first) and where its state is kept.
    private var shown: SandboxRecord? { workspace.sandboxShown(threadID, selected) }
    private var name: String? { shown?.name }
    private var key: String { workspace.sandboxKey(threadID, name) }

    var body: some View {
        let session = workspace.sandboxRecord(threadID)
        let record = session.map { sandboxPick(record: $0, name: selected) }
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    HStack {
                        Text("Sandbox").font(.ui(17, .semibold))
                        Spacer()
                        SheetCloseButton()
                    }
                    .padding(.horizontal, 20)
                    .padding(.top, 22)
                    if let session {
                        SandboxSwitcher(tabs: sandboxSwitcher(record: session), selected: record?.name) { picked in
                            if picked != record?.name { selected = picked }
                        }
                    }
                    if let record {
                        head(record)
                        if let held = record.heldPatch {
                            heldSection(held).id("held")
                        }
                        if !record.ports.isEmpty { links(record.ports) }
                        runs(record)
                    } else if workspace.sandbox.details[key]?.loading == true {
                        ProgressView().tint(Palette.muted).frame(maxWidth: .infinity).padding(.top, 60)
                            .accessibilityLabel("Loading the sandbox")
                    } else {
                        ContentUnavailableView(
                            "This session has no sandbox", systemImage: "server.rack",
                            description: Text("One is made the first time its agent runs something in a sandbox.")
                        )
                        .padding(.top, 30)
                    }
                    Spacer().frame(height: 30)
                }
                .readableWidth()
            }
            .onAppear {
                if scrollToHeld { DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { withAnimation { proxy.scrollTo("held", anchor: .top) } } }
            }
        }
        .foregroundStyle(Palette.text)
        .background(Palette.panel)
        .toolbar(.hidden, for: .navigationBar)
        .refreshable { await workspace.loadSandbox(threadID, sandbox: name) }
        // Asks again when the record changes or another sandbox is picked,
        // and gently while it shows: every 3 s while something happens, else
        // every 15 s; never in the background.
        .task(id: "\(key)/\(record?.updatedAt ?? 0)") { await workspace.loadSandbox(threadID, sandbox: name) }
        .task(id: key) {
            while !Task.isCancelled {
                let wait = sandboxPollMs(record: workspace.sandboxRecord(threadID))
                try? await Task.sleep(for: .milliseconds(Int(wait)))
                if Task.isCancelled { return }
                if scenePhase == .active { await workspace.loadSandbox(threadID, sandbox: name) }
            }
        }
    }

    // MARK: Head

    @ViewBuilder
    private func head(_ record: SandboxRecord) -> some View {
        let detail = workspace.sandbox.details[key]
        let header = sandboxHeader(record: record, hoursUsed: detail?.runs?.hoursUsed)
        let reachable = workspace.sandboxHostReachable(threadID)
        let busy = workspace.sandbox.busy[key]
        // Through the host, or the edge while the host sleeps.
        let canAct = reachable ? workspace.sandboxScopes(threadID).contains(.drive) : (workspace.signedIn && record.sandboxId != nil)
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 12) {
                SandboxGlyph(busy: header.busy && reachable, tone: record.state == .error ? .error : .muted)
                    .frame(width: 36, height: 36)
                    .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                VStack(alignment: .leading, spacing: 3) {
                    (Text(header.state).font(.ui(17, .semibold))
                        + Text(header.size.map { " · \($0)" } ?? "").font(.ui(15)).foregroundStyle(Palette.muted))
                        .accessibilityAddTraits(.isHeader)
                    if let awake = header.awake {
                        Text(awake).font(.ui(13.5)).foregroundStyle(Palette.muted)
                    }
                }
                Spacer(minLength: 0)
            }
            if let message = header.message {
                Text(message).font(.ui(13.5)).foregroundStyle(record.state == .error ? Palette.danger : Palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !reachable {
                Label(unreachableText(record), systemImage: "moon.zzz")
                    .font(.ui(13.5)).foregroundStyle(Palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Text("A separate machine this session’s agent uses to build and test. It stops by itself when idle.")
                .font(.ui(13.5)).foregroundStyle(Palette.faint)
                .fixedSize(horizontal: false, vertical: true)
            // A deleted sandbox has nothing to stop or delete; its runs stay
            // readable below.
            if header.canStop || header.canDelete {
            HStack(spacing: 10) {
                if header.canStop {
                    Button(busy == "Stopping…" ? "Stopping…" : "Stop sandbox") {
                        Task { await workspace.stopSandbox(threadID, sandbox: name) }
                    }
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 40))
                    .disabled(busy != nil || !canAct)
                }
                if header.canDelete {
                    Button(busy == "Deleting…" ? "Deleting…" : "Delete sandbox…") { confirmDelete = true }
                        .buttonStyle(DangerTextButtonStyle())
                        .disabled(busy != nil || !canAct)
                }
                Spacer(minLength: 0)
            }
            }
            if !canAct, header.canStop || header.canDelete {
                Text(reachable
                    ? "Stopping it needs Drive access on \(workspace.sandboxHostName(threadID)). Allow it there in Settings → Remote access."
                    : "Sign in to Halterio on this phone to stop it while \(workspace.sandboxHostName(threadID)) is away.")
                    .font(.ui(12.5)).foregroundStyle(Palette.faint)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let error = workspace.sandbox.errors[key] {
                Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger).fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(16)
        .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .padding(.horizontal, 12)
        .padding(.top, 14)
        .confirmationDialog("Delete this sandbox?", isPresented: $confirmDelete, titleVisibility: .visible) {
            Button("Delete sandbox", role: .destructive) {
                let name = self.name
                let key = self.key
                Task {
                    await workspace.deleteSandbox(threadID, sandbox: name)
                    // One of several goes: the sheet stays for the others.
                    let more = (workspace.sandboxRecord(threadID)?.others.isEmpty == false)
                    if workspace.sandbox.errors[key] == nil, !more { dismiss() }
                }
            }
        } message: {
            Text("Its build caches are lost. The session’s files aren’t affected.")
        }
    }

    private func unreachableText(_ record: SandboxRecord) -> String {
        let name = workspace.sandboxHostName(threadID)
        let asleep = workspace.thread(threadID).flatMap { workspace.cloudComputer(of: $0) }.map { !$0.status.running } ?? false
        return asleep
            ? "\(name) is asleep. This is how its sandbox last reported."
            : "\(name) is offline. This is how its sandbox last reported."
    }

    // MARK: Held changes

    @ViewBuilder
    private func heldSection(_ held: SandboxHeld) -> some View {
        let busy = workspace.sandbox.busy[key]
        let reachable = workspace.sandboxHostReachable(threadID)
        let canResolve = workspace.sandboxScopes(threadID).contains(.workspace) && reachable
        // Why they were held, and whether Apply can work (not when held for
        // safety).
        let view = sandboxHeldView(held: held, runs: workspace.sandboxRunRows(threadID, sandbox: name))
        let name = workspace.sandboxHostName(threadID)
        GroupLabel(view.title)
        VStack(alignment: .leading, spacing: 0) {
            Text(view.reason)
                .font(.ui(13.5)).foregroundStyle(view.canApply ? Palette.muted : Palette.danger)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 14).padding(.vertical, 12)
            ForEach(held.files, id: \.path) { file in
                Rectangle().fill(Palette.hairline).frame(height: 1).padding(.leading, 14)
                HStack(spacing: 10) {
                    Text(file.path).font(.uiMono(12.5)).lineLimit(1).truncationMode(.head)
                    Spacer(minLength: 8)
                    Text(sandboxChangeLabel(change: file.change)).font(.ui(12.5)).foregroundStyle(Palette.faint)
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 40)
                .accessibilityElement(children: .combine)
            }
            Rectangle().fill(Palette.hairline).frame(height: 1)
            if canResolve {
                HStack(spacing: 10) {
                    if view.canApply {
                        Button(busy == "Applying…" ? "Applying…" : "Apply") {
                            Task { await workspace.resolveHeldChanges(threadID, sandbox: name, apply: true) }
                        }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 40, expand: true))
                    }
                    Button(busy == "Dropping…" ? "Dropping…" : "Drop") { confirmDrop = true }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 40, expand: true))
                }
                .disabled(busy != nil)
                .padding(12)
            } else {
                Text(!reachable
                    ? (view.canApply ? "\(name) is away. Apply or drop them once it’s back." : "\(name) is away. Drop them once it’s back.")
                    : "\(view.canApply ? "Applying" : "Dropping") them needs Workspace access on \(name). Allow it there in Settings → Remote access.")
                    .font(.ui(12.5)).foregroundStyle(Palette.faint)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(14)
            }
        }
        .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .padding(.horizontal, 12)
        .confirmationDialog("Drop these changes?", isPresented: $confirmDrop, titleVisibility: .visible) {
            Button("Drop changes", role: .destructive) { Task { await workspace.resolveHeldChanges(threadID, sandbox: name, apply: false) } }
        } message: {
            Text("The sandbox’s changes to these files are thrown away. The session’s own files stay as they are.")
        }
    }

    // MARK: Links

    @ViewBuilder
    private func links(_ ports: [SandboxPortInfo]) -> some View {
        GroupLabel("Public links")
        VStack(spacing: 0) {
            ForEach(ports, id: \.port) { port in
                if port.port != ports.first?.port { Rectangle().fill(Palette.hairline).frame(height: 1).padding(.leading, 14) }
                portRow(port)
            }
        }
        .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .padding(.horizontal, 12)
        Text("Anyone with a link can open it while the sandbox is awake.")
            .font(.ui(12.5)).foregroundStyle(Palette.faint)
            .padding(.horizontal, 22).padding(.top, 8)
    }

    private func portRow(_ port: SandboxPortInfo) -> some View {
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Port \(String(port.port))").font(.ui(15, .medium))
                        Text(port.url).font(.uiMono(12)).foregroundStyle(Palette.muted).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: 6)
                    if let url = URL(string: port.url) {
                        SwiftUI.Link(destination: url) {
                            Text("Open").font(.ui(13, .semibold)).padding(.horizontal, 12).frame(height: 30)
                                .background(Palette.selected, in: Capsule())
                                .frame(minHeight: Metrics.minTarget)
                        }
                        .accessibilityLabel("Open port \(String(port.port)) in the browser")
                    }
                    Button {
                        UIPasteboard.general.string = port.url
                        copied = Int(port.port)
                    } label: {
                        Image(systemName: copied == Int(port.port) ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 13, weight: .semibold))
                            .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(copied == Int(port.port) ? "Link copied" : "Copy the link to port \(String(port.port))")
                }
                .padding(.leading, 14).padding(.trailing, 4)
                .frame(minHeight: 56)
    }

    // MARK: Runs

    @ViewBuilder
    private func runs(_ record: SandboxRecord) -> some View {
        let rows = workspace.sandboxRunRows(threadID, sandbox: name)
        let reachable = workspace.sandboxHostReachable(threadID)
        GroupLabel("Runs")
        if rows.isEmpty {
            Text(workspace.sandbox.details[key]?.loading == true ? "Loading runs…" : "Nothing has run here yet.")
                .font(.ui(14)).foregroundStyle(Palette.muted)
                .padding(.horizontal, 22)
        } else {
            TimelineView(.periodic(from: .now, by: rows.contains { $0.endedAt == nil } && reachable ? 1 : 60)) { context in
                let now = Int64(context.date.timeIntervalSince1970 * 1000)
                VStack(spacing: 0) {
                    ForEach(Array(rows.enumerated()), id: \.element.id) { index, run in
                        if index > 0 { Rectangle().fill(Palette.hairline).frame(height: 1).padding(.leading, 14) }
                        Button { openRun(run.id) } label: {
                            HStack(alignment: .top, spacing: 10) {
                                VStack(alignment: .leading, spacing: 5) {
                                    Text(run.command).font(.uiMono(13, .medium)).lineLimit(2).truncationMode(.middle)
                                        .multilineTextAlignment(.leading)
                                    HStack(spacing: 6) {
                                        SandboxOutcomeLabel(run: run, reachable: reachable)
                                        Text(sandboxRunFacts(run: run, nowCores: record.cores, nowMs: now).joined(separator: " · "))
                                            .font(.ui(12.5)).foregroundStyle(Palette.muted).lineLimit(2)
                                    }
                                }
                                Spacer(minLength: 4)
                                Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                                    .padding(.top, 3)
                            }
                            .padding(.horizontal, 14).padding(.vertical, 12)
                            .frame(minHeight: 56)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityElement(children: .combine)
                        .accessibilityHint("Opens its output")
                    }
                }
            }
            .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .padding(.horizontal, 12)
        }
        if let error = workspace.sandbox.details[key]?.error {
            Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger)
                .padding(.horizontal, 22).padding(.top, 8)
        }
    }
}

/// The session's sandboxes, one compact button each with its state dot: the
/// first is "Sandbox", the others by name. Shown when it has more than one.
struct SandboxSwitcher: View {
    var tabs: [SandboxTab]
    var selected: String?
    var pick: (String?) -> Void

    var body: some View {
        if tabs.count > 1 {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(tabs, id: \.label) { tab in
                        let on = tab.name == selected
                        Button { pick(tab.name) } label: {
                            HStack(spacing: 7) {
                                Circle().fill(color(tab.dot)).frame(width: 7, height: 7)
                                Text(tab.label).font(.ui(13.5, on ? .semibold : .medium)).lineLimit(1)
                            }
                            .foregroundStyle(on ? Palette.text : Palette.muted)
                            .padding(.horizontal, 12)
                            .frame(height: 32)
                            .background(on ? Palette.selected : Color.clear, in: Capsule())
                            .overlay(Capsule().strokeBorder(on ? Color.clear : Palette.hairline))
                            .frame(minHeight: Metrics.minTarget)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(tab.spoken)
                        .accessibilityAddTraits(on ? [.isSelected] : [])
                    }
                }
                .padding(.horizontal, 12)
            }
            .padding(.top, 8)
        }
    }

    private func color(_ dot: SandboxDot) -> Color {
        switch dot {
        case .working: Palette.running
        case .ready: Palette.success
        case .failed: Palette.danger
        case .quiet: Palette.faint
        }
    }
}

/// A destructive action as quiet red text: Delete beside Stop.
struct DangerTextButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.ui(15, .semibold))
            .foregroundStyle(Palette.danger)
            .opacity(enabled ? (configuration.isPressed ? 0.6 : 1) : 0.4)
            .padding(.horizontal, 8)
            .frame(minHeight: Metrics.minTarget)
            .contentShape(Rectangle())
    }
}

/// A run's output (§10.4): from the host's mirror, read from the end, earlier
/// pages on request; a live run follows `WatchCloudSandboxRun` and stays at the
/// end until the person scrolls up.
struct SandboxOutputScreen: View {
    var threadID: String
    var runID: String
    /// The sandbox the sheet shows (nil: the session's first); the run's own
    /// when another of the session's sandboxes ran it.
    var sandbox: String?

    @Environment(Workspace.self) private var workspace
    @State private var buffer = SandboxOutputBuffer()
    @State private var watch: SandboxWatch?
    @State private var loading = true
    @State private var loadingEarlier = false
    @State private var error: String?
    @State private var ended: SandboxRunInfo?
    @State private var following = true
    @State private var position = ScrollPosition(edge: .bottom)
    @State private var copied = false

    private var run: SandboxRunInfo? {
        ended ?? workspace.sandboxRun(threadID, runID: runID)?.run
    }

    /// The sandbox that ran it, as far as is known.
    private var owner: String? {
        workspace.sandboxRun(threadID, runID: runID)?.sandbox ?? sandbox
    }

    var body: some View {
        let run = run
        let live = run.map { $0.endedAt == nil } ?? false
        let reachable = workspace.sandboxHostReachable(threadID)
        VStack(spacing: 0) {
            if let run {
                VStack(alignment: .leading, spacing: 6) {
                    Text(run.command).font(.uiMono(13, .medium)).lineLimit(3).textSelection(.enabled)
                    TimelineView(.periodic(from: .now, by: live ? 1 : 60)) { context in
                        HStack(spacing: 6) {
                            SandboxOutcomeLabel(run: run, reachable: reachable)
                            Text(sandboxRunFacts(run: run, nowCores: nil, nowMs: Int64(context.date.timeIntervalSince1970 * 1000)).joined(separator: " · "))
                                .font(.ui(12.5)).foregroundStyle(Palette.muted).lineLimit(1)
                        }
                    }
                    ForEach(sandboxRunNotes(run: run), id: \.self) { note in
                        Text(note).font(.ui(12.5)).foregroundStyle(Palette.muted)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.bottom, 10)
                .overlay(alignment: .bottom) { Rectangle().fill(Palette.hairline).frame(height: 1) }
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if buffer.hasEarlier {
                        Button(loadingEarlier ? "Loading earlier output…" : "Load earlier output") { Task { await loadEarlier() } }
                            .font(.ui(13.5, .semibold))
                            .foregroundStyle(Palette.text)
                            .frame(maxWidth: .infinity, minHeight: Metrics.minTarget)
                            .disabled(loadingEarlier)
                    }
                    if buffer.dropped > 0 {
                        Text("Earlier lines were let go to keep this light.").font(.ui(12)).foregroundStyle(Palette.faint)
                            .padding(.vertical, 6)
                    }
                    ForEach(Array(buffer.lines.enumerated()), id: \.offset) { _, line in
                        OutputLine(text: line)
                    }
                    if !buffer.tail.isEmpty { OutputLine(text: buffer.tail) }
                    if loading {
                        ProgressView().tint(Palette.muted).frame(maxWidth: .infinity).padding(.top, 30)
                            .accessibilityLabel("Loading output")
                    } else if buffer.isEmpty, error == nil {
                        Text(live ? "No output yet." : "No output.").font(.ui(14)).foregroundStyle(Palette.muted).padding(.top, 20)
                    }
                    if let error {
                        Text(error).font(.ui(13)).foregroundStyle(Palette.danger).padding(.top, 12)
                    }
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .textSelection(.enabled)
            }
            .scrollPosition($position)
            .onScrollGeometryChange(for: Bool.self) { geometry in
                geometry.contentOffset.y + geometry.containerSize.height >= geometry.contentSize.height - 40
            } action: { _, atEnd in
                following = atEnd
            }
            .onChange(of: buffer.version) {
                if following { position.scrollTo(edge: .bottom) }
            }
            .background(Palette.codeBlock)
        }
        .background(Palette.panel)
        .navigationTitle("Output")
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(Palette.panel, for: .navigationBar)
        .toolbar {
            ToolbarItemGroup(placement: .topBarTrailing) {
                if live, reachable, workspace.sandboxScopes(threadID).contains(.drive) {
                    Button(workspace.sandbox.busy[runID] ?? "Stop run") {
                        Task { await workspace.stopSandboxRun(threadID, runID: runID) }
                    }
                    .disabled(workspace.sandbox.busy[runID] != nil)
                    .accessibilityLabel("Stop the run")
                }
                Button {
                    UIPasteboard.general.string = buffer.text
                    copied = true
                } label: {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                }
                .accessibilityLabel(copied ? "Output copied" : "Copy the output")
                ShareLink(item: buffer.text) { Image(systemName: "square.and.arrow.up") }
                    .accessibilityLabel("Share the output")
            }
        }
        .task(id: runID) { await start() }
        // Opened straight on a run (a transcript line): the host's whole runs
        // carry its detail (the files it made executable, what it left
        // running), the record's summaries don't.
        .task(id: threadID) {
            let owner = self.owner
            if workspace.sandbox.details[workspace.sandboxKey(threadID, owner)]?.runs == nil {
                await workspace.loadSandbox(threadID, sandbox: owner)
            }
        }
        .onDisappear { watch?.cancel(); watch = nil }
    }

    /// Read the end of the output; a live run then follows from there.
    private func start() async {
        loading = true
        error = nil
        let page = SandboxOutputBuffer.page
        do {
            // The end in one read; an older host ignores fromEnd and answers
            // from 0.
            var first = try await backend()?.sandboxOutput(threadID: threadID, runID: runID, offset: 0, limit: page, fromEnd: true, in: workspace)
            if let got = first, let from = sandboxOutputEndOffset(page: got, limit: page) {
                first = try await backend()?.sandboxOutput(threadID: threadID, runID: runID, offset: from, limit: page, fromEnd: false, in: workspace)
            }
            if let first {
                buffer = SandboxOutputBuffer(offset: first.offset)
                buffer.append(offset: first.offset, first.data, next: first.nextOffset)
            }
            loading = false
            let live = first?.live ?? (run?.endedAt == nil)
            if live { follow(from: buffer.end) }
        } catch {
            loading = false
            self.error = workspace.sandboxHostReachable(threadID)
                ? "Couldn’t load the run’s output. \(error.localizedDescription)"
                : "\(workspace.sandboxHostName(threadID)) is away, and the output lives there. Try again once it’s back."
        }
    }

    /// Follows the run from `offset`. A dropped link resumes from where the
    /// host said the next output starts, a few times, before it says it lost
    /// the output.
    private func follow(from offset: UInt64, tries: Int = 0) {
        watch?.cancel()
        watch = backend()?.watchSandboxRun(threadID: threadID, runID: runID, offset: offset, in: workspace) { item in
            switch item {
            case let .output(offset, data, next): buffer.append(offset: offset, data, next: next)
            case let .end(run):
                ended = run
                watch = nil
                Task { await workspace.loadSandbox(threadID, sandbox: owner) }
            }
        } onDown: { message in
            guard watch != nil, ended == nil else { return }
            if tries < 3, workspace.sandboxHostReachable(threadID) {
                Task {
                    try? await Task.sleep(for: .seconds(1 << tries))
                    if watch != nil, ended == nil { follow(from: buffer.end, tries: tries + 1) }
                }
            } else if let message {
                error = "Lost the run’s output. \(message)"
            }
        }
    }

    private func loadEarlier() async {
        guard buffer.hasEarlier else { return }
        loadingEarlier = true
        let page = SandboxOutputBuffer.page
        let from = buffer.start > page ? buffer.start - page : 0
        following = false
        do {
            if let earlier = try await backend()?.sandboxOutput(threadID: threadID, runID: runID, offset: from, limit: buffer.start - from, fromEnd: false, in: workspace) {
                buffer.prepend(offset: earlier.offset, earlier.data)
            }
        } catch {
            self.error = "Couldn’t load the earlier output. \(error.localizedDescription)"
        }
        loadingEarlier = false
    }

    private func backend() -> (any SandboxBackend)? { workspace.backend as? any SandboxBackend }
}

/// One line of output: monospaced, wrapped like the Changes sheet's code.
private struct OutputLine: View {
    var text: String

    var body: some View {
        Text(text.isEmpty ? " " : text)
            .font(.uiMono(11.5))
            .foregroundStyle(Palette.text)
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.vertical, 1)
    }
}
