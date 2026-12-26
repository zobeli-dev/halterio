import SwiftUI

/// The account's Cloud computers on the Computers tab
/// (docs/design/mobile-app.md §4.6), for a phone signed in to Halterio: the
/// list comes from Halterio itself, the phone can add one, start and stop
/// them, and it reaches each running one directly (MC2). Above them, the
/// cloud provider they are made at (CloudProviderCard) and the warning when
/// many machines run; below them, how agents use Cloud. Signed out there is
/// no Cloud on the phone: it only knows the computers it paired with.
struct CloudComputersSection: View {
    @Environment(Workspace.self) private var workspace

    var body: some View {
        if let cloud = workspace.accountCloud {
            AccountCloudSection(cloud: cloud)
        }
    }
}

private struct CloudSectionLabel: View {
    var text: String

    var body: some View {
        Text(text)
            .font(.ui(13, .medium))
            .foregroundStyle(Palette.muted)
            .padding(.horizontal, 6)
            .padding(.top, 14)
    }
}

private struct CloudNote: View {
    var text: String

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "cloud").foregroundStyle(Palette.faint)
            Text(text).font(.ui(13.5)).foregroundStyle(Palette.muted)
            Spacer(minLength: 0)
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).fill(Palette.panel))
    }
}

private struct AccountCloudSection: View {
    var cloud: AccountCloud

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @State private var choosingSize = false
    @State private var adding = false
    @State private var addError: String?

    private var picture: CloudSandboxPicture { workspace.cloudSandboxPicture(now: .now) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if cloud.loaded {
                HStack(alignment: .firstTextBaseline) {
                    CloudSectionLabel(text: "Cloud computers")
                    Spacer()
                    // "3 sandboxes running", beside the computers.
                    if let summary = picture.summary {
                        Text(summary).font(.ui(13)).foregroundStyle(Palette.faint).padding(.horizontal, 6).padding(.top, 14)
                    }
                }
            }
            if let providers = workspace.cloudProviders {
                CloudProviderCard(providers: providers)
            } else if cloud.loaded, !cloud.available {
                CloudNote(text: cloudNotOfferedText())
            }
            if let warning = workspace.cloudUse?.warning { CloudWarningCard(text: warning) }
            ForEach(cloud.computers) { computer in
                let host = workspace.cloudHost(computer.id)
                CloudComputerCard(
                    computer: computer,
                    sessions: sessions(on: computer, host: host),
                    summary: (computer.deviceID ?? host?.id).flatMap { device in picture.computers.first { $0.deviceId == device }?.summary },
                    note: note(computer, host: host),
                    open: host.map { host in { app.push(.computer(host.id)) } },
                    start: { Task { await workspace.accountCloudComputer(.start, computer.id) } },
                    stop: { Task { await workspace.accountCloudComputer(.stop, computer.id) } }
                )
            }
            if cloud.canAdd {
                Button {
                    if cloud.machines.count > 1 { choosingSize = true } else { add(cloud.machines.first?.id) }
                } label: {
                    HStack(spacing: 8) {
                        if adding { ProgressView().controlSize(.small) } else { Image(systemName: "plus") }
                        Text(adding ? "Adding a Cloud computer…" : "Add a Cloud computer")
                    }
                    .font(.ui(15, .semibold))
                    .foregroundStyle(Palette.text)
                    .frame(maxWidth: .infinity, minHeight: 52)
                    .background(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.white.opacity(0.16), style: StrokeStyle(lineWidth: 1.5, dash: [5, 4])))
                }
                .buttonStyle(.plain)
                .disabled(adding)
                .confirmationDialog("Which size?", isPresented: $choosingSize, titleVisibility: .visible) {
                    ForEach(cloud.machines) { machine in
                        Button("\(machine.title) · \(machine.detail)") { add(machine.id) }
                    }
                } message: {
                    // Many run already: said before one more, never in its way.
                    if let warning = workspace.cloudUse?.warning { Text(warning) }
                }
            } else if let note = cloud.providers?.addNote {
                CloudNote(text: note)
            }
            if let addError {
                Text(addError).font(.ui(12.5)).foregroundStyle(Palette.danger).padding(.horizontal, 6)
            }
            if let use = workspace.cloudUse { CloudUseCard(use: use) }
            // An edge from before that: how many sandboxes run at once, and
            // how many one session may have.
            if cloud.loaded, !workspace.needsCloudProvider, let limit = picture.limit {
                Text(limit)
                    .font(.ui(12.5)).foregroundStyle(Palette.faint)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 6)
            }
        }
        .task { await workspace.refreshAccountCloud() }
    }

    private func add(_ machine: String?) {
        adding = true
        addError = nil
        Task {
            addError = await workspace.addCloudComputer(machine: machine)
            adding = false
        }
    }

    private func sessions(on computer: CloudComputer, host: Host?) -> Int {
        workspace.threads.filter { thread in
            !thread.archived && ((host != nil && thread.hostID == host?.id) || (computer.deviceID != nil && thread.computerID == computer.deviceID))
        }.count
    }

    /// What the phone is doing about a running computer it can't use yet.
    private func note(_ computer: CloudComputer, host: Host?) -> String? {
        guard computer.status.running else { return nil }
        if cloud.connecting.contains(computer.id) { return "Connecting this phone…" }
        if let host, case .connecting = host.link { return "Connecting…" }
        return nil
    }
}

