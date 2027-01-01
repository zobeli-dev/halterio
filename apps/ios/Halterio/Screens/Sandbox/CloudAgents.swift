import SwiftUI

// The Computers tab's view of the cloud (docs/design/cloud-sandboxes.md §10.7):
// on a computer's page its agents and the sandbox each controls; on the tab,
// the sandboxes no listed session owns. For a phone signed in to Halterio;
// the grouping is mobile-link's `cloudSandboxPicture`, the web's rule.

/// A computer's agents: those working, waiting on the person, or with a
/// sandbox, newest activity first, each with its sandbox row; and the
/// computer's sandbox switch.
struct ComputerAgentsGroup: View {
    var host: Host

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @State private var sheet: SandboxSheetRequest?

    var body: some View {
        TimelineView(.periodic(from: .now, by: 30)) { context in
            let picture = workspace.cloudSandboxPicture(now: context.date)
            let agents = picture.computers.first { $0.deviceId == host.id }?.agents ?? []
            VStack(alignment: .leading, spacing: 0) {
            // "Agents" is the sign-ins group below; this one is what they do.
            GroupLabel("Agents at work")
            if agents.isEmpty {
                Text("No agents running here.")
                    .font(.ui(14)).foregroundStyle(Palette.muted)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(16)
                    .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .padding(.horizontal, 16)
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(agents.enumerated()), id: \.element.sessionId) { index, agent in
                        if index > 0 { Rectangle().fill(Palette.hairline).frame(height: 1).padding(.leading, 14) }
                        AgentRowView(agent: agent) {
                            app.push(.thread(agent.sessionId))
                        } openSandbox: { name in
                            sheet = SandboxSheetRequest(threadID: agent.sessionId, sandbox: name)
                        }
                    }
                }
                .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.horizontal, 16)
            }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        SandboxSwitchGroup(host: host)
            .sheet(item: $sheet) { SandboxSheet(request: $0) }
    }
}

/// One agent: its session's title, agent and model, and what it is doing; its
/// sandboxes under it (the first, then the ones it added by name).
private struct AgentRowView: View {
    var agent: AgentRow
    var open: () -> Void
    /// Opens the Sandbox sheet on one of its sandboxes (nil: the first).
    var openSandbox: (String?) -> Void

    @Environment(Workspace.self) private var workspace

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button(action: open) {
                HStack(spacing: 10) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(agent.title).font(.ui(15.5, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                        (Text(agent.agent).foregroundStyle(Palette.muted)
                            + Text(" · ").foregroundStyle(Palette.faint)
                            + Text(agent.status).foregroundStyle(statusColor))
                            .font(.ui(12.5))
                            .lineLimit(1)
                    }
                    Spacer(minLength: 6)
                    Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 56)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityHint("Opens the session")
            // A working agent's own Stop reads "Stop agent", beside its
            // sandbox's "Stop sandbox".
            .contextMenu {
                if agent.activity == .working {
                    Button("Stop agent", systemImage: "stop.circle") { workspace.stop(agent.sessionId) }
                }
            }
            .accessibilityActions {
                if agent.activity == .working {
                    Button("Stop agent") { workspace.stop(agent.sessionId) }
                }
            }
            ForEach(Array(([agent.sandbox].compactMap { $0 } + agent.more).enumerated()), id: \.offset) { _, row in
                SandboxRowView(row: row, open: { openSandbox(row.name) })
                    .padding(.leading, 14)
                    .padding(.trailing, 6)
                    .padding(.bottom, 8)
            }
        }
    }

    private var statusColor: Color {
        switch agent.activity {
        case .working: Palette.running
        case .waitingOnYou: Palette.needsYou
        case .errored: Palette.danger
        case .done: Palette.muted
        }
    }
}

/// A sandbox: state and what it runs, size and time awake; Stop or Start and
/// Delete through the edge, which work while its host sleeps.
struct SandboxRowView: View {
    var row: SandboxRow
    /// The session's Sandbox sheet; nil when the phone can't open the session.
    var open: (() -> Void)?
    /// "Other sandboxes" names the session and the computer.
    var showsTitle = false

    @Environment(Workspace.self) private var workspace
    @State private var confirmDelete = false

