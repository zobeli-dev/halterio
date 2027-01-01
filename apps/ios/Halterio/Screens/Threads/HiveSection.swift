import SwiftUI

/// The Hive at the top of the Sessions list (docs/design/hive.md §4): each bug
/// with its face, name, age and one line, then its other conversations (H13)
/// and up to four of its crew under it, the ones that need the person first,
/// then "N more". A bug opens its session; a conversation opens as its own
/// session; a crew row opens that session on top of its bug. A long press on
/// a bug offers its Overview and Pause or Resume (H11).
struct HiveSection: View {
    var rows: [HiveBugRow]
    @Binding var expanded: Bool
    var hasQuery: Bool

    var body: some View {
        let header = SectionHeader(title: "Hive", count: rows.count, color: Palette.text.opacity(0.92))
        if hasQuery {
            header
        } else {
            Button { withAnimation { expanded.toggle() } } label: {
                header
                    .frame(minHeight: Metrics.minTarget)
                    .overlay(alignment: .trailing) {
                        Chevron().rotationEffect(.degrees(expanded ? 180 : 0))
                            .padding(.trailing, 20).padding(.top, 8)
                    }
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Hive, \(rows.count)")
            .accessibilityValue(expanded ? "Expanded" : "Collapsed")
            .accessibilityIdentifier("hive-disclosure")
        }
        if expanded || hasQuery {
            ForEach(rows) { row in
                BugRowView(row: row, hasQuery: hasQuery)
                    .padding(.vertical, 2)
            }
        }
    }
}

private struct BugRowView: View {
    var row: HiveBugRow
    var hasQuery: Bool

    @Environment(AppModel.self) private var app
    @Environment(Workspace.self) private var workspace

    var body: some View {
        let online = workspace.thread(row.id).flatMap { workspace.host($0.hostID) }?.link.isOnline ?? true
        let line = workspace.hiveLine(row)
        VStack(alignment: .leading, spacing: 0) {
            Button { app.openThread(row.id) } label: {
                HStack(spacing: 12) {
                    HiveFaceView(species: row.species, side: 44, status: Hive.faceStatus(row.status))
                    VStack(alignment: .leading, spacing: 3) {
                        HStack(spacing: 8) {
                            Text(row.name)
                                .font(.rowTitle)
                                .foregroundStyle(Palette.text)
                                .lineLimit(1)
                            Spacer(minLength: 6)
                            Text(row.age)
                                .font(.ui(12))
                                .foregroundStyle(Palette.faint)
                        }
                        BugLine(attention: line.attention, quiet: line.quiet)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .contentShape(Rectangle())
            }
            .buttonStyle(RowPressStyle())
            .accessibilityElement(children: .combine)
            .accessibilityLabel([row.name, line.attention, line.quiet].compactMap { $0 }.joined(separator: ", "))
            .contextMenu {
                Button("Overview", systemImage: "square.grid.2x2") { app.openThread(row.id, showOverview: true) }
                Button(Hive.pauseLabel(paused: row.paused), systemImage: row.paused ? "play" : "pause") {
                    Task { await workspace.setHivePaused(row.id, paused: !row.paused) }
                }
                .disabled(workspace.hivePausing.contains(row.id))
            }

            ForEach(row.threads) { conversation in
                HiveChildRow(row: conversation, conversation: true, hasQuery: hasQuery) { app.openThread(conversation.id) }
                    .accessibilityHint("A conversation with \(row.name)")
            }
            ForEach(row.crew) { crew in
                HiveChildRow(row: crew, conversation: false, hasQuery: hasQuery) { app.openSideChat(crew.id, parent: row.id) }
            }
            if row.more > 0 {
                Button { app.openThread(row.id, showOverview: true) } label: {
                    Text("\(row.more) more")
                        .font(.ui(13))
                        .foregroundStyle(Palette.faint)
                        .frame(maxWidth: .infinity, minHeight: Metrics.minTarget, alignment: .leading)
                        .padding(.leading, 70)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint("Opens \(row.name)’s overview")
            }
        }
        .padding(.bottom, row.crew.isEmpty && row.threads.isEmpty ? 0 : 6)
        .padding(.horizontal, 12)
        .opacity(online ? 1 : 0.6)
        .alert(
            workspace.hiveErrors[row.id] ?? "",
            isPresented: Binding(
                get: { workspace.hiveErrors[row.id] != nil && app.hiveOverview != row.id },
                set: { if !$0 { workspace.hiveErrors[row.id] = nil } }
            )
        ) {
            Button("OK", role: .cancel) {}
        }
    }
}

/// "1 needs you · 3 running": what needs the person in its colour, the rest muted.
struct BugLine: View {
    var attention: String?
    var quiet: String?

    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let layout = size.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(spacing: 4))
        layout {
            if let attention {
                Text(attention).foregroundStyle(Palette.needsYou)
            }
            if attention != nil, quiet != nil, !size.isAccessibilitySize {
                Text("·").foregroundStyle(Palette.faint)
            }
            if let quiet {
                Text(quiet).foregroundStyle(Palette.muted)
            }
        }
        .font(.ui(13.5))
        .lineLimit(size.isAccessibilitySize ? 2 : 1)
    }
}

/// At larger text sizes give the status its own line so the person can
/// still tell conversations apart in a phone or the iPad's narrow sidebar.
private struct HiveChildRow: View {
    var row: HiveCrewRow
    var conversation: Bool
    var hasQuery: Bool
    var open: () -> Void
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let stack = size.isAccessibilitySize
        let color = HiveFaceView.statusColor(SideChats.indicator(row.status))
        let title = Text(row.title)
            .font(.ui(14))
            .foregroundStyle(Palette.text.opacity(conversation ? 0.86 : 0.78))
            .lineLimit(stack ? 3 : (hasQuery ? 2 : 1))
        let status = Text(row.word ?? row.age)
            .font(.ui(12.5))
            .foregroundStyle(row.word == nil ? Palette.faint : color)
        Button(action: open) {
            HStack(spacing: 9) {
                if conversation {
                    Image(systemName: "bubble.left")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(color)
                        .frame(width: 12)
                } else {
                    Circle().fill(color).frame(width: 6, height: 6)
                }
                if stack {
                    VStack(alignment: .leading, spacing: 2) { title; status }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 6)
                } else {
                    title
                    Spacer(minLength: 8)
                    status
                }
            }
            .padding(.leading, stack ? 24 : (conversation ? 67 : 70))
            .padding(.trailing, 14)
            .frame(minHeight: Metrics.minTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(RowPressStyle())
        .accessibilityElement(children: .combine)
    }
}
