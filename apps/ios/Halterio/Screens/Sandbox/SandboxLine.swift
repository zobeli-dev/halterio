import SwiftUI

/// What opens the Sandbox sheet: the session, and where to land in it.
struct SandboxSheetRequest: Identifiable, Hashable {
    var threadID: String
    /// Open this run's Output on top.
    var runID: String?
    /// Scroll to the held changes.
    var held = false
    /// Which of the session's sandboxes to show: its name, nil for the first.
    var sandbox: String?

    init(threadID: String, runID: String? = nil, held: Bool = false, sandbox: String? = nil) {
        self.threadID = threadID
        self.runID = runID
        self.held = held
        self.sandbox = sandbox
    }

    var id: String { "\(threadID)/\(sandbox ?? "")/\(runID ?? "")/\(held)" }
}

extension EnvironmentValues {
    /// Opens a session's Sandbox sheet (the transcript's sandbox lines).
    @Entry var openSandbox: (@MainActor (SandboxSheetRequest) -> Void)? = nil
}

/// The sandbox's line in a session's dock (docs/design/cloud-sandboxes.md
/// §10.3): what it does now in one line, Stop while a run goes, and a second
/// short line when changes were held back. Tapping opens the Sandbox sheet.
/// With several sandboxes the line counts them ("3 sandboxes · 2 running").
struct SandboxDockLine: View {
    var threadID: String
    var record: SandboxRecord
    var open: (SandboxSheetRequest) -> Void

    @Environment(Workspace.self) private var workspace

