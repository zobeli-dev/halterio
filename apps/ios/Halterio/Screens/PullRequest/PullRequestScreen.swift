import SwiftUI

/// One pull request, from `GetChangeRequest` on the computer that owns the
/// checkout. Actions don't call GitHub from the phone: they stage the
/// desktop's handoff prompts for an agent (`pull_request_handoff.rs`), and
/// comments go through `PostChangeRequestComment`.
struct PullRequestScreen: View {
    var url: String
    var hostID: String

    enum Tab: String, CaseIterable { case overview = "Overview", activity = "Activity" }

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @Environment(\.openURL) private var openURL

    /// `-prTab Activity` opens the second tab, for captures.
    @State private var tab = UserDefaults.standard.string(forKey: "prTab").flatMap(Tab.init(rawValue:)) ?? .overview
    @State private var staged: StagedHandoff?
    @State private var showFiles = false

    var body: some View {
        let cached = workspace.changeRequests[url]
        let host = workspace.host(hostID)
        Group {
            if let detail = cached?.detail {
                content(detail, fetchedAt: cached?.fetchedAt, host: host)
            } else if let error = workspace.changeRequestErrors[url] {
                ContentUnavailableView {
                    Label("Couldn’t load the pull request", systemImage: "arrow.triangle.pull")
                } description: {
                    Text(error)
                } actions: {
                    Button("Try again") { Task { await workspace.loadChangeRequest(url, hostID: hostID, refresh: true) } }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 40))
                }
                .foregroundStyle(Palette.text)
            } else {
                ProgressView().tint(Palette.muted).frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(Palette.canvas)
        .screenHeader(ScreenHeader(
            title: cached.map { "#\($0.detail.number)" } ?? "Pull request",
            subtitle: cached?.detail.repository ?? host?.name
        ) {
            Menu {
                Button("Open on GitHub", systemImage: "safari") { if let link = SafeLinks.pullRequest(url) { openURL(link) } }
                Button("Copy link", systemImage: "link") { UIPasteboard.general.string = url }
                Button("Refresh", systemImage: "arrow.clockwise") {
                    Task { await workspace.loadChangeRequest(url, hostID: hostID, refresh: true) }
                }
            } label: {
                Image(systemName: "ellipsis")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(Palette.text)
                    .frame(width: 34, height: 34)
                    .matteGlass(.panel, in: Circle())
                    .frame(width: Metrics.minTarget, height: Metrics.minTarget)
            }
            .accessibilityLabel("More")
        })
        .task { await workspace.loadChangeRequest(url, hostID: hostID) }
        .refreshable { await workspace.loadChangeRequest(url, hostID: hostID, refresh: true) }
        .sheet(item: $staged) { staged in
            HandoffSheet(staged: staged)
        }
        .sheet(isPresented: $showFiles) {
            if let detail = cached?.detail { PullRequestFilesSheet(detail: detail) }
        }
    }

