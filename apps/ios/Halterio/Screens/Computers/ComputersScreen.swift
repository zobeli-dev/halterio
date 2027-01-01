import SwiftUI

struct ComputersScreen: View {
    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app

    var body: some View {
        TabRootScroll(heroHeight: 420) {
            Color.clear.frame(height: Metrics.minTarget)
            ScreenTitle(text: "Computers")
            VStack(spacing: 10) {
                // A Cloud computer the phone reaches itself is in the Cloud
                // section below.
                ForEach(workspace.listedHosts) { host in
                    Button { app.push(.computer(host.id)) } label: {
                        HostCard(host: host)
                    }
                    .buttonStyle(.plain)
                    .sidebarSelection(app.isSelected(.computer(host.id), in: .computers), cornerRadius: Metrics.cardRadius)
                    // Its WSL distros, reached through it (W7c): read-only,
                    // they're the Windows computer's to rename or remove.
                    ForEach(host.distros) { distro in
                        DistroRow(distro: distro, host: host)
                    }
                }
                CloudComputersSection()
                    .padding(.bottom, workspace.accountCloud == nil ? 0 : 8)
                // Sandboxes no listed session owns: they may still run.
                if workspace.signedIn {
                    OtherSandboxesSection(others: workspace.cloudSandboxPicture(now: .now).others)
                        .padding(.bottom, 8)
                }
                Button {
                    app.pairing = AppModel.PairingRequest()
                } label: {
                    Label("Pair a computer", systemImage: "qrcode.viewfinder")
                        .font(.ui(15, .semibold))
                        .foregroundStyle(Palette.text)
                        .frame(maxWidth: .infinity, minHeight: 52)
                        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.white.opacity(0.16), style: StrokeStyle(lineWidth: 1.5, dash: [5, 4])))
                }
                .buttonStyle(.plain)
                SignInButton(dashed: true)
            }
            .padding(.horizontal, 16)
            .padding(.top, 4)
            if workspace.isDemo {
                Text("Demo computers. Launch without -demo or -screen to use your own.")
                    .font(.ui(13))
                    .foregroundStyle(Palette.faint)
                    .padding(.horizontal, 22)
                    .padding(.top, 18)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

/// A paired computer: its name and whether it's online. Access and projects
/// live on its detail page.
struct HostCard: View {
    var host: Host

    var body: some View {
        let online = host.link.isOnline
        HStack(spacing: 12) {
            Image(systemName: host.kind.symbol)
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(online ? Palette.text : Palette.muted)
                .frame(width: 42, height: 42)
                .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                Text(host.name).font(.ui(16, .semibold)).foregroundStyle(online ? Palette.text : Palette.muted).lineLimit(1)
                LinkStateLine(host: host)
            }
            Spacer()
            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
        }
        .padding(14)
        .background {
            if online {
                Color.clear.matteGlass(.panel, cornerRadius: Metrics.cardRadius)
            } else {
                RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).fill(Palette.panel)
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// A WSL distro under the Windows computer that relays it (W7c): its name
/// and the computer it's reached through. Nothing to open or manage here.
struct DistroRow: View {
    var distro: RelayedComputer
    var host: Host

    var body: some View {
        let online = host.link.isOnline
        HStack(spacing: 12) {
            Image(systemName: "terminal")
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(online ? Palette.text : Palette.muted)
                .frame(width: 32, height: 32)
                .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                Text(distro.name).font(.ui(15, .medium)).foregroundStyle(online ? Palette.text : Palette.muted).lineLimit(1)
                Text(online ? "Through \(host.name)" : "Through \(host.name) · offline")
                    .font(.ui(12.5))
                    .foregroundStyle(Palette.muted)
                    .lineLimit(1)
            }
            Spacer()
        }
        .padding(.vertical, 10)
        .padding(.horizontal, 14)
        .background(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).fill(Palette.panel.opacity(0.6)))
        .padding(.leading, DistroBranch.indent)
        // The indent alone read as a card out of line; the branch says
        // whose it is.
        .background { DistroBranch().stroke(Palette.edge, style: StrokeStyle(lineWidth: 1.5, lineCap: .round)) }
        .accessibilityElement(children: .combine)
    }
}

/// The line from a computer's card down to a distro's row and into it.
private struct DistroBranch: Shape {
    static let indent: CGFloat = 28
    /// The gap between cards in the list, which the line crosses.
    static let gap: CGFloat = 10

    func path(in rect: CGRect) -> Path {
        let x: CGFloat = 13
        let turn: CGFloat = 7
        var path = Path()
        path.move(to: CGPoint(x: x, y: -Self.gap + 1))
        path.addLine(to: CGPoint(x: x, y: rect.midY - turn))
        path.addQuadCurve(to: CGPoint(x: x + turn, y: rect.midY), control: CGPoint(x: x, y: rect.midY))
        path.addLine(to: CGPoint(x: Self.indent - 5, y: rect.midY))
        return path
    }
}

/// How the phone reaches a computer, on one line: when the round trip
/// doesn't fit (a card in the iPad's sidebar), it is left out instead of
/// wrapping to a second line by itself.
struct LinkStateLine: View {
    var host: Host

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 5) {
            switch host.link {
            case let .connected(path, rtt):
                StateMark(color: Palette.success)
                ViewThatFits(in: .horizontal) {
                    connected(path.rawValue, Formatting.latency(milliseconds: rtt))
                    connected(path.rawValue, nil)
                    Text("Connected").foregroundStyle(Palette.success).lineLimit(1)
                }
            case .connecting:
                StateMark(color: nil)
                Text("Connecting…").lineLimit(1)
            case let .offline(lastSeen):
                StateMark(color: Palette.faint)
                ViewThatFits(in: .horizontal) {
                    Text(verbatim: "Offline · \(Formatting.lastSeen(lastSeen)) · \(host.platform)").lineLimit(1).fixedSize()
                    Text(verbatim: "Offline · \(Formatting.lastSeen(lastSeen))").lineLimit(1).fixedSize()
                    Text("Offline").lineLimit(1)
                }
            }
        }
        .font(.ui(12.5))
        .foregroundStyle(Palette.muted)
    }