    var body: some View {
        let reachable = workspace.sandboxHostReachable(threadID)
        let full = sandboxLine(record: record)
        // The host asleep or offline: the line says what it last said, and
        // nothing spins or stops.
        let line = reachable ? full : SandboxLine(
            lead: full.lead, command: full.command, size: full.size, since: nil, background: full.background,
            message: full.message ?? "as last reported", busy: false,
            tone: full.tone == .running ? .muted : full.tone, stopRunId: nil, held: full.held,
            trail: full.trail, heldSandbox: full.heldSandbox, count: full.count
        )
        let stopping = line.stopRunId.flatMap { workspace.sandbox.busy[$0] } != nil
        VStack(spacing: 2) {
            HStack(spacing: 6) {
                Button { open(SandboxSheetRequest(threadID: threadID)) } label: {
                    HStack(spacing: 8) {
                        SandboxGlyph(busy: line.busy, tone: line.tone)
                        lineText(line)
                        Spacer(minLength: 0)
                    }
                    .frame(minHeight: Metrics.minTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(spoken(line))
                .accessibilityHint("Opens the sandbox")
                if let runID = line.stopRunId {
                    Button {
                        Task { await workspace.stopSandboxRun(threadID, runID: runID) }
                    } label: {
                        Text(stopping ? "Stopping…" : "Stop run")
                            .font(.ui(13, .semibold))
                            .foregroundStyle(Palette.text)
                            .padding(.horizontal, 12)
                            .frame(height: 30)
                            .background(Palette.selected, in: Capsule())
                            .frame(minHeight: Metrics.minTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(stopping)
                    .accessibilityLabel("Stop the run in the sandbox")
                }
            }
            if let held = line.held {
                Button { open(SandboxSheetRequest(threadID: threadID, held: true, sandbox: line.heldSandbox)) } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "doc.badge.clock")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(Palette.muted)
                            .frame(width: 18)
                        Text(held).font(.ui(13)).foregroundStyle(Palette.muted).lineLimit(1)
                        Spacer(minLength: 0)
                        Text("Review").font(.ui(13, .semibold)).foregroundStyle(Palette.text)
                    }
                    .frame(minHeight: Metrics.minTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(held). Review")
            }
            if let error = line.stopRunId.flatMap({ workspace.sandbox.errors[$0] }) {
                Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger).frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, 6)
        .background(Palette.panel.opacity(0.92), in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Palette.hairline))
    }

    @ViewBuilder
    private func lineText(_ line: SandboxLine) -> some View {
        let tone: Color = line.tone == .error ? Palette.danger : Palette.text
        if let since = line.since {
            TimelineView(.periodic(from: .now, by: 1)) { context in
                text(line, tone: tone, now: context.date)
            }
        } else {
            text(line, tone: tone, now: nil)
        }
    }

    /// The state and command take what room is left; the time and counts
    /// after them never get cut.
    private func text(_ line: SandboxLine, tone: Color, now: Date?) -> some View {
        var meta: [String] = []
        if let size = line.size, line.command == nil { meta.append(size) }
        if let since = line.since, let now {
            meta.append(sandboxDurationText(ms: Int64(now.timeIntervalSince1970 * 1000) - since))
        }
        if let background = line.background { meta.append(background) }
        if let trail = line.trail { meta.append(trail) }
        return HStack(spacing: 0) {
            if let command = line.command {
                // The command alone is cut, in its middle, to the room left: its
                // start and end both show, and nothing is cut twice.
                (Text(line.lead).font(.ui(13.5, .medium)).foregroundStyle(tone)
                    + Text(" · ").font(.ui(13.5)).foregroundStyle(Palette.faint))
                    .lineLimit(1)
                    .fixedSize()
                Text(sandboxMiddleTruncate(value: command, max: 500))
                    .font(.uiMono(12.5, .medium)).foregroundStyle(Palette.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
            } else {
                (Text(line.lead).font(.ui(13.5, .medium)).foregroundStyle(tone)
                    + Text(line.message.map { " · \($0)" } ?? "").font(.ui(13)).foregroundStyle(Palette.muted))
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            if !meta.isEmpty {
                Text(" · " + meta.joined(separator: " · "))
                    .font(.ui(13)).foregroundStyle(Palette.muted)
                    .lineLimit(1)
                    .fixedSize()
            }
        }
    }

    /// What a screen reader hears: never the ticking time.
    private func spoken(_ line: SandboxLine) -> String {
        var parts = [line.command.map { "Sandbox running \($0)" } ?? line.lead]
        if let size = line.size { parts.append(size) }
        if let background = line.background { parts.append(background) }
        if let trail = line.trail { parts.append(trail) }
        if let message = line.message { parts.append(message) }
        return parts.joined(separator: ". ")
    }
}

/// The sandbox's mark: the spinner while something happens, a warning on an
/// error, else a server.
struct SandboxGlyph: View {
    var busy: Bool
    var tone: SandboxTone

    var body: some View {
        Group {
            if busy {
                ProgressView().controlSize(.mini).tint(Palette.running)
            } else {
                Image(systemName: tone == .error ? "exclamationmark.triangle" : "server.rack")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(tone == .error ? Palette.danger : Palette.muted)
            }
        }
        .frame(width: 18, height: 18)
        .accessibilityHidden(true)
    }
}

/// A run's outcome as a short label: a spinner while it runs, "Passed",
/// "Exit 101" in the error colour, "Timed out", "Stopped".
struct SandboxOutcomeLabel: View {
    var run: SandboxRunInfo
    /// The host can be asked: a live run spins; else it reads "Was running".
    var reachable = true

    var body: some View {
        let outcome = sandboxRunOutcome(run: run)
        Group {
            switch outcome.kind {
            case .running:
                if reachable {
                    ProgressView().controlSize(.mini).tint(Palette.running)
                } else {
                    Text("Was running").foregroundStyle(Palette.muted)
                }
            case .passed:
                Label(outcome.label, systemImage: "checkmark").labelStyle(.titleAndIcon).foregroundStyle(Palette.success)
            case .failed:
                Text(outcome.label).foregroundStyle(Palette.danger)
            default:
                Text(outcome.label).foregroundStyle(Palette.muted)
            }
        }
        .font(.ui(12.5, .medium))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(outcome.kind == .running && !reachable ? "Was running" : outcome.spoken)
    }
}

/// A `sandbox_run` in the transcript (§10.6): "Sandbox · cargo test" with how
/// it went, matched from the record's runs. Tapping opens its Output.
struct SandboxRunLine: View {
    var threadID: String
    var tool: SandboxToolLine
    var run: SandboxRunInfo?

    @Environment(Workspace.self) private var workspace
    @Environment(\.openSandbox) private var openSandbox

    var body: some View {
        let neverRan = run == nil && tool.failed
        let reachable = workspace.sandboxHostReachable(threadID)
        Button {
            openSandbox?(SandboxSheetRequest(threadID: threadID, runID: run?.id, sandbox: tool.sandbox))
        } label: {
            HStack(spacing: 8) {
                Image(systemName: neverRan ? "exclamationmark.triangle" : "server.rack")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(neverRan ? Palette.danger : Palette.faint)
                    .frame(width: 14)
                // A named sandbox says its name: Sandbox “arm64”.
                Text(sandboxLabel(name: tool.sandbox)).foregroundStyle(neverRan ? Palette.danger : Palette.muted)
                    .lineLimit(1)
                    .fixedSize()
                Text(tool.command ?? tool.detail)
                    .font(.uiMono(12.5))
                    .foregroundStyle(Palette.text)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .layoutPriority(-1)
                Spacer(minLength: 6)
                if neverRan {
                    Text("Couldn’t run in a sandbox").font(.ui(12.5)).foregroundStyle(Palette.danger).lineLimit(1)
                } else if let run {
                    if run.endedAt != nil || !reachable {
                        TimelineView(.periodic(from: .now, by: 60)) { context in
                            Text(sandboxDurationText(ms: sandboxRunDuration(run: run, nowMs: Int64(context.date.timeIntervalSince1970 * 1000))))
                                .font(.uiMono(12)).foregroundStyle(Palette.faint)
                        }
                    } else {
                        TimelineView(.periodic(from: .now, by: 1)) { context in
                            Text(sandboxDurationText(ms: sandboxRunDuration(run: run, nowMs: Int64(context.date.timeIntervalSince1970 * 1000))))
                                .font(.uiMono(12)).foregroundStyle(Palette.faint)
                        }
                    }
                    SandboxOutcomeLabel(run: run, reachable: reachable)
                }
            }
            .font(.ui(13.5))
            .frame(minHeight: 32)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(openSandbox == nil || workspace.sandboxRecord(threadID) == nil)
        .accessibilityElement(children: .combine)
        .accessibilityHint(run == nil ? "" : "Opens its output")
    }
}

/// A transcript row of tool steps, with `sandbox_run` lines drawn on their own
/// between the folded rails, so what ran in a sandbox and how it went shows
/// without opening anything.
struct ToolSteps: View {
    var lines: [ToolLine]
    var threadID: String
    var matches: [String: SandboxRunInfo]

    var body: some View {
        let groups = Self.groups(lines)
        if groups.count == 1, case let .rail(only) = groups[0] {
            ToolRail(lines: only)
        } else {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(groups.enumerated()), id: \.offset) { _, group in
                    switch group {
                    case let .rail(lines):
                        ToolRail(lines: lines)
                    case let .run(line):
                        if let tool = line.sandbox {
                            SandboxRunLine(threadID: threadID, tool: tool, run: matches[tool.key])
                                .padding(.leading, 14)
                                .overlay(alignment: .leading) { Rectangle().fill(Palette.selected).frame(width: 2).padding(.leading, 2) }
                        }
                    }
                }
            }
        }
    }

    enum Group { case rail([ToolLine]), run(ToolLine) }

    /// Consecutive steps fold together; each `sandbox_run` stands alone.
    static func groups(_ lines: [ToolLine]) -> [Group] {
        var out: [Group] = []
        var rail: [ToolLine] = []
        for line in lines {
            if line.sandbox?.tool == .run {
                if !rail.isEmpty { out.append(.rail(rail)); rail = [] }
                out.append(.run(line))
            } else {
                rail.append(line)
            }
        }
        if !rail.isEmpty { out.append(.rail(rail)) }
        return out
    }
}
