import Foundation

/// A host's question, including what the person must be able to read before
/// answering. Detail entries have the same indices as the option labels.
struct RequestQuestion: Identifiable, Hashable, Sendable {
    let id: String
    let prompt: String
    let options: [String]
    var optionDetails: [RequestOptionDetail] = []
    var multiSelect = false
    var multiline = false
    var prefill: String? = nil

    var needsReview: Bool {
        options.isEmpty || multiSelect || multiline || prefill != nil
            || optionDetails.contains { $0.description != nil || $0.preview != nil }
    }
}

struct RequestOptionDetail: Decodable, Hashable, Sendable {
    var description: String?
    var preview: String?
}

struct RequestAnswer: Hashable, Sendable {
    let questionID: String
    let labels: [String]
}

/// Compact approval buttons are a shortcut for specific options. Never
/// substitute a wider scope or discard an extra choice the host provided.
enum ApprovalOption: Hashable {
    case deny, allow, session

    init?(_ label: String) {
        switch label.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "deny", "deny once", "reject", "reject once", "no": self = .deny
        case "allow", "allow once", "approve", "approve once", "yes": self = .allow
        case "allow for session", "allow for this session", "allow for thread", "allow for this thread",
             "approve for session", "approve for this session", "approve for thread", "approve for this thread":
            self = .session
        default: return nil
        }
    }

    static func canSummarize(_ options: [String], header: String) -> Bool {
        let kinds = Set(options.compactMap(Self.init))
        guard kinds.count == options.count, kinds.contains(.allow), kinds.contains(.deny) else { return false }
        let binary = options.contains { ["yes", "no"].contains($0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()) }
        // Codex uses Yes / No for permissions. A poll or plan can use the same words.
        return !binary || ["approve command", "approve file change", "approve permissions", "permission", "approval"]
            .contains(header.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
    }

    static func label(for decision: Workspace.Decision, options: [String]) -> String? {
        let choice: Self
        switch decision {
        case .allow: choice = .allow
        case .allowForThread: choice = .session
        case .deny: choice = .deny
        default: return nil
        }
        let matches = options.filter { Self($0) == choice }
        return matches.count == 1 ? matches.first : nil
    }
}

extension PendingRequest {
    var displayPrompt: String {
        switch kind {
        case let .permission(command): questionID == nil ? "Run \(command)?" : command
        case let .question(prompt, _): prompt
        }
    }

    var allowsSession: Bool {
        guard case .permission = kind else { return false }
        return (questionID == nil && options.isEmpty) || options.contains { ApprovalOption($0) == .session }
    }

    var needsReview: Bool {
        questions.count > 1 || questions.contains(where: \.needsReview)
    }

    /// Check the answer against the same questions when the action is tapped
    /// and again against the host's current request immediately before sending.
    func answers(for decision: Workspace.Decision) -> [RequestAnswer]? {
        switch (kind, decision) {
        case let (.question, .answers(answers)):
            guard answers.map(\.questionID) == questions.map(\.id), !answers.isEmpty else { return nil }
            for (question, answer) in zip(questions, answers) {
                guard !answer.labels.isEmpty else { return nil }
                if answer.labels.count > 1 {
                    guard question.multiSelect, answer.labels.allSatisfy(question.options.contains) else { return nil }
                }
                if !question.multiline && answer.labels.contains(where: { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) {
                    return nil
                }
            }
            return answers
        case let (.question, .answer(label)):
            guard !needsReview, let question = questions.first, question.options.contains(label) else { return nil }
            return [RequestAnswer(questionID: question.id, labels: [label])]
        case (.permission, .allow), (.permission, .allowForThread), (.permission, .deny):
            // The scripted demo has no wire IDs or label list.
            if questionID == nil && options.isEmpty { return [] }
            guard let questionID, let label = ApprovalOption.label(for: decision, options: options) else { return nil }
            return [RequestAnswer(questionID: questionID, labels: [label])]
        default: return nil
        }
    }
}