    private func connected(_ path: String, _ latency: String?) -> some View {
        (Text("Connected").foregroundStyle(Palette.success) + Text(verbatim: " · \(path)" + (latency.map { " · \($0)" } ?? "")))
            .lineLimit(1)
            // Whole or not at all: `ViewThatFits` takes the next, shorter one.
            .fixedSize()
    }
}

/// What a status line starts with: a dot, or a spinner while something is
/// on its way (`color` nil). Both take the same box and sit on the line's
/// first row: a bare `ProgressView` hung below the text it was beside.
struct StateMark: View {
    var color: Color?

    var body: some View {
        Group {
            if let color {
                Circle().fill(color).frame(width: 6, height: 6)
            } else {
                ProgressView().controlSize(.mini).scaleEffect(0.8)
            }
        }
        .frame(width: 10, height: 10)
        // The box's middle on the middle of the lowercase letters.
        .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1.5 }
        .accessibilityHidden(true)
    }
}

struct ComputerDetailScreen: View {
    var hostID: String

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    @Environment(\.isColumnRoot) private var isColumnRoot
    @State private var confirmForget = false
    @State private var addingProject = false
    @State private var nameInView = true

    var body: some View {
        if let host = workspace.host(hostID) {
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    HStack(spacing: 14) {
                        Image(systemName: host.kind.symbol)
                            .font(.system(size: 24, weight: .medium))
                            .frame(width: 56, height: 56)
                            .background(Palette.panel, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        VStack(alignment: .leading, spacing: 4) {
                            Text(host.name).font(.ui(24, .bold))
                                .onScrollVisibilityChange(threshold: 0.25) { nameInView = $0 }
                            LinkStateLine(host: host)
                            if !host.link.isOnline, let error = workspace.hostErrors[host.id] {
                                Text(error).font(.ui(12.5)).foregroundStyle(Palette.muted)
                            }
                        }
                    }
                    .padding(.horizontal, 20)
                    .padding(.top, 8)

                    GroupLabel("Projects")
                    SettingsGroup {
                        ForEach(host.projects) { project in
                            Button {
                                app.newThread = AppModel.NewThreadRequest(hostID: host.id, projectID: project.id)
                            } label: {
                                SettingsRow {
                                    ProjectChip(project: project)
                                    Text(project.name)
                                    Spacer()
                                    Image(systemName: "plus").foregroundStyle(Palette.muted)
                                }
                            }
                            .buttonStyle(.plain)
                            .disabled(!host.link.isOnline)
                        }
                        Button { addingProject = true } label: {
                            SettingsRow {
                                Image(systemName: "plus")
                                    .font(.system(size: 11, weight: .bold))
                                    .foregroundStyle(Palette.muted)
                                    .frame(width: 20, height: 20)
                                    .background(Color.white.opacity(0.08), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                                Text("Add project")
                                Spacer()
                                Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                            }
                        }
                        .buttonStyle(.plain)
                    }
                    .pickerScreen(isPresented: $addingProject) {
                        // It joins the list above, a tap from a session in it.
                        AddProjectSheet(hostID: host.id) { _ in }
                    }

                    // Signed in: the agents working here and the sandboxes
                    // they control (docs/design/cloud-sandboxes.md §10.7).
                    if workspace.signedIn {
                        ComputerAgentsGroup(host: host)
                    }

                    if host.isCloudComputer {
                        // A Cloud computer of the account (MC2): its agents'
                        // sign-ins, and Start or Stop.
                        AgentsGroup(host: host)
                        if let computer = workspace.accountComputer(host) {
                            CloudPowerGroup(computer: computer)
                        }
                    }

                    PhoneAccessGroup(host: host)

                    GroupLabel("Connection")
                    SettingsGroup {
                        if host.onAccount {
                            SettingsRow {
                                Text("Halterio account")
                                Spacer()
                                Text("Signed in").foregroundStyle(Palette.muted)
                            }
                        }
                        if host.paired {
                            SettingsRow {
                                Text("This computer’s key")
                                Spacer()
                                Text(host.fingerprint).font(.uiMono(13.5, .medium)).foregroundStyle(Palette.muted)
                            }
                            ForEach(host.addresses, id: \.self) { address in
                                SettingsRow {
                                    Text(address).font(.uiMono(13)).foregroundStyle(Palette.muted).lineLimit(1).truncationMode(.middle)
                                    Spacer()
                                }
                            }
                        }
                    }
                    Text(connectionNote(host))
                        .font(.ui(13)).foregroundStyle(Palette.muted)
                        .padding(.horizontal, 22).padding(.top, 8)

                    if host.paired, !host.isCloudComputer {
                        SettingsGroup {
                            Button(role: .destructive) { confirmForget = true } label: {
                                SettingsRow { Text("Forget this computer").foregroundStyle(Palette.danger); Spacer() }
                            }
                            .buttonStyle(.plain)
                        }
                        .padding(.top, 24)
                        Text(host.onAccount
                            ? "The phone deletes its key and reaches \(host.name) through your Halterio account instead. \(host.name) keeps listing this phone until you revoke it there."
                            : "The phone deletes its key. \(host.name) keeps listing this phone until you revoke it there.")
                            .font(.ui(12.5)).foregroundStyle(Palette.faint)
                            .padding(.horizontal, 22).padding(.top, 8)
                    }
                    Spacer().frame(height: 40)
                }
                .readableWidth()
            }
            .background(Palette.canvas)
            .task(id: host.id) { await app.live?.connection(host.id)?.refreshAccess()?.value }
            .refreshable { await refresh(host.id) }
            .screenHeader(ScreenHeader(title: nameInView ? "Computer details" : host.name, centered: true))
            .confirmationDialog("Forget \(host.name)?", isPresented: $confirmForget, titleVisibility: .visible) {
                Button("Forget", role: .destructive) {
                    // At the iPad's detail column root there's nothing to go
                    // back to: the column empties.
                    if isColumnRoot { app.paths[.computers] = [] } else { dismiss() }
                    if let live = app.live { live.forget(host.id) } else { workspace.forget(host.id) }
                }
            }
        }
    }
}

