import SwiftUI

/// The Hive at the top of the Sessions list (docs/design/hive.md §4): each bug
/// with its face, name, age and one line, then its other conversations (H13)
/// and up to four of its crew under it, the ones that need the person first,
/// then "N more". A bug opens its session; a conversation opens as its own
/// session; a crew row opens that session on top of its bug. A long press on
/// a bug offers its Overview and Pause or Resume (H11).
struct HiveSection: View {
    var rows: [HiveBugRow]

    var body: some View {
        SectionHeader(title: "Hive", count: rows.count, color: Palette.text.opacity(0.92))
        ForEach(rows) { row in
            BugRowView(row: row)
                .padding(.vertical, 2)
        }
    }
}

private struct BugRowView: View {
    var row: HiveBugRow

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
                ConversationRowView(conversation: conversation, bugName: row.name) { app.openThread(conversation.id) }
            }
            ForEach(row.crew) { crew in
                CrewRowView(crew: crew) { app.openSideChat(crew.id, parent: row.id) }
            }
            if row.more > 0 {
                Button { app.openThread(row.id, showOverview: true) } label: {
                    Text("\(row.more) more")
                        .font(.ui(13))
                        .foregroundStyle(Palette.faint)
                        .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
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

    var body: some View {
        HStack(spacing: 4) {
            if let attention {
                Text(attention).foregroundStyle(Palette.needsYou)
            }
            if attention != nil, quiet != nil {
                Text("·").foregroundStyle(Palette.faint)
            }
            if let quiet {
                Text(quiet).foregroundStyle(Palette.muted)
            }
        }
        .font(.ui(13.5))
        .lineLimit(1)
    }
}

/// One of a bug's other conversations (H13): a chat glyph, its title, then
/// what it is doing or when it last did something. It opens as its own
/// session.
struct ConversationRowView: View {
    var conversation: HiveCrewRow
    var bugName: String
    var open: () -> Void

    var body: some View {
        let indicator = SideChats.indicator(conversation.status)
        Button(action: open) {
            HStack(spacing: 9) {
                Image(systemName: "bubble.left")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(HiveFaceView.statusColor(indicator))
                    .frame(width: 12)
                Text(conversation.title)
                    .font(.ui(14))
                    .foregroundStyle(Palette.text.opacity(0.86))
                    .lineLimit(1)
                Spacer(minLength: 8)
                if let word = conversation.word {
                    Text(word).foregroundStyle(HiveFaceView.statusColor(indicator))
                } else {
                    Text(conversation.age).foregroundStyle(Palette.faint)
                }
            }
            .font(.ui(12.5))
            .padding(.leading, 67)
            .padding(.trailing, 14)
            .frame(minHeight: 34)
            .contentShape(Rectangle())
        }
        .buttonStyle(RowPressStyle())
        .accessibilityElement(children: .combine)
        .accessibilityHint("A conversation with \(bugName)")
    }
}

/// One crew session: its status dot, its title, then what it is doing or
/// when it last did something.
struct CrewRowView: View {
    var crew: HiveCrewRow
    var open: () -> Void

    var body: some View {
        let indicator = SideChats.indicator(crew.status)
        Button(action: open) {
            HStack(spacing: 9) {
                Circle()
                    .fill(HiveFaceView.statusColor(indicator))
                    .frame(width: 6, height: 6)
                Text(crew.title)
                    .font(.ui(14))
                    .foregroundStyle(Palette.text.opacity(0.78))
                    .lineLimit(1)
                Spacer(minLength: 8)
                if let word = crew.word {
                    Text(word).foregroundStyle(HiveFaceView.statusColor(indicator))
                } else {
                    Text(crew.age).foregroundStyle(Palette.faint)
                }
            }
            .font(.ui(12.5))
            .padding(.leading, 70)
            .padding(.trailing, 14)
            .frame(minHeight: 34)
            .contentShape(Rectangle())
        }
        .buttonStyle(RowPressStyle())
        .accessibilityElement(children: .combine)
    }
}