    var body: some View {
        let busy = row.id.flatMap { workspace.sandbox.busy[$0] }
        HStack(alignment: .top, spacing: 10) {
            Button { open?() } label: {
                HStack(alignment: .top, spacing: 10) {
                    SandboxGlyph(busy: row.busy || busy != nil, tone: row.tone)
                        .padding(.top, 2)
                    VStack(alignment: .leading, spacing: 3) {
                        if showsTitle {
                            Text(row.title).font(.ui(15, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                        }
                        HStack(spacing: 0) {
                            // A named sandbox says its name first: "arm64 · Stopped".
                            if !showsTitle, let name = row.name {
                                (Text(name).foregroundStyle(Palette.text) + Text(" · ").foregroundStyle(Palette.faint))
                                    .font(.ui(13.5, .semibold))
                                    .lineLimit(1)
                                    .fixedSize()
                            }
                            (Text(busy ?? row.state).foregroundStyle(row.tone == .error ? Palette.danger : row.tone == .running ? Palette.running : Palette.text)
                                + Text(row.running == nil ? "" : " · ").foregroundStyle(Palette.faint))
                                .font(.ui(13.5, .medium))
                                .lineLimit(1)
                                .fixedSize()
                            // The command cut once, in its middle, to the room left.
                            if let running = row.running {
                                Text(sandboxMiddleTruncate(value: running, max: 500)).font(.uiMono(12.5)).foregroundStyle(Palette.text)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                        Text(facts).font(.ui(12.5)).foregroundStyle(Palette.muted).lineLimit(2)
                            .fixedSize(horizontal: false, vertical: true)
                        if let error = row.error ?? row.id.flatMap({ workspace.sandbox.errors[$0] }) {
                            Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .padding(.vertical, 10)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .allowsHitTesting(open != nil)
            .accessibilityElement(children: .combine)
            .accessibilityLabel(spoken)
            .accessibilityHint(open == nil ? "" : "Opens the sandbox")
            if let id = row.id, row.canStart || row.canStop || row.canDelete {
                Menu {
                    if row.canStop {
                        Button("Stop sandbox", systemImage: "stop.circle") { Task { await workspace.accountSandbox(.stop, id: id) } }
                    }
                    if row.canStart {
                        Button("Start sandbox", systemImage: "play.circle") { Task { await workspace.accountSandbox(.start, id: id) } }
                    }
                    if row.canDelete {
                        Button("Delete sandbox…", systemImage: "trash", role: .destructive) { confirmDelete = true }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(Palette.text)
                        .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                        .contentShape(Rectangle())
                }
                .disabled(busy != nil)
                .accessibilityLabel("Sandbox actions")
                .confirmationDialog("Delete this sandbox?", isPresented: $confirmDelete, titleVisibility: .visible) {
                    Button("Delete sandbox", role: .destructive) { Task { await workspace.accountSandbox(.delete, id: id) } }
                } message: {
                    Text("Its build caches are lost. The session’s files aren’t affected.")
                }
            }
        }
        .padding(.leading, 10)
        .background(Palette.canvas.opacity(0.7), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }

    private var facts: String {
        var parts: [String] = []
        if showsTitle, let host = row.hostName { parts.append("on \(host)") }
        if let size = row.size { parts.append(size) }
        if let awake = row.awake { parts.append(awake) }
        return parts.joined(separator: " · ")
    }

    private var spoken: String {
        var parts = showsTitle ? [row.title] : [sandboxLabel(name: row.name)]
        parts.append(row.state)
        if let running = row.running { parts.append("running \(running)") }
        parts.append(facts)
        if let error = row.error { parts.append(error) }
        return parts.joined(separator: ". ")
    }
}

/// "Agents on this computer can use sandboxes": that computer's own switch.
/// Changing it needs the `admin` scope there; without it, it reads only.
private struct SandboxSwitchGroup: View {
    var host: Host
    @Environment(Workspace.self) private var workspace

    var body: some View {
        let settings = workspace.sandbox.settings[host.id]
        let canChange = host.scopes.contains(.admin) && host.link.isOnline
        if let settings {
            SettingsGroup {
                SettingsRow {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Agents on this computer can use sandboxes")
                            .fixedSize(horizontal: false, vertical: true)
                        Text(cloudBilledText()).font(.ui(12.5)).foregroundStyle(Palette.faint)
                    }
                    Spacer(minLength: 8)
                    if canChange {
                        Toggle("", isOn: Binding(
                            get: { settings.enabled },
                            set: { value in Task { await workspace.setSandboxesEnabled(value, deviceID: host.id) } }
                        ))
                        .labelsHidden()
                        .tint(Palette.accent)
                        .accessibilityLabel("Agents on this computer can use sandboxes")
                    } else {
                        Text(settings.enabled ? "On" : "Off").foregroundStyle(Palette.muted)
                    }
                }
                .padding(.vertical, 6)
            }
            .padding(.top, 10)
            if let error = workspace.sandbox.errors[host.id] {
                Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger)
                    .padding(.horizontal, 22).padding(.top, 8)
            } else if !canChange {
                Text(readOnlyNote)
                    .font(.ui(12.5)).foregroundStyle(Palette.faint)
                    .padding(.horizontal, 22).padding(.top, 8)
            }
        } else {
            Color.clear.frame(height: 0)
                .task(id: host.link.isOnline) { if host.link.isOnline { await workspace.loadSandboxSettings(host.id) } }
        }
    }

    private var readOnlyNote: String {
        if !host.link.isOnline { return "Reconnect to \(host.name) to check this setting." }
        if host.isCloudComputer { return "Change this in Settings → Cloud on your computer." }
        return "Change this on \(host.name) in Settings → Cloud. To change it from this phone, allow Admin in Settings → Remote access."
    }
}

/// The sandboxes the edge lists whose session the phone can't open: they still
/// run, so they're listed with Start, Stop and Delete.
struct OtherSandboxesSection: View {
    var others: [SandboxRow]

    var body: some View {
        if !others.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text("Other sandboxes")
                    .font(.ui(13, .medium))
                    .foregroundStyle(Palette.muted)
                    .padding(.horizontal, 6)
                    .padding(.top, 14)
                ForEach(Array(others.enumerated()), id: \.offset) { _, row in
                    SandboxRowView(row: row, open: nil, showsTitle: true)
                }
                Text("Their sessions are on computers this device can’t see. \(cloudBilledText())")
                    .font(.ui(12.5)).foregroundStyle(Palette.faint)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 6)
            }
        }
    }
}
