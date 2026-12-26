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
                    HStack(spacing: 7) {
                        ProjectChip(project: thread.project)
                        Text(thread.project.name)
                            .foregroundStyle(Palette.muted)
                            .layoutPriority(2)
                        if let computer = workspace.cloudPlaceName(of: thread) {
                            // A session on a Cloud computer says so (MC1).
                            Label("· \(computer)", systemImage: "cloud")
                                .labelStyle(CloudPlaceLabelStyle())
                                .foregroundStyle(Palette.faint)
                        } else if thread.computerID != nil, let place = workspace.placeName(of: thread) {
                            // A WSL distro the computer relays: its name.
                            Text("· \(place)").foregroundStyle(Palette.faint)
                        } else if showHost, let host {
                            Text("· \(host.name)").foregroundStyle(Palette.faint)
                        }
                        Spacer(minLength: 8)
                        if let rollup = family?.rollup {
                            // Ahead of the host name, which truncates first:
                            // the label picks the longest form that fits.
                            SideChatRollupLabel(side: rollup, needsYou: family?.rollupNeedsYou)
                                .layoutPriority(1)
                        }
                        if let corner, thread.indicator != .working {
                            Text(corner)
                                .foregroundStyle(Palette.faint)
                                .fixedSize()
                        } else {
                            StatusLabel(indicator: thread.indicator)
                                .fixedSize()
                        }
                    }
                    .font(.rowMeta)
                    .lineLimit(1)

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

            if case let .permission(command)? = thread.pending?.kind {
                PermissionStrip(threadID: thread.id, command: command, online: host?.link.isOnline ?? false)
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

/// "Run `pnpm add -D msw@2`?" with Deny / Open / Allow, answered from the list.
private struct PermissionStrip: View {
    var threadID: String
    var command: String
    var online: Bool

    @Environment(AppModel.self) private var app
    @Environment(Workspace.self) private var workspace

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Run \(Text(command).font(.uiMono(12, .medium)))?")
                .font(.ui(13, .medium))
                .foregroundStyle(Palette.text)
                .lineLimit(2)
            HStack(spacing: 8) {
                Button("Deny") {
                    workspace.respond(to: threadID, .deny)
                }
                .buttonStyle(CapsuleButtonStyle(kind: .ghost))
                Spacer()
                Button("Open") { app.openThread(threadID) }
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                Button("Allow") {
                    workspace.respond(to: threadID, .allow)
                }
                .buttonStyle(CapsuleButtonStyle(kind: .primary))
            }
            .disabled(!online)
            .sensoryFeedback(.success, trigger: workspace.thread(threadID)?.pending == nil)
        }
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

/// "· Cloud computer" with a small cloud after the dot.
struct CloudPlaceLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 4) {
            configuration.title
            configuration.icon.font(.system(size: 10, weight: .semibold))
        }
    }
}
