import SwiftUI

struct StagedHandoff: Identifiable {
    var id = UUID()
    var title: String
    var prompt: String
    var detail: ChangeRequestDetail
    var hostID: String
    /// The thread linked to the PR, if any: the default destination.
    var threadID: String?
}

/// The prompt is shown, and editable, before anything is sent: pull request
/// text is untrusted, and the person must see everything the agent will read
/// (the desktop stages it in the composer for the same reason).
struct HandoffSheet: View {
    var staged: StagedHandoff

    enum Target: Hashable { case thread, newThread }

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    @State private var prompt = ""
    @State private var target = Target.thread
    @State private var model = ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high")

    private var thread: ThreadSummary? { staged.threadID.flatMap { workspace.thread($0) } }
    private var host: Host? { workspace.host(staged.hostID) }

    /// The host project for the PR's repository, else the thread's, else the first.
    private var project: Project? {
        let name = staged.detail.repository.split(separator: "/").last.map(String.init)
        return host?.projects.first { $0.name == name } ?? thread?.project ?? host?.projects.first
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                Button("Cancel") { dismiss() }
                    .keyboardShortcut(.cancelAction)
                    .font(.ui(16))
                    .foregroundStyle(Palette.muted)
                Spacer()
                Text(staged.title).font(.ui(17, .semibold))
                Spacer()
                Button("Send") { send() }
                    .font(.ui(16, .semibold))
                    .disabled(!canSend)
            }
            .padding(.horizontal, 18)
            .padding(.top, 20)
            .padding(.bottom, 14)

            if thread != nil {
                MatteSegmented(selection: $target, options: [.thread, .newThread]) {
                    $0 == .thread ? "This session" : "New session"
                }
                .padding(.horizontal, 16)
            }
            HStack(spacing: 8) {
                if target == .thread, let thread {
                    ProjectChip(project: thread.project)
                    Text(thread.title).lineLimit(1)
                } else {
                    if let project { ProjectChip(project: project); Text(project.name) }
                    Text("· \(host?.name ?? "")").foregroundStyle(Palette.faint)
                    Spacer()
                    ModelButton(choice: $model, hostID: staged.hostID)
                }
                Spacer(minLength: 0)
            }
            .font(.ui(14, .medium))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 20)
            .padding(.top, 12)

            TextEditor(text: $prompt)
                .font(.uiMono(12.5))
                .foregroundStyle(Palette.text)
                .scrollContentBackground(.hidden)
                .padding(10)
                .background(Palette.canvas, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Palette.hairline))
                .padding(.horizontal, 16)
                .padding(.top, 12)
            Text("Pull request text is shown as the agent will read it. Edit anything before sending.")
                .font(.ui(12.5))
                .foregroundStyle(Palette.faint)
                .padding(.horizontal, 20)
                .padding(.vertical, 10)
        }
        .foregroundStyle(Palette.text)
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Palette.panel)
        .presentationCornerRadius(Metrics.sheetRadius)
        .onAppear {
            prompt = staged.prompt
            target = thread == nil ? .newThread : .thread
            if let last = workspace.threads.filter({ $0.hostID == staged.hostID }).max(by: { $0.updatedAt < $1.updatedAt }) {
                model = last.model
            }
        }
    }

    private var canSend: Bool {
        host?.link.isOnline == true && !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (target == .thread ? thread != nil : project != nil)
    }

    private func send() {
        let id: String
        if target == .thread, let thread {
            workspace.send(prompt, to: thread.id)
            id = thread.id
        } else if let project {
            id = workspace.createThread(
                hostID: staged.hostID, project: project, branch: staged.detail.baseRefName.isEmpty ? "main" : staged.detail.baseRefName,
                newWorktree: true, model: model, access: .acceptEdits, prompt: prompt
            )
            if let index = workspace.index(of: id) {
                workspace.threads[index].title = "\(staged.title): #\(staged.detail.number)"
                workspace.threads[index].pullRequest = staged.detail.number
                workspace.threads[index].pullRequestURL = staged.detail.url
            }
        } else {
            return
        }
        dismiss()
        app.openThread(id)
    }
}