    private func content(_ detail: ChangeRequestDetail, fetchedAt: Date?, host: Host?) -> some View {
        let thread = workspace.thread(forPullRequest: url)
        let assessment = ChangeRequestAssessment(detail)
        let online = host?.link.isOnline ?? false
        return ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let error = workspace.changeRequestErrors[url], let fetchedAt {
                    StaleBanner(message: error, fetchedAt: fetchedAt)
                        .padding(.bottom, 14)
                }
                StateLine(detail: detail)
                Text(detail.title)
                    .font(.ui(22, .semibold, relativeTo: .title2))
                    .foregroundStyle(Palette.text)
                    .padding(.top, 10)
                    .textSelection(.enabled)
                HStack(spacing: 8) {
                    Avatar(login: detail.author.login, size: 22)
                    Text(detail.author.login).font(.ui(14.5, .medium)).foregroundStyle(Palette.text)
                    Spacer()
                    if let updated = workspace.listing(url)?.updatedAt ?? detail.lastActivity {
                        Text("Updated \(Formatting.ago(updated))").font(.ui(13)).foregroundStyle(Palette.faint)
                    }
                }
                .padding(.top, 14)
                HStack(spacing: 6) {
                    Text(detail.baseRefName)
                    Image(systemName: "arrow.left").font(.system(size: 10, weight: .semibold))
                    Text(detail.headRefName).lineLimit(1).truncationMode(.middle)
                }
                .font(.uiMono(12.5))
                .foregroundStyle(Palette.muted)
                .padding(.top, 10)

                MatteSegmented(selection: $tab, options: Tab.allCases, label: \.rawValue)
                    .padding(.top, 18)

                switch tab {
                case .overview:
                    StatusCard(detail: detail, assessment: assessment, online: online) { method in
                        staged = StagedHandoff(
                            title: method.label, prompt: HandoffPrompt.merge(detail, method: method),
                            detail: detail, hostID: hostID, threadID: thread?.id
                        )
                    }
                    .padding(.top, 14)
                    Text("Description")
                        .font(.ui(15, .medium))
                        .foregroundStyle(Palette.muted)
                        .padding(.top, 24)
                        .padding(.bottom, 10)
                    if detail.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text("No description provided.").font(.ui(15)).foregroundStyle(Palette.faint)
                    } else {
                        MarkdownBlocks(text: detail.body)
                    }
                case .activity:
                    ActivityList(detail: detail, url: url, hostID: hostID, online: online)
                        .padding(.top, 14)
                }
            }
            .readableWidth()
            .padding(.horizontal, 18)
            .padding(.top, 14)
            .padding(.bottom, 120)
        }
        .overlay(alignment: .bottom) {
            BottomBar(
                detail: detail, assessment: assessment, thread: thread, online: online,
                stage: { kind in
                    staged = StagedHandoff(
                        title: kind.label, prompt: HandoffPrompt.make(kind, detail),
                        detail: detail, hostID: hostID, threadID: thread?.id
                    )
                },
                openThread: { if let thread { app.push(.thread(thread.id)) } },
                showFiles: { showFiles = true }
            )
        }
    }
}

// MARK: Header pieces

private struct StateLine: View {
    var detail: ChangeRequestDetail

    var body: some View {
        HStack(spacing: 10) {
            PullRequestStateBadge(lifecycle: detail.lifecycle)
            // Exact counts here, as GitHub shows them; rows use the compact form.
            HStack(spacing: 6) {
                if detail.additions > 0 { Text("+\(detail.additions.formatted())").foregroundStyle(Palette.success) }
                if detail.deletions > 0 { Text("−\(detail.deletions.formatted())").foregroundStyle(Palette.danger) }
            }
            .font(.ui(13, .medium))
            Text("\(detail.changedFileCount) \(detail.changedFileCount == 1 ? "file" : "files")")
                .font(.ui(13))
                .foregroundStyle(Palette.muted)
        }
    }
}

struct PullRequestStateBadge: View {
    var lifecycle: ChangeRequestDetail.Lifecycle

    var body: some View {
        Label(title, systemImage: symbol)
            .font(.ui(13, .semibold))
            .foregroundStyle(color)
            .labelStyle(.titleAndIcon)
            .imageScale(.small)
    }

    private var title: String {
        switch lifecycle {
        case .open: "Open"
        case .draft: "Draft"
        case .merged: "Merged"
        case .closed: "Closed"
        }
    }

    private var symbol: String {
        switch lifecycle {
        case .open, .draft: "arrow.triangle.pull"
        case .merged: "arrow.triangle.merge"
        case .closed: "xmark.circle"
        }
    }

    var color: Color {
        switch lifecycle {
        case .open: Palette.success
        case .draft: Palette.muted
        case .merged: Color(hex: 0xA78BFA)
        case .closed: Palette.danger
        }
    }
}

/// GitHub avatars by login, with a monogram while loading or offline.
struct Avatar: View {
    var login: String
    var size: CGFloat

