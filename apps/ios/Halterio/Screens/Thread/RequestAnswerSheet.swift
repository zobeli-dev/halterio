import SwiftUI

/// One pending request can be visible in the list, the dock and the sheet.
/// All three follow the same in-flight response and its error.
struct RequestStatus: View {
    let online: Bool
    let submitting: Bool
    let error: String?
    let question: Bool

    init(_ workspace: Workspace, threadID: String, request: PendingRequest) {
        let thread = workspace.thread(threadID)
        online = thread.flatMap { workspace.host($0.hostID) }?.link.isOnline == true
        submitting = workspace.isAnswering(threadID)
        error = workspace.responseError(threadID)
        question = !request.questions.isEmpty
    }

    var canRespond: Bool { online && !submitting }

    var body: some View {
        if submitting {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text("Submitting…")
            }
            .font(.ui(13, .medium))
            .foregroundStyle(Palette.muted)
        } else if !online {
            Label(question ? "Reconnect to submit your answer." : "Reconnect to respond.", systemImage: "wifi.slash")
                .font(.ui(13, .medium))
                .foregroundStyle(Palette.muted)
        } else if let error {
            Label(error, systemImage: "exclamationmark.triangle")
                .font(.ui(14, .medium))
                .foregroundStyle(Palette.danger)
                .accessibilityIdentifier("request-error")
        }
    }
}

extension View {
    func responseEnabled(_ enabled: Bool) -> some View {
        disabled(!enabled).opacity(enabled ? 1 : 0.6)
    }
}

/// Lives on the request card. Closing the sheet or retrying a failed response
/// keeps these answers independent of the session composer's draft.
struct RequestDraft {
    var picked: [String: [Int]] = [:]
    var typed: [String: String] = [:]

    mutating func select(_ index: Int, for question: RequestQuestion) {
        var choices = picked[question.id] ?? []
        if !question.multiSelect {
            choices = [index]
        } else if let offset = choices.firstIndex(of: index) {
            choices.remove(at: offset)
        } else {
            choices.append(index)
        }
        picked[question.id] = choices
    }

    func text(for question: RequestQuestion) -> String {
        typed[question.id] ?? question.prefill ?? ""
    }

    func writtenAnswer(for question: RequestQuestion) -> String? {
        let raw = text(for: question)
        let answer = question.multiline ? raw : raw.trimmingCharacters(in: .whitespacesAndNewlines)
        return !answer.isEmpty || (question.multiline && question.options.isEmpty) ? answer : nil
    }

    func labels(for question: RequestQuestion) -> [String] {
        if let answer = writtenAnswer(for: question) { return [answer] }
        return picked[question.id, default: []].compactMap { index in
            question.options.indices.contains(index) ? question.options[index] : nil
        }
    }

    /// Like the web wizard, show a preview before any pick and prefer the
    /// latest selection with a preview after that.
    func preview(for question: RequestQuestion) -> (label: String, text: String)? {
        let selected = picked[question.id, default: []]
        for index in Array(selected.reversed()) + question.options.indices {
            guard question.options.indices.contains(index), question.optionDetails.indices.contains(index),
                  let preview = question.optionDetails[index].preview, !preview.isEmpty else { continue }
            return (question.options[index], preview)
        }
        return nil
    }
}

struct RequestAnswerSheet: View {
    let threadID: String
    let request: PendingRequest
    @Binding var draft: RequestDraft

    @Environment(Workspace.self) private var workspace
    @Environment(\.dismiss) private var dismiss
    @State private var page = 0
    @FocusState private var editing: Bool

    private var questions: [RequestQuestion] { request.questions }

