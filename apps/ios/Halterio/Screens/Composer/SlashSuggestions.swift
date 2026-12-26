import SwiftUI

/// The "/" list above a composer while the draft's first word is a command
/// being typed: the agent's commands and skills on that computer, filtered
/// by what is typed. Nothing (and no error) when the computer can't say.
struct SlashSuggestions: View {
    @Binding var draft: String
    var hostID: String?
    var harness: String
    /// A session's id, or nil on New session (then `spaceID`).
    var threadID: String?
    var spaceID: String?

    @Environment(Workspace.self) private var workspace

    private static let rowHeight: CGFloat = 50

    var body: some View {
        let query = SlashCommands.query(draft)
        let rows = query.flatMap { query in
            hostID.flatMap { workspace.cachedSlashRows(hostID: $0, harness: harness, threadID: threadID, spaceID: spaceID) }
                .map { SlashCommands.filter($0, query: query) }
        } ?? []
        Group {
            if !rows.isEmpty {
                ScrollView {
                    LazyVStack(spacing: 0) {
                        ForEach(rows) { row in
                            Button {
                                draft = SlashCommands.apply(row, to: draft)
                            } label: {
                                SlashRowView(row: row)
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .padding(.vertical, 4)
                }
                .frame(height: min(CGFloat(rows.count), 5) * Self.rowHeight + 8)
                .scrollBounceBehavior(.basedOnSize)
                .matteGlass(.flat, cornerRadius: Metrics.cardRadius)
                .transition(.opacity.combined(with: .move(edge: .bottom)))
                .accessibilityElement(children: .contain)
                .accessibilityLabel("Commands")
            }
        }
        .animation(.easeOut(duration: 0.15), value: rows.isEmpty)
    }
}

extension View {
    /// Loads the "/" list once the draft starts a command. On the composer,
    /// not on `SlashSuggestions`, which is empty (and so never runs a task)
    /// until the rows are there.
    func loadsSlashCommands(draft: String, hostID: String?, harness: String, threadID: String?, spaceID: String?) -> some View {
        modifier(SlashLoader(typing: SlashCommands.query(draft) != nil, hostID: hostID, harness: harness, threadID: threadID, spaceID: spaceID))
    }
}

private struct SlashLoader: ViewModifier {
    var typing: Bool
    var hostID: String?
    var harness: String
    var threadID: String?
    var spaceID: String?

    @Environment(Workspace.self) private var workspace

    func body(content: Content) -> some View {
        content.task(id: typing ? "\(hostID ?? "")\u{0}\(harness)\u{0}\(threadID ?? spaceID ?? "")" : nil) {
            guard typing, let hostID else { return }
            await workspace.loadSlashRows(hostID: hostID, harness: harness, threadID: threadID, spaceID: spaceID)
        }
    }
}

private struct SlashRowView: View {
    var row: SlashRow

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(row.label).font(.uiMono(14, .medium)).foregroundStyle(Palette.text).lineLimit(1).layoutPriority(1)
            VStack(alignment: .leading, spacing: 1) {
                if !row.description.isEmpty {
                    Text(row.description).font(.ui(13)).foregroundStyle(Palette.muted).lineLimit(1)
                }
                if let hint = row.inputHint, !hint.isEmpty {
                    Text("<\(hint)>").font(.uiMono(11.5)).foregroundStyle(Palette.faint).lineLimit(1)
                }
            }
            Spacer(minLength: 0)
            if row.isSkill {
                Text("Skill").font(.ui(11, .semibold)).foregroundStyle(Palette.faint)
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 50)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}