    var body: some View {
        AsyncImage(url: URL(string: "https://github.com/\(login).png?size=\(Int(size * 3))")) { phase in
            if let image = phase.image {
                image.resizable().scaledToFill()
            } else {
                Text(login.prefix(1).uppercased())
                    .font(.ui(size * 0.45, .semibold))
                    .foregroundStyle(Palette.text)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Palette.selected)
            }
        }
        .frame(width: size, height: size)
        .clipShape(Circle())
        .accessibilityHidden(true)
    }
}

private struct StaleBanner: View {
    var message: String
    var fetchedAt: Date

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Image(systemName: "wifi.slash").foregroundStyle(Palette.warning)
            VStack(alignment: .leading, spacing: 2) {
                Text("Showing what was loaded \(Formatting.ago(fetchedAt))").font(.ui(13.5, .semibold))
                Text(message).font(.ui(12.5)).foregroundStyle(Palette.muted)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.requestFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Palette.requestEdge))
    }
}

/// A segmented control in the matte material (the system one is Liquid Glass
/// on iOS 26).
struct MatteSegmented<Option: Hashable>: View {
    @Binding var selection: Option
    var options: [Option]
    var label: (Option) -> String

    var body: some View {
        HStack(spacing: 2) {
            ForEach(options, id: \.self) { option in
                let selected = option == selection
                Button {
                    withAnimation(.easeInOut(duration: 0.18)) { selection = option }
                } label: {
                    Text(label(option))
                        .font(.ui(14, .medium))
                        .foregroundStyle(selected ? Palette.text : Palette.muted)
                        .frame(maxWidth: .infinity, minHeight: 34)
                        .background(selected ? Palette.selected : .clear, in: Capsule())
                        .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .padding(3)
        .background(Palette.panel, in: Capsule())
    }
}

// MARK: Overview

private struct StatusCard: View {
    var detail: ChangeRequestDetail
    var assessment: ChangeRequestAssessment
    var online: Bool
    var merge: (MergeMethod) -> Void

    @State private var checksOpen = false
    @State private var method = MergeMethod.squash
    @Environment(\.openURL) private var openURL

    var body: some View {
        let ci = detail.effectiveCI
        VStack(alignment: .leading, spacing: 0) {
            Button {
                guard !detail.statusCheckRollup.isEmpty else { return }
                withAnimation(.easeInOut(duration: 0.2)) { checksOpen.toggle() }
            } label: {
                CardRow(icon: ciSymbol(ci.state), iconColor: ciColor(ci.state), title: ciTitle(ci)) {
                    if !detail.statusCheckRollup.isEmpty {
                        Image(systemName: "chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(Palette.faint)
                            .rotationEffect(.degrees(checksOpen ? 180 : 0))
                    }
                }
            }
            .buttonStyle(.plain)
            if checksOpen {
                VStack(spacing: 0) {
                    ForEach(detail.statusCheckRollup) { check in
                        Button {
                            if let link = URL(string: check.link), link.scheme == "https" { openURL(link) }
                        } label: {
                            HStack(spacing: 10) {
                                Image(systemName: outcomeSymbol(check.outcome))
                                    .foregroundStyle(outcomeColor(check.outcome))
                                    .frame(width: 18)
                                Text(check.displayName).font(.ui(14)).foregroundStyle(Palette.text)
                                Spacer()
                                Text(check.status.lowercased().replacingOccurrences(of: "_", with: " "))
                                    .font(.ui(12.5)).foregroundStyle(Palette.faint)
                            }
                            .padding(.leading, 36)
                            .padding(.trailing, 14)
                            .frame(minHeight: 36)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.bottom, 6)
            }
            Divider().overlay(Palette.hairline)
            CardRow(icon: "person.2", iconColor: Palette.muted, title: reviewTitle) {
                Text(reviewDetail).font(.ui(13)).foregroundStyle(Palette.faint).lineLimit(1)
            }
            Divider().overlay(Palette.hairline)
            CardRow(icon: "arrow.triangle.branch", iconColor: mergeColor, title: "Branch") {
                Text(mergeDetail).font(.ui(13)).foregroundStyle(mergeColor == Palette.danger ? Palette.danger : Palette.faint)
            }

            HStack(spacing: 0) {
                Button { merge(method) } label: {
                    Label(method.label, systemImage: "arrow.triangle.merge")
                        .font(.ui(15, .semibold))
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                Rectangle().fill(Palette.hairline).frame(width: 1, height: 26)
                Menu {
                    Picker("Merge method", selection: $method) {
                        ForEach(MergeMethod.allCases) { Text($0.label).tag($0) }
                    }
                } label: {
                    Image(systemName: "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .frame(width: 48, height: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel("Merge method")
            }
            .foregroundStyle(canMerge ? Palette.onPlate : Palette.faint)
            .background(canMerge ? AnyShapeStyle(Palette.plate) : AnyShapeStyle(Color.black.opacity(0.22)), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .disabled(!canMerge)
            .padding(.horizontal, 14)
            .padding(.top, 12)

            Text(MarkdownText.attributed(footnote, codeSize: 11.5))
                .environment(\.openURL, SafeLinks.webLinksOnly)
                .font(.ui(12.5))
                .foregroundStyle(Palette.faint)
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .padding(.bottom, 14)
        }
        .background(Palette.panel, in: RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
    }

    private var canMerge: Bool {
        detail.lifecycle == .open && assessment.blockers.isEmpty && online
    }

    private var footnote: String {
        switch detail.lifecycle {
        case .merged: return "This pull request has been merged."
        case .closed: return "This pull request is closed."
        case .draft: return "Drafts can’t be merged. Mark it ready for review on GitHub."
        case .open:
            if !online { return "The computer is offline. Merging runs there, through its agent." }
            if !assessment.blockers.isEmpty {
                return "Blocked: " + assessment.blockers.map(\.rawValue).joined(separator: ", ") + "."
            }
            return "Merging asks the agent to check the PR and run `gh pr merge` on the computer. You review the prompt first."
        }
    }

    private func ciTitle(_ ci: ChangeRequestCI) -> String {
        guard ci.totalCount > 0, ci.state != .noChecks else { return ci.state.label }
        let passed = detail.statusCheckRollup.filter { $0.outcome == .passed }.count
        switch ci.state {
        case .passed: return "All checks passed · \(passed)/\(ci.totalCount)"
        case .failed: return "\(detail.statusCheckRollup.filter { $0.outcome == .failed }.count) failing · \(ci.totalCount) checks"
        default: return "\(ci.state.label) · \(ci.totalCount) checks"
        }
    }

    private var reviewTitle: String {
        switch detail.decision {
        case .approved: "Approved"
        case .changesRequested: "Changes requested"
        case .reviewRequired: "Review required"
        case .unknown: "Reviews"
        }
    }

    private var reviewDetail: String {
        let reviewers = detail.reviewers
        if let first = reviewers.first {
            return reviewers.count == 1 ? first.login : "\(first.login) +\(reviewers.count - 1)"
        }
        if detail.viewerReviewRequested == true { return "You’re requested" }
        return detail.reviews.isEmpty ? "None yet" : "\(detail.reviews.count) comments"
    }

    private var mergeDetail: String {
        switch detail.mergeability {
        case .mergeable: "No conflicts with \(detail.baseRefName)"
        case .conflicting: "Conflicts with \(detail.baseRefName)"
        case .unknown: "Not reported"
        }
    }

    private var mergeColor: Color {
        detail.mergeability == .conflicting ? Palette.danger : Palette.muted
    }

    private func ciSymbol(_ state: CiState) -> String {
        switch state {
        case .passed: "checkmark.circle.fill"
        case .failed: "xmark.circle.fill"
        case .pending: "clock"
        case .skipped: "arrow.uturn.right.circle"
        case .noChecks, .unknown: "minus"
        }
    }

    private func ciColor(_ state: CiState) -> Color {
        switch state {
        case .passed: Palette.success
        case .failed: Palette.danger
        case .pending: Palette.warning
        default: Palette.muted
        }
    }

    private func outcomeSymbol(_ outcome: ChangeRequestCheck.Outcome) -> String {
        switch outcome {
        case .passed: "checkmark.circle.fill"
        case .failed: "xmark.circle.fill"
        case .skipped: "arrow.uturn.right.circle"
        case .pending: "clock"
        }
    }

    private func outcomeColor(_ outcome: ChangeRequestCheck.Outcome) -> Color {
        switch outcome {
        case .passed: Palette.success
        case .failed: Palette.danger
        case .skipped: Palette.faint
        case .pending: Palette.warning
        }
    }
}

private struct CardRow<Trailing: View>: View {
    var icon: String
    var iconColor: Color
    var title: String
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: icon)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(iconColor)
                .frame(width: 22)
            Text(title).font(.ui(15, .medium)).foregroundStyle(Palette.text)
            Spacer(minLength: 8)
            trailing
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 48)
        .contentShape(Rectangle())
    }
}

// MARK: Activity

private struct ActivityList: View {
    var detail: ChangeRequestDetail
    var url: String
    var hostID: String
    var online: Bool

    @Environment(Workspace.self) private var workspace
    @State private var draft = ""
    @State private var posting = false
    @State private var error: String?

    var body: some View {
        let items = detail.activity
        VStack(alignment: .leading, spacing: 12) {
            if items.isEmpty {
                Text("No comments or reviews yet.")
                    .font(.ui(15))
                    .foregroundStyle(Palette.faint)
                    .padding(.vertical, 20)
            }
            ForEach(items) { item in
                ActivityRow(item: item)
            }
            VStack(alignment: .leading, spacing: 10) {
                TextField("Leave a comment", text: $draft, axis: .vertical)
                    .font(.ui(15.5))
                    .lineLimit(2 ... 8)
                HStack {
                    if let error {
                        Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger).lineLimit(2)
                    } else {
                        Text("Posted on GitHub as \(detail.viewerLogin ?? "you"), through the computer.")
                            .font(.ui(12.5)).foregroundStyle(Palette.faint)
                    }
                    Spacer()
                    Button(posting ? "Posting…" : "Comment") {
                        posting = true
                        error = nil
                        Task {
                            do {
                                try await workspace.postComment(draft, on: url, hostID: hostID)
                                draft = ""
                            } catch {
                                self.error = "Couldn’t post the comment. \(error.localizedDescription)"
                            }
                            posting = false
                        }
                    }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary))
                    .disabled(posting || !online || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            .padding(14)
            .background(Palette.panel, in: RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
            .padding(.top, 6)
        }
    }
}

private struct ActivityRow: View {
    var item: ActivityItem

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Avatar(login: item.comment.author.login, size: 22)
                Text(item.comment.author.login).font(.ui(14, .semibold)).foregroundStyle(Palette.text)
                if let badge { badge }
                Spacer()
                if let date = item.comment.date {
                    Text(Formatting.age(date)).font(.ui(12.5)).foregroundStyle(Palette.faint)
                }
            }
            if case let .inline(path, line, resolved) = item.kind {
                HStack(spacing: 6) {
                    Image(systemName: "doc.text").font(.system(size: 10))
                    Text(line.map { "\(path):\($0)" } ?? path).lineLimit(1).truncationMode(.head)
                    if resolved { Text("· resolved") }
                }
                .font(.uiMono(12))
                .foregroundStyle(Palette.muted)
            }
            if !item.comment.body.isEmpty {
                MarkdownBlocks(text: item.comment.body, bodySize: 14.5)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.panel.opacity(0.6), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Palette.hairline))
    }

    private var badge: Text? {
        guard case .review = item.kind else { return nil }
        switch item.comment.state {
        case "APPROVED": return Text("approved").foregroundStyle(Palette.success).font(.ui(12.5, .medium))
        case "CHANGES_REQUESTED": return Text("requested changes").foregroundStyle(Palette.danger).font(.ui(12.5, .medium))
        default: return Text("reviewed").foregroundStyle(Palette.muted).font(.ui(12.5, .medium))
        }
    }
}

// MARK: Bottom bar

private struct BottomBar: View {
    var detail: ChangeRequestDetail
    var assessment: ChangeRequestAssessment
    var thread: ThreadSummary?
    var online: Bool
    var stage: (PullRequestHandoff) -> Void
    var openThread: () -> Void
    var showFiles: () -> Void

    var body: some View {
        HStack(spacing: 12) {
            Menu {
                Section("Hand to an agent") {
                    ForEach(PullRequestHandoff.allCases) { kind in
                        Button {
                            stage(kind)
                        } label: {
                            Label {
                                Text(kind.label)
                                Text(kind.summary)
                            } icon: {
                                Image(systemName: kind.symbol)
                            }
                        }
                        .disabled(!assessment.handoffs.contains(kind))
                    }
                }
            } label: {
                Image(systemName: "sparkles")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(Palette.text)
                    .frame(width: 52, height: 52)
                    .matteGlass(.panel, in: Circle())
            }
            .disabled(!online || assessment.handoffs.isEmpty)
            .accessibilityLabel("Hand to an agent")

            Spacer()
            if thread != nil {
                Button("Continue session", action: openThread)
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 52))
            } else {
                Button("Review in a session") { stage(.review) }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 52))
                    .disabled(!online || !assessment.handoffs.contains(.review))
            }
            Spacer()

            Button(action: showFiles) {
                Image(systemName: "doc.text")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(Palette.text)
                    .frame(width: 52, height: 52)
                    .matteGlass(.panel, in: Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Files changed")
        }
        .padding(.horizontal, 20)
        .padding(.top, 24)
        .padding(.bottom, 4)
        .background {
            LinearGradient(colors: [Palette.canvas.opacity(0), Palette.canvas], startPoint: .top, endPoint: .center)
                .ignoresSafeArea()
        }
    }
}

// MARK: Files

struct PullRequestFilesSheet: View {
    var detail: ChangeRequestDetail
    @Environment(\.openURL) private var openURL

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Text("Files changed").font(.ui(17, .semibold))
                Spacer()
                DiffCounts(additions: detail.additions, deletions: detail.deletions, font: .uiMono(13))
            }
            .padding(.horizontal, 18)
            .padding(.top, 22)
            .padding(.bottom, 12)
            ScrollView {
                VStack(spacing: 0) {
                    ForEach(detail.files) { file in
                        HStack(spacing: 8) {
                            Text(file.path)
                                .font(.uiMono(12.5))
                                .foregroundStyle(Palette.text)
                                .lineLimit(1)
                                .truncationMode(.head)
                            Spacer(minLength: 8)
                            DiffCounts(additions: file.additions, deletions: file.deletions, font: .uiMono(12.5))
                        }
                        .padding(.horizontal, 14)
                        .frame(minHeight: 40)
                        Rectangle().fill(Palette.hairline).frame(height: 1).padding(.leading, 14)
                    }
                    if detail.changedFileCount > detail.files.count {
                        Text("\(detail.changedFileCount - detail.files.count) more files on GitHub")
                            .font(.ui(13)).foregroundStyle(Palette.faint)
                            .padding(14)
                    }
                }
                .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.horizontal, 12)
            }
            Button("Open the diff on GitHub") {
                // MB-6: only a github.com pull request page.
                if let link = SafeLinks.pullRequest(detail.url), let files = URL(string: link.absoluteString + "/files") { openURL(files) }
            }
            .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 46, expand: true))
            .padding(16)
        }
        .foregroundStyle(Palette.text)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Palette.panel)
        .presentationCornerRadius(Metrics.sheetRadius)
    }
}
