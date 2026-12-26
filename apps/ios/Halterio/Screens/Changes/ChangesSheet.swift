import SwiftUI

/// Read-only diff of the thread's checkout, or its pull request. Its two
/// actions only message the agent; the phone never writes to the checkout.
struct ChangesSheet: View {
    var threadID: String
    @Binding var draft: String
    /// Opens the thread's pull request screen.
    var openPullRequest: (() -> Void)?

    @Environment(Workspace.self) private var workspace
    @Environment(\.dismiss) private var dismiss
    @State private var collapsed: Set<String>?

    var body: some View {
        let thread = workspace.thread(threadID)
        let files = workspace.diffs[threadID] ?? []
        let additions = files.reduce(0) { $0 + $1.additions }
        let deletions = files.reduce(0) { $0 + $1.deletions }
        VStack(spacing: 0) {
            HStack {
                Text("Changes").font(.ui(17, .semibold))
                Spacer()
                Text("\(files.count) \(files.count == 1 ? "file" : "files")")
                    .font(.uiMono(13))
                    .foregroundStyle(Palette.muted)
                DiffStatBar(additions: additions, deletions: deletions)
                DiffCounts(additions: additions, deletions: deletions, font: .uiMono(13))
                SheetCloseButton()
            }
            .padding(.horizontal, 18)
            .padding(.top, 22)
            .padding(.bottom, 12)

            if let pr = thread?.pullRequest, let openPullRequest {
                Button(action: openPullRequest) {
                    HStack(spacing: 10) {
                        Image(systemName: "arrow.triangle.pull").foregroundStyle(Palette.success)
                        Text("Pull request #\(pr)").font(.ui(15, .medium))
                        Spacer()
                        Text("Checks, reviews, merge").font(.ui(13)).foregroundStyle(Palette.faint)
                        Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                    }
                    .padding(.horizontal, 14)
                    .frame(minHeight: 48)
                    .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.horizontal, 12)
            }

            ScrollView {
                LazyVStack(spacing: 8) {
                    ForEach(files) { file in
                        DiffFileCard(file: file, collapsed: isCollapsed(file)) {
                            toggle(file)
                        } ask: { line in
                            draft = "In \(file.path)\(line.map { " line \($0)" } ?? ""): "
                            dismiss()
                        }
                    }
                    switch workspace.changesState(threadID) {
                    case .files:
                        EmptyView()
                    case .loading:
                        ProgressView()
                            .tint(Palette.muted)
                            .padding(.top, 40)
                            .accessibilityLabel("Loading changes")
                    case let .failed(message):
                        Text(message)
                            .font(.ui(15))
                            .foregroundStyle(Palette.muted)
                            .multilineTextAlignment(.center)
                            .padding(.horizontal, 16)
                            .padding(.top, 40)
                    case .empty:
                        ChangesEmpty()
                    }
                }
                .padding(.horizontal, 12)
                .padding(.top, 8)
                .padding(.bottom, 16)
            }

            HStack(spacing: 10) {
                Button("Ask for changes") {
                    dismiss()
                }
                .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 46, expand: true))
                Button("Commit & open PR") {
                    workspace.send("Commit these changes and open a pull request.", to: threadID)
                    dismiss()
                }
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46, expand: true))
                .disabled(files.isEmpty || thread?.indicator == .working)
            }
            .padding(.horizontal, 16)
            .padding(.top, 10)
            .padding(.bottom, 8)
            .overlay(alignment: .top) { Rectangle().fill(Palette.hairline).frame(height: 1) }
        }
        .foregroundStyle(Palette.text)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        // On an iPad a page-sized sheet: diffs need the room.
        .presentationSizing(.page)
        .presentationBackground(Palette.panel)
        .presentationCornerRadius(Metrics.sheetRadius)
        .task { await workspace.loadDiff(threadID) }
        .onAppear {
            if collapsed == nil {
                collapsed = Set(files.dropFirst().filter(\.startsCollapsed).map(\.id))
                    .union(files.count > 3 ? Set(files.dropFirst().map(\.id)) : [])
            }
        }
    }

    private func isCollapsed(_ file: DiffFile) -> Bool {
        collapsed?.contains(file.id) ?? file.startsCollapsed
    }

    private func toggle(_ file: DiffFile) {
        var set = collapsed ?? []
        if set.contains(file.id) { set.remove(file.id) } else { set.insert(file.id) }
        withAnimation(.easeInOut(duration: 0.2)) { collapsed = set }
    }
}