    var body: some View {
        let status = RequestStatus(workspace, threadID: threadID, request: request)
        if questions.indices.contains(page) {
            let question = questions[page]
            VStack(spacing: 0) {
                PickerHeader(
                    title: "Answer",
                    subtitle: questions.count > 1 ? "Question \(page + 1) of \(questions.count)" : request.harness.name,
                    leading: .close
                )
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        Text(verbatim: question.prompt)
                            .font(.ui(19, .semibold))
                            .foregroundStyle(Palette.text)
                            .accessibilityAddTraits(.isHeader)
                            .textSelection(.enabled)
                        if !question.options.isEmpty {
                            options(for: question)
                                .responseEnabled(!status.submitting)
                        }
                        if let preview = draft.preview(for: question) {
                            previewBlock(label: preview.label, text: preview.text)
                        }
                        answerField(for: question)
                            .responseEnabled(!status.submitting)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(18)
                }
                .id(question.id)
                // Typing can shrink the sheet twice, as the keyboard and then
                // a retry message take space. Keep the whole answer in view.
                .defaultScrollAnchor(editing ? .bottom : nil, for: .sizeChanges)
                .scrollDismissesKeyboard(.interactively)
                footer(status: status, question: question)
            }
            .onAppear { editing = !request.needsReview }
            .onChange(of: workspace.thread(threadID)?.pending?.id) { _, id in
                if id != request.id { dismiss() }
            }
        }
    }

    private func options(for question: RequestQuestion) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if question.multiSelect {
                Text("Select one or more options.")
                    .font(.ui(14))
                    .foregroundStyle(Palette.muted)
            }
            ForEach(question.options.indices, id: \.self) { index in
                let selected = draft.picked[question.id, default: []].contains(index)
                let label = question.options[index]
                let details = question.optionDetails
                let description = details.indices.contains(index) ? details[index].description : nil
                Button {
                    editing = false
                    draft.select(index, for: question)
                } label: {
                    HStack(alignment: .top, spacing: 12) {
                        Image(systemName: question.multiSelect
                            ? (selected ? "checkmark.square.fill" : "square")
                            : (selected ? "checkmark.circle.fill" : "circle"))
                            .font(.system(size: 19, weight: .medium))
                            .foregroundStyle(selected ? Palette.accent : Palette.muted)
                        VStack(alignment: .leading, spacing: 4) {
                            Text(verbatim: label).font(.ui(16, .semibold)).foregroundStyle(Palette.text)
                            if let description, !description.isEmpty {
                                Text(verbatim: description).font(.ui(14)).foregroundStyle(Palette.muted)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .multilineTextAlignment(.leading)
                    }
                    .padding(14)
                    .background(selected ? Palette.requestFill : Palette.input, in: RoundedRectangle(cornerRadius: 14))
                    .overlay(RoundedRectangle(cornerRadius: 14).strokeBorder(selected ? Palette.accent : Palette.edge))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(label)
                .accessibilityValue(description ?? "")
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
    }

    private func previewBlock(label: String, text: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Preview · \(label)")
                .font(.ui(14, .semibold))
                .foregroundStyle(Palette.muted)
                .accessibilityAddTraits(.isHeader)
            Text(verbatim: text)
                .font(.uiMono(13))
                .foregroundStyle(Palette.text)
                .lineSpacing(3)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(14)
                .background(Palette.codeBlock, in: RoundedRectangle(cornerRadius: 12))
        }
    }

    private func answerField(for question: RequestQuestion) -> some View {
        let text = Binding(get: { draft.text(for: question) }, set: { draft.typed[question.id] = $0 })
        let picks = draft.picked[question.id, default: []]
        return VStack(alignment: .leading, spacing: 8) {
            Group {
                if !picks.isEmpty, draft.writtenAnswer(for: question) != nil {
                    Text(picks.count == 1 ? "Your text replaces the selected option." : "Your text replaces the selected options.")
                        .accessibilityIdentifier("request-override")
                } else {
                    Text("Your answer")
                }
            }
            .font(.ui(14, .semibold))
            .foregroundStyle(Palette.muted)
            HStack(alignment: .top, spacing: 0) {
                TextField(
                    "Your answer", text: text,
                    prompt: Text(question.options.isEmpty ? "Type your answer…" : "Or type your answer…").foregroundStyle(Palette.faint),
                    axis: question.multiline ? .vertical : .horizontal
                )
                .lineLimit(question.multiline ? 3...8 : 1...1)
                .font(.ui(16))
                .foregroundStyle(Palette.text)
                .focused($editing)
                .accessibilityIdentifier("request-answer")
                .padding(12)
                if !text.wrappedValue.isEmpty {
                    Button { text.wrappedValue = "" } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(Palette.muted)
                            .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Clear answer")
                }
            }
            .background(Palette.input, in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(editing ? Palette.accent : Palette.edge))
            if question.multiline, question.options.isEmpty {
                Text("An empty answer is allowed.").font(.ui(13)).foregroundStyle(Palette.muted)
            }
        }
    }

    private func footer(status: RequestStatus, question: RequestQuestion) -> some View {
        let last = page == questions.count - 1
        let canSubmit = status.canRespond && questions.allSatisfy { !draft.labels(for: $0).isEmpty }
        let canAdvance = !status.submitting && (!status.online || !draft.labels(for: question).isEmpty)
        return VStack(alignment: .leading, spacing: 10) {
            status
            if last, status.canRespond, let missing = questions.firstIndex(where: { draft.labels(for: $0).isEmpty }), missing < page {
                Text("Answer question \(missing + 1) before submitting.").font(.ui(13)).foregroundStyle(Palette.muted)
            }
            HStack(spacing: 12) {
                if page > 0 {
                    Button("Back") {
                        editing = false
                        page -= 1
                    }
                    .buttonStyle(CapsuleButtonStyle(height: 46, expand: true, multiline: true))
                    .accessibilityIdentifier("request-back")
                    .responseEnabled(!status.submitting)
                }
                Button(last ? "Submit" : "Next") {
                    editing = false
                    if last {
                        let answers = questions.map { RequestAnswer(questionID: $0.id, labels: draft.labels(for: $0)) }
                        workspace.respond(to: threadID, .answers(answers), requestID: request.id)
                    } else {
                        page += 1
                    }
                }
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46, expand: true, multiline: true))
                .responseEnabled(last ? canSubmit : canAdvance)
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 12)
        .overlay(alignment: .top) { Rectangle().fill(Palette.hairline).frame(height: 1) }
    }
}