/// One Cloud computer: name and size, its state, Start or Stop. `open`
/// makes the card a way into the computer's page.
struct CloudComputerCard: View {
    var computer: CloudComputer
    var sessions: Int
    /// "3 agents working · 2 sandboxes".
    var summary: String? = nil
    var note: String?
    var open: (() -> Void)?
    var start: () -> Void
    var stop: () -> Void

    @Environment(Workspace.self) private var workspace

    var body: some View {
        let status = computer.status
        HStack(spacing: 12) {
            Button {
                open?()
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "cloud")
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(status.running ? Palette.text : Palette.muted)
                        .frame(width: 42, height: 42)
                        .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(computer.name).font(.ui(16, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
                        // One line: in a narrow column (the iPad's sidebar,
                        // beside Start or Stop) the size goes first, then the
                        // sessions, instead of a fact wrapping by itself.
                        HStack(alignment: .firstTextBaseline, spacing: 5) {
                            StateMark(color: status.busy || note != nil ? nil : dot(status))
                            let size = computer.sizeLabel.map { " · \($0)" } ?? ""
                            let count = sessions > 0 ? " · \(sessions) session\(sessions == 1 ? "" : "s")" : ""
                            ViewThatFits(in: .horizontal) {
                                stateLine(status, size + count).fixedSize()
                                stateLine(status, count).fixedSize()
                                // A long state ("Couldn’t start …") keeps its two lines.
                                stateLine(status, "", lines: 2).fixedSize(horizontal: false, vertical: true)
                            }
                        }
                        .font(.ui(12.5))
                        .foregroundStyle(Palette.muted)
                        if let summary {
                            Text(summary).font(.ui(12.5)).foregroundStyle(Palette.muted).lineLimit(2)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        if let error = workspace.cloudErrors[computer.id] {
                            Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger)
                        }
                    }
                    // No minimum: the row's spacing already keeps the button
                    // off the text, and beside Stop in the iPad's sidebar
                    // those points are what "Cloud computer" needs to fit.
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            // Not `disabled`, which would dim a card that only shows state.
            .allowsHitTesting(open != nil)
            .accessibilityElement(children: .combine)
            .accessibilityHint(open == nil ? "" : "Opens its page")
            if status.canStart {
                Button("Start", action: start)
                    .buttonStyle(CapsuleButtonStyle(kind: .primary))
                    .accessibilityLabel("Start \(computer.name)")
            } else if status.canStop {
                Button("Stop", action: stop)
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                    .accessibilityLabel("Stop \(computer.name)")
            }
        }
        .padding(14)
        .background {
            if status.running {
                Color.clear.matteGlass(.panel, cornerRadius: Metrics.cardRadius)
            } else {
                RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).fill(Palette.panel)
            }
        }
    }

    private func stateLine(_ status: CloudComputerStatus, _ rest: String, lines: Int = 1) -> some View {
        (Text(note ?? status.label).foregroundStyle(status.running && note == nil ? Palette.success : Palette.muted) + Text(verbatim: rest))
            .lineLimit(lines)
    }

    private func dot(_ status: CloudComputerStatus) -> Color {
        if status.running { return Palette.success }
        return status.label.hasPrefix("Couldn") ? Palette.danger : Palette.faint
    }
}