private struct DiffFileCard: View {
    var file: DiffFile
    var collapsed: Bool
    var toggle: () -> Void
    var ask: (Int?) -> Void
    /// A long file draws its first `DiffFile.lineCap` lines until asked.
    @State private var showAll = false

    var body: some View {
        VStack(spacing: 0) {
            Button(action: toggle) {
                HStack(spacing: 8) {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundStyle(Palette.faint)
                        .rotationEffect(.degrees(collapsed ? 0 : 90))
                    Text("\(Text(file.directory).foregroundStyle(Palette.faint))\(Text(file.fileName).foregroundStyle(Palette.text))")
                        .lineLimit(1)
                        .truncationMode(.head)
                        .layoutPriority(-1)
                    DiffStatusTag(status: file.status)
                    Spacer(minLength: 6)
                    DiffCounts(additions: file.additions, deletions: file.deletions, font: .uiMono(13))
                        .fixedSize()
                }
                .font(.uiMono(13, .medium))
                .padding(.horizontal, 12)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if !collapsed {
                let shown = showAll ? file.lines : Array(file.lines.prefix(DiffFile.lineCap))
                let marks = DiffEmphasis.ranges(in: shown)
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(shown.enumerated()), id: \.offset) { index, line in
                        DiffLineRow(line: line, marks: marks[index] ?? [])
                            .contextMenu {
                                Button("Ask about this line", systemImage: "text.bubble") { ask(line.number) }
                                Button("Copy", systemImage: "doc.on.doc") { UIPasteboard.general.string = line.code }
                            }
                            // A drawn rectangle: a plain colour behind a row with a menu comes out rounded.
                            .background { Rectangle().fill(line.kind.fill) }
                            .overlay(alignment: .leading) { Rectangle().fill(line.kind.bar).frame(width: 2) }
                    }
                    if shown.count < file.lines.count {
                        Button("Show all \(file.lines.count) lines") { showAll = true }
                            .font(.ui(13.5, .medium))
                            .foregroundStyle(Palette.accent)
                            .frame(maxWidth: .infinity, minHeight: Metrics.minTarget)
                            .contentShape(Rectangle())
                            .buttonStyle(.plain)
                    }
                }
                .overlay(alignment: .top) { Rectangle().fill(Palette.hairline).frame(height: 1) }
            }
        }
        .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Palette.hairline))
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
    }
}

/// One row of a diff: a hunk header, or a line with its number, its `+` or
/// `−`, and its code. Unchanged lines carry no mark, so the changes stand out.
private struct DiffLineRow: View {
    var line: DiffLine
    /// The changed words of an edited line (`DiffEmphasis`), as character ranges of its code.
    var marks: [Range<Int>] = []

    var body: some View {
        if line.kind == .hunk {
            let parts = line.hunkParts
            // What git names for the hunk (a function, a heading) reads clearer than its range.
            Text("\(Text(parts.range).foregroundStyle(Palette.faint))\(Text(parts.context.isEmpty ? "" : "  \(parts.context)").foregroundStyle(Palette.diffHunkText))")
                .font(.uiMono(11))
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.vertical, 4)
        } else {
            HStack(alignment: .top, spacing: 0) {
                Text(line.number.map(String.init) ?? "")
                    .foregroundStyle(Palette.faint)
                    .frame(width: 32, alignment: .trailing)
                Text(marker)
                    .foregroundStyle(tone)
                    .frame(width: 16)
                Text(code)
                    .foregroundStyle(foreground)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .font(.uiMono(11.5))
            .padding(.vertical, 1.5)
            .padding(.trailing, 8)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel("\(spoken)\(line.code)")
        }
    }