extension ComputerDetailScreen {
    private func refresh(_ id: String) async {
        let access = app.live?.connection(id)?.refreshAccess()
        await workspace.refreshAccountCloud()
        await workspace.loadSandboxSettings(id)
        await access?.value
    }

    /// The route to a computer is independent of the access it grants.
    fileprivate func connectionNote(_ host: Host) -> String {
        if host.isCloudComputer {
            return "This phone connects directly to your Cloud computer with end-to-end encryption."
        }
        if host.onAccount, host.paired {
            return "Paired, and signed in to your Halterio account. The phone uses the pairing when it can reach \(host.name) directly, and your account otherwise."
        }
        if host.onAccount {
            return "This phone connects through your Halterio account."
        }
        return "Paired with this phone, encrypted end to end."
    }
}

private struct PhoneAccessGroup: View {
    var host: Host
    @Environment(Workspace.self) private var workspace

    var body: some View {
        GroupLabel("Access for this phone")
        Text(note)
            .font(.ui(13)).foregroundStyle(Palette.muted)
            .padding(.horizontal, 22).padding(.bottom, 10)
        SettingsGroup {
            ForEach(Scope.allCases.filter { $0 != .cloud || (workspace.signedIn && !host.isCloudComputer) }, id: \.self) { scope in
                row(scope)
            }
        }
        if !host.isCloudComputer {
            Text("To change access, open Settings → Remote access on \(host.name).")
                .font(.ui(13)).foregroundStyle(Palette.muted)
                .padding(.horizontal, 22).padding(.top, 8)
        }
    }

