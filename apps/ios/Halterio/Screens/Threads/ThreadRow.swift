import SwiftUI

/// The desktop's three-line thread row (sidebar spec §3.5): project and status,
/// title, then branch, PR, diff and harness, or the latest activity while it runs.
struct ThreadRow: View {
    var thread: ThreadSummary
    var showHost: Bool
    /// Needs you rows are frosted cards; the rest sit flat on the canvas.
    var card: Bool
    /// On the Snoozed shelf: when it comes back, in place of its status
    /// (a running session keeps its status, as on the desktop).
    var corner: String? = nil

    @Environment(AppModel.self) private var app
    @Environment(Workspace.self) private var workspace

    var body: some View {
        let host = workspace.host(thread.hostID)
        let family = workspace.family(thread.id)
        VStack(alignment: .leading, spacing: 0) {
            Button {
                app.openThread(thread.id)
            } label: {
                VStack(alignment: .leading, spacing: 5) {
                    heading(host: host, family: family)

                    Text(thread.title)
                        .font(.rowTitle)
                        .foregroundStyle(Palette.text)
                        .lineLimit(1)

                    if thread.indicator == .working, let activity = thread.activity {
                        Text(activity)
                            .font(.ui(13))
                            .foregroundStyle(Palette.faint)
                            .lineLimit(1)
                    } else if thread.indicator == .errored, let activity = thread.activity {
                        // Why a session couldn't start (a Cloud computer's refusal, MC1).
                        Text(activity)
                            .font(.ui(13))
                            .foregroundStyle(Palette.danger)
                            .lineLimit(2)
                    } else {
                        metadata
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
                .contentShape(Rectangle())
            }
            .buttonStyle(RowPressStyle())

            if let pending = thread.pending, case .permission = pending.kind {
                PermissionStrip(threadID: thread.id, request: pending)
                    .id(pending.id)
                    .padding(.horizontal, 14)
                    .padding(.bottom, 12)
            }
            if !thread.archived, let id = family?.blocked, let child = workspace.thread(id) {
                SideChatNotice(child: child) { app.openSideChat(id, parent: thread.id) }
                    .padding(.horizontal, 14)
                    .padding(.bottom, 12)
            }
        }
        .background {
            if card {
                Color.clear.matteGlass(.panel, cornerRadius: Metrics.rowRadius)
            }
            // Open in the iPad's detail column.
            if app.selectedThreadID == thread.id {
                RoundedRectangle(cornerRadius: Metrics.rowRadius, style: .continuous)
                    .fill(Palette.selected)
            }
        }
        .sidebarSelection(app.selectedThreadID == thread.id, cornerRadius: Metrics.rowRadius)
        .padding(.horizontal, 12)
        .opacity(host?.link.isOnline == false ? 0.6 : 1)
        .contextMenu {
            if thread.indicator == .completed {
                Button("Mark as seen", systemImage: "eye") { workspace.markSeen(thread.id) }
            }
            if thread.archived {
                Button("Restore", systemImage: "arrow.uturn.backward.circle") { workspace.restore(thread.id) }
            } else {
                if workspace.isSnoozed(thread) {
                    Button("Wake now", systemImage: "sunrise") { workspace.wake(thread.id) }
                } else if workspace.canSnooze(thread) {
                    Menu("Snooze", systemImage: "clock") {
                        ForEach(Snooze.choices()) { choice in
                            Button(choice.title) { workspace.snooze(thread.id, until: choice.until) }
                        }
                    }
                }
                // A bug in the Hive never settles (docs/design/hive.md §2).
                if workspace.bug(thread.id) == nil {
                    Button("Settle", systemImage: "checkmark.circle") { workspace.archive(thread.id) }
                }
            }
        }
        .accessibilityElement(children: .contain)
    }

    /// Keep the project and computer together when they fit. In a narrow
    /// sidebar the status gets its own line before either name is truncated.
    private func heading(host: Host?, family: SideChatFamily?) -> some View {
        let cloud = workspace.cloudPlaceName(of: thread)
        let place = cloud ?? (thread.computerID != nil ? workspace.placeName(of: thread) : nil)
            ?? (showHost ? host?.name : nil)
        let project = HStack(spacing: 7) {
            ProjectChip(project: thread.project).lineLimit(1).minimumScaleFactor(0.4)
            Text(thread.project.name)
        }
        let computer = Group {
            if let cloud {
                Label(cloud, systemImage: "cloud").labelStyle(CloudPlaceLabelStyle())
            } else if let place {
                Text(place)
            }
        }
        let names = HStack(spacing: 7) {
            project
            if place != nil {
                HStack(spacing: 4) {
                    Text("·").accessibilityHidden(true)
                    computer
                }
            }
        }
        let badges = Group {
            if let rollup = family?.rollup {
                SideChatRollupLabel(side: rollup, needsYou: family?.rollupNeedsYou)
            }
            if let corner, thread.indicator != .working {
                Text(corner)
            } else {
                StatusLabel(indicator: thread.indicator)
            }
        }
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: 7) {
                names
                Spacer(minLength: 8)
                HStack(spacing: 7) { badges }
            }
            .lineLimit(1)
            VStack(alignment: .leading, spacing: 4) {
                ViewThatFits(in: .horizontal) {
                    names.lineLimit(1)
                    VStack(alignment: .leading, spacing: 2) {
                        project
                        computer.padding(.leading, 27)
                    }
                    .lineLimit(2)
                    .truncationMode(.middle)
                }
                if family?.rollup != nil || corner != nil || thread.indicator != .idle {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 7) { badges }
                        VStack(alignment: .leading, spacing: 2) { badges }
                    }
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .font(.rowMeta)
        .foregroundStyle(Palette.muted)
    }

    @ViewBuilder
    private var metadata: some View {
        HStack(spacing: 8) {
            if let branch = thread.branch {
                Text(branch).lineLimit(1).truncationMode(.middle)
            }
            Spacer(minLength: 8)
            if let pr = thread.pullRequest {
                Label("#\(pr)", systemImage: "arrow.triangle.pull")
                    .labelStyle(.titleAndIcon)
                    .font(.uiMono(12))
            }
            DiffCounts(additions: thread.additions, deletions: thread.deletions)
            ProviderBadge(harness: thread.model.harness)
        }
        .font(.rowMono)
        .foregroundStyle(Palette.muted)
    }
}

/// Offer approval here only after verifying that the whole request is visible.
private struct PermissionStrip: View {
    var threadID: String
    var request: PendingRequest