    /// The code, with the changed words on a stronger tint.
    private var code: AttributedString {
        let characters = Array(line.code)
        var out = AttributedString()
        var at = 0
        for range in marks where range.lowerBound >= at && range.upperBound <= characters.count {
            out += AttributedString(String(characters[at..<range.lowerBound]))
            var piece = AttributedString(String(characters[range]))
            piece.backgroundColor = line.kind == .added ? Palette.diffAddWord : Palette.diffDelWord
            out += piece
            at = range.upperBound
        }
        out += AttributedString(String(characters[at...]))
        return out
    }

    private var marker: String {
        switch line.kind {
        case .added: "+"
        case .removed: "−"
        case .hunk, .context: ""
        }
    }

    private var spoken: String {
        switch line.kind {
        case .added: "Added: "
        case .removed: "Removed: "
        case .hunk, .context: ""
        }
    }

    private var tone: Color {
        switch line.kind {
        case .added: Palette.success
        case .removed: Palette.danger
        case .hunk, .context: .clear
        }
    }

    private var foreground: Color {
        switch line.kind {
        case .added: Palette.diffAddText
        case .removed: Palette.diffDelText
        case .hunk: Palette.diffHunkText
        case .context: Palette.text
        }
    }
}

private extension DiffLine.Kind {
    /// The wash behind a row of this kind.
    var fill: Color {
        switch self {
        case .added: Palette.diffAddFill
        case .removed: Palette.diffDelFill
        case .hunk: Palette.diffHunkFill
        case .context: .clear
        }
    }

    /// The bar at the leading edge of an added or removed row.
    var bar: Color {
        switch self {
        case .added: Palette.diffAddBar
        case .removed: Palette.diffDelBar
        case .hunk, .context: .clear
        }
    }
}

/// New, Deleted or Renamed after a file's name; nothing for a plain edit.
private struct DiffStatusTag: View {
    var status: DiffFile.Status

    var body: some View {
        if let word = status.word {
            Text(word)
                .font(.ui(11, .medium))
                .foregroundStyle(tone)
                .padding(.horizontal, 6)
                .frame(height: 18)
                .background(tone.opacity(0.13), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                .fixedSize()
        }
    }

    private var tone: Color {
        switch status {
        case .added: Palette.success
        case .deleted: Palette.danger
        case .modified, .renamed: Palette.muted
        }
    }
}

/// The share of additions and deletions, as one slim bar beside the counts.
private struct DiffStatBar: View {
    var additions: Int
    var deletions: Int

    var body: some View {
        let total = additions + deletions
        if total > 0 {
            GeometryReader { proxy in
                HStack(spacing: 1) {
                    Rectangle().fill(Palette.success)
                        .frame(width: max(0, (proxy.size.width - 1) * CGFloat(additions) / CGFloat(total)))
                    Rectangle().fill(Palette.danger)
                }
            }
            .frame(width: 36, height: 4)
            .clipShape(Capsule())
            .accessibilityHidden(true)
        }
    }
}

/// Nothing to show: says so, and what will show up here.
private struct ChangesEmpty: View {
    var body: some View {
        VStack(spacing: 6) {
            Image(systemName: "checkmark.circle")
                .font(.system(size: 26, weight: .light))
                .foregroundStyle(Palette.faint)
                .padding(.bottom, 4)
            Text("No uncommitted changes")
                .font(.ui(15, .medium))
                .foregroundStyle(Palette.muted)
            Text("Edits the agent makes in this checkout show up here.")
                .font(.ui(13.5))
                .foregroundStyle(Palette.faint)
                .multilineTextAlignment(.center)
        }
        .padding(.horizontal, 24)
        .padding(.top, 40)
        .accessibilityElement(children: .combine)
    }
}