    private var note: String {
        let source = switch host.accessSource {
        case .reported: "Last reported by this computer. Pull down to refresh."
        case .pairing: "Saved at pairing. Access may have changed."
        case .accountDefault: "Unconfirmed permissions show the defaults for this phone."
        }
        if case .offline = host.link { return "Offline. " + source }
        return source
    }

    private func row(_ scope: Scope) -> some View {
        let (allowed, source) = workspace.phoneAccess(to: scope, on: host)
        let label = switch source {
        case .reported: allowed ? "Allowed" : "Not allowed"
        case .pairing: allowed ? "Was allowed" : "Wasn’t allowed"
        case .accountDefault: allowed ? "Allowed by default" : "Off by default"
        }
        let status = Text(label).font(.ui(13, .medium))
            .foregroundStyle(allowed && source == .reported ? Palette.success : Palette.muted)
        return SettingsRow {
            VStack(alignment: .leading, spacing: 4) {
                ViewThatFits(in: .horizontal) {
                    HStack {
                        Text(scope.title).fixedSize()
                        Spacer(minLength: 8)
                        status.fixedSize()
                    }
                    VStack(alignment: .leading, spacing: 2) {
                        Text(scope.title)
                        status
                    }
                }
                Text(scope.summary).font(.ui(13)).foregroundStyle(Palette.muted)
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 10)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Start or Stop on a Cloud computer's own page.
private struct CloudPowerGroup: View {
    var computer: CloudComputer
    @Environment(Workspace.self) private var workspace

    var body: some View {
        let status = computer.status
        GroupLabel("Cloud computer")
        SettingsGroup {
            SettingsRow {
                VStack(alignment: .leading, spacing: 2) {
                    Text(status.label)
                    if let size = computer.sizeLabel {
                        Text(size).font(.ui(12.5)).foregroundStyle(Palette.faint)
                    }
                }
                Spacer()
                if status.busy {
                    ProgressView().controlSize(.small)
                } else if status.canStart {
                    Button("Start") { Task { await workspace.accountCloudComputer(.start, computer.id) } }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary))
                } else if status.canStop {
                    Button("Stop") { Task { await workspace.accountCloudComputer(.stop, computer.id) } }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                }
            }
        }
        if let error = workspace.cloudErrors[computer.id] {
            Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger)
                .padding(.horizontal, 22).padding(.top, 8)
        } else {
            Text(cloudComputerIdleText(set: workspace.cloudUse))
                .font(.ui(12.5)).foregroundStyle(Palette.faint)
                .padding(.horizontal, 22).padding(.top, 8)
        }
    }
}

extension Scope {
    var title: String { rawValue.capitalizedFirst }

    /// The wording of the desktop's approval sheet.
    var summary: String {
        switch self {
        case .observe: "Sessions, transcripts and status."
        case .drive: "Start, steer and stop agents, answer prompts."
        case .review: "Read code changes and comment on pull requests."
        case .workspace: "Read and change files, branches and worktrees."
        case .terminal: "Open shells and type in them."
        case .admin: "Change providers, logins, updates and settings."
        case .cloud: "Start Cloud sessions and start and stop Cloud computers. They run in your cloud provider account."
        }
    }
}

// MARK: Grouped lists (settings style: panel cards on the canvas)

struct GroupLabel: View {
    var text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.ui(13, .medium))
            .foregroundStyle(Palette.muted)
            .padding(.horizontal, 22)
            .padding(.top, 22)
            .padding(.bottom, 8)
    }
}

struct SettingsGroup<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(spacing: 0) {
            Group(subviews: content) { subviews in
                ForEach(Array(subviews.enumerated()), id: \.offset) { index, subview in
                    if index > 0 { Rectangle().fill(Palette.hairline).frame(height: 1).padding(.leading, 14) }
                    subview
                }
            }
        }
        .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .padding(.horizontal, 16)
    }
}

struct SettingsRow<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        HStack(spacing: 10) { content }
            .font(.ui(15, .medium))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 14)
            .frame(minHeight: 48)
            .contentShape(Rectangle())
    }
}
