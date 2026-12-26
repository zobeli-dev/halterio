import SwiftUI

/// A parent's rollup on its row, `3 side · 1 needs you`, with the "needs you"
/// part in the waiting color (O4). Where it doesn't fit, only what needs the
/// person stays (the desktop's compact rows), then nothing.
struct SideChatRollupLabel: View {
    var side: String
    var needsYou: String?

    var body: some View {
        ViewThatFits(in: .horizontal) {
            label(side: true)
            if needsYou != nil { label(side: false) }
            Color.clear.frame(width: 0, height: 0)
        }
        .font(.ui(12, .medium, relativeTo: .caption))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel([side.replacingOccurrences(of: "side", with: "side chats"), needsYou].compactMap { $0 }.joined(separator: ", "))
    }

    private func label(side showSide: Bool) -> some View {
        HStack(spacing: 4) {
            Image(systemName: "bubble.left.and.bubble.right")
                .font(.system(size: 10, weight: .semibold))
                .foregroundStyle(needsYou == nil ? Palette.faint : Palette.needsYou)
            if showSide {
                Text(side).foregroundStyle(Palette.muted)
            }
            if let needsYou {
                if showSide { Text("·").foregroundStyle(Palette.faint) }
                Text(needsYou).foregroundStyle(Palette.needsYou)
            }
        }
        .fixedSize()
    }
}

/// "Write the snapshot tests needs you", with what it asks and **Open**: a
/// parent's row and screen show it while one of its side chats waits on an
/// answer and the parent itself doesn't.
struct SideChatNotice: View {
    var child: ThreadSummary
    var open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(alignment: .center, spacing: 10) {
                Circle().trim(from: 0, to: 0.75).stroke(Palette.needsYou, lineWidth: 1.6)
                    .frame(width: 10, height: 10)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Side chat needs you · \(Text(child.title).foregroundStyle(Palette.text))")
                        .font(.ui(12.5, .medium))
                        .foregroundStyle(Palette.needsYou)
                        .lineLimit(1)
                    if let ask = Self.ask(child.pending) {
                        Text(ask)
                            .font(.ui(13))
                            .foregroundStyle(Palette.muted)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 6)
                Text("Open")
                    .font(.ui(13, .semibold))
                    .foregroundStyle(Palette.onPlate)
                    .padding(.horizontal, 12)
                    .frame(height: 30)
                    .background(Palette.plate, in: Capsule())
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
            .frame(minHeight: Metrics.minTarget)
            .background(Palette.requestFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.requestEdge))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Side chat \(child.title) needs you")
        .accessibilityHint("Opens it")
    }

    /// The question, or the command waiting on permission, once its
    /// transcript has arrived.
    static func ask(_ pending: PendingRequest?) -> String? {
        switch pending?.kind {
        case let .question(prompt, _): prompt
        case let .permission(command): "Run \(command)?"
        case nil: nil
        }
    }
}

/// A side chat's status in its status color.
struct SideChatPill: View {
    var indicator: ChatIndicator
    var label: String

    var body: some View {
        Text(label)
            .font(.ui(11.5, .semibold, relativeTo: .caption))
            .foregroundStyle(color)
            .padding(.horizontal, 8)
            .frame(height: 22)
            .background(color.opacity(0.14), in: Capsule())
            .fixedSize()
    }

    private var color: Color {
        switch indicator {
        case .working: Palette.running
        case .awaitingInput: Palette.needsYou
        case .errored: Palette.danger
        case .completed: Palette.success
        case .idle: Palette.muted
        }
    }
}

/// A session's side chats (the desktop's lanes card): those waiting on an
/// answer lead, then failed ones, then the rest. Each row has its harness, its
/// own branch when it isn't the parent's, and a status pill; **Stop all**
/// interrupts every side chat that is working or waiting on an answer.
struct SideChatsSheet: View {
    var parentID: String
    /// Opens a side chat's own screen (where its question is answered).
    var openChild: (String) -> Void

    @Environment(Workspace.self) private var workspace
    @State private var stopped = 0

    var body: some View {
        let family = workspace.family(parentID)
        let rows = family?.sideChats ?? []
        let online = workspace.thread(parentID).flatMap { workspace.host($0.hostID) }?.link.isOnline ?? false
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Text("Side chats").font(.ui(17, .semibold))
                if let rollup = family?.rollup {
                    SideChatRollupLabel(side: rollup, needsYou: family?.rollupNeedsYou)
                }
                Spacer()
                if let stop = family?.stopAll, !stop.isEmpty {
                    Button {
                        stopped += 1
                        workspace.stopSideChats(of: parentID)
                    } label: {
                        Label("Stop all", systemImage: "stop.fill")
                            .labelStyle(.titleAndIcon)
                    }
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                    .fixedSize()
                    .disabled(!online)
                    .accessibilityHint("Stops \(stop.count) running side \(stop.count == 1 ? "chat" : "chats")")
                }
                SheetCloseButton()
            }
            .padding(.horizontal, 18)
            .padding(.top, 22)
            .padding(.bottom, 10)

            ScrollView {
                VStack(spacing: 6) {
                    ForEach(rows) { row in
                        if let child = workspace.thread(row.id) {
                            SideChatListRow(child: child, row: row) { openChild(row.id) }
                        }
                    }
                    if rows.isEmpty {
                        Text("No side chats.")
                            .font(.ui(15))
                            .foregroundStyle(Palette.muted)
                            .padding(.top, 40)
                    }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 16)
            }
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Palette.panel)
        .presentationCornerRadius(Metrics.sheetRadius)
        .sensoryFeedback(.success, trigger: stopped)
    }
}

private struct SideChatListRow: View {
    var child: ThreadSummary
    var row: SideChatFamily.Row
    var open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(spacing: 10) {
                ProviderBadge(harness: child.model.harness)
                VStack(alignment: .leading, spacing: 3) {
                    Text(child.title)
                        .font(.ui(15, .medium))
                        .foregroundStyle(Palette.text)
                        .lineLimit(1)
                    if let branch = row.branch {
                        Label(branch, systemImage: "arrow.triangle.branch")
                            .labelStyle(.titleAndIcon)
                            .font(.uiMono(11.5))
                            .foregroundStyle(Palette.faint)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }
                Spacer(minLength: 8)
                if let pill = row.pill {
                    SideChatPill(indicator: row.indicator, label: pill)
                } else {
                    Text(Formatting.age(child.updatedAt))
                        .font(.uiMono(12))
                        .foregroundStyle(Palette.faint)
                }
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Palette.faint)
            }
            .padding(.horizontal, 14)
            .frame(minHeight: 56)
            .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }
}