    @Environment(AppModel.self) private var app
    @Environment(Workspace.self) private var workspace
    @State private var visibleHeight: CGFloat = 0
    @State private var fullHeight: CGFloat = .infinity

    private var prompt: some View {
        Text(verbatim: request.displayPrompt)
            .font(.ui(13, .medium))
            .foregroundStyle(Palette.text)
    }

    var body: some View {
        let status = RequestStatus(workspace, threadID: threadID, request: request)
        VStack(alignment: .leading, spacing: 8) {
            prompt
                .lineLimit(2)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { visibleHeight = $0 }
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(alignment: .topLeading) {
                    prompt
                        .lineLimit(nil)
                        .fixedSize(horizontal: false, vertical: true)
                        .hidden()
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { fullHeight = $0 }
                }
            status
            if fullHeight <= visibleHeight && !request.displayPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                PermissionActions(secondary: .open { app.openThread(threadID) }, enabled: status.canRespond) { decision in
                    workspace.respond(to: threadID, decision, requestID: request.id)
                }
            } else {
                Button("Open to review") { app.openThread(threadID) }
                    .buttonStyle(CapsuleButtonStyle(expand: true, multiline: true))
            }
        }
        .sensoryFeedback(.success, trigger: workspace.thread(threadID)?.pending == nil)
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(Color.black.opacity(0.18), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.requestEdge))
    }
}

struct RowPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(Color.white.opacity(configuration.isPressed ? 0.05 : 0), in: RoundedRectangle(cornerRadius: Metrics.rowRadius))
    }
}

/// A Cloud computer's name with a small cloud after it.
struct CloudPlaceLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 4) {
            configuration.title
            configuration.icon.font(.system(size: 10, weight: .semibold))
        }
    }
}
