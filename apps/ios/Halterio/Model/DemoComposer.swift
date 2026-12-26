import Foundation
import UIKit

/// The demo's side of the composer: a realistic model catalog, "uploads"
/// kept in memory, and a "/" list, so captures show the picker, attachments
/// and commands.
enum DemoComposer {
    static let opus = ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high", harnessID: "claude-code", modelID: "claude-opus-5-5")
    static let codex = ModelChoice(harness: .codex, model: "GPT-5.5", reasoning: "medium", harnessID: "codex", modelID: "gpt-5.5")
    static let haiku = ModelChoice(harness: .claudeCode, model: "Haiku 5.5", reasoning: "medium", harnessID: "claude-code", modelID: "claude-haiku-5-5")

    private static func toggle(_ id: String, _ label: String) -> ModelOption {
        ModelOption(id: id, label: label, choices: [.init(id: "off", label: "Off"), .init(id: "on", label: "On")], defaultChoice: "off")
    }

    private static let contextWindow = ModelOption(
        id: "contextWindow", label: "Context window",
        choices: [.init(id: "200k", label: "200K"), .init(id: "1m", label: "1M")], defaultChoice: "200k"
    )
    private static let serviceTier = ModelOption(
        id: "serviceTier", label: "Service tier",
        choices: [.init(id: "default", label: "Standard"), .init(id: "fast", label: "Fast")], defaultChoice: "default"
    )

    /// Every demo computer offers this (`ListHarnesses` + `ListModels`).
    static let catalog: HostCatalog = {
        let claudeLadder = ["low", "medium", "high", "xhigh", "max", "ultrathink"]
        let codexLadder = ["minimal", "low", "medium", "high", "xhigh"]
        return HostCatalog(
            status: .loaded,
            agents: [
                AgentDescriptor(id: "claude-code", name: "Claude Code", reasoningLevels: claudeLadder, enforcesSandbox: true),
                AgentDescriptor(id: "codex", name: "Codex", reasoningLevels: codexLadder, enforcesSandbox: true),
                AgentDescriptor(id: "grok", name: "Grok CLI", reasoningLevels: ["low", "high"]),
                AgentDescriptor(id: "opencode", name: "OpenCode"),
                AgentDescriptor(id: "pi", name: "Pi"),
                AgentDescriptor(id: "cursor", name: "Cursor", installed: false),
            ],
            models: [
                "claude-code": [
                    CatalogModel(
                        id: "claude-opus-5-5", label: "Opus 5.5", description: "Most capable for complex work",
                        reasoningLevels: claudeLadder,
                        options: [toggle("fastMode", "Fast mode"), toggle("ultracode", "Ultracode"), contextWindow]
                    ),
                    CatalogModel(
                        id: "claude-fable-5-2", label: "Fable 5.2", description: "Long-horizon agentic work",
                        reasoningLevels: claudeLadder, options: [toggle("ultracode", "Ultracode"), contextWindow]
                    ),
                    CatalogModel(
                        id: "claude-sonnet-5-5", label: "Sonnet 5.5", description: "Fast and capable for everyday tasks",
                        reasoningLevels: ["low", "medium", "high", "xhigh", "max"], options: [contextWindow]
                    ),
                    CatalogModel(id: "claude-haiku-5-5", label: "Haiku 5.5", description: "Quickest for simple tasks", reasoningLevels: ["low", "medium", "high"]),
                ],
                "codex": [
                    CatalogModel(id: "gpt-5.5", label: "GPT-5.5", description: "Frontier coding model", reasoningLevels: codexLadder, options: [serviceTier]),
                    CatalogModel(id: "gpt-5.5-mini", label: "GPT-5.5 mini", description: "Smaller and quicker", reasoningLevels: ["low", "medium", "high"]),
                ],
                "grok": [CatalogModel(id: "grok-4.7-fast", label: "Grok 4.7 Fast")],
                "opencode": [
                    CatalogModel(id: "anthropic/claude-sonnet-5-5", label: "Sonnet 5.5", description: "Anthropic"),
                    CatalogModel(id: "openrouter/claude-sonnet-5-5", label: "Sonnet 5.5", description: "OpenRouter"),
                ],
                "pi": [CatalogModel(id: "default", label: "Default")],
            ]
        )
    }()

    static let slashRows: [SlashRow] = SlashCommands.rows(
        commands: [
            WireSlashCommand(name: "compact", description: "Summarize the conversation so far to free up context"),
            WireSlashCommand(name: "review", description: "Review the changes on this branch", inputHint: "pr number or branch"),
            WireSlashCommand(name: "init", description: "Write an AGENTS.md for this project"),
            WireSlashCommand(name: "clear", description: "Start over with an empty context"),
            WireSlashCommand(name: "cost", description: "Show what this session has used"),
        ],
        skills: [WireSkill(name: "release-notes", description: "Draft release notes from merged pull requests", command: "release-notes")]
    )

    /// The demo's upload: each file "lands" in the computer's uploads folder.
    static func paths(_ attachments: [ComposerAttachment]) -> [String] {
        attachments.map { "/Users/maya/Library/Application Support/Halterio/uploads/\($0.id.uuidString.prefix(8).lowercased())/\($0.name)" }
    }

    /// The first message of a new demo session, with its files.
    @MainActor
    static func stage(_ prompt: String, attachments: [ComposerAttachment], in workspace: Workspace) -> String {
        guard !attachments.isEmpty else { return prompt }
        let paths = paths(attachments)
        for (path, attachment) in zip(paths, attachments) { workspace.attachmentData[path] = attachment.data }
        return Attachments.withAttachments(prompt, paths: paths)
    }

    /// A screenshot-like picture for the demo's attached images.
    static func sampleImage(size: CGSize = CGSize(width: 390, height: 640), accent: UIColor = UIColor(red: 1, green: 0.62, blue: 0.14, alpha: 1)) -> Data {
        let renderer = UIGraphicsImageRenderer(size: size)
        return renderer.pngData { context in
            UIColor(red: 0.16, green: 0.17, blue: 0.21, alpha: 1).setFill()
            context.fill(CGRect(origin: .zero, size: size))
            UIColor(white: 1, alpha: 0.08).setFill()
            for row in 0 ..< 7 {
                let y = 90 + CGFloat(row) * 74
                UIBezierPath(roundedRect: CGRect(x: 20, y: y, width: size.width - 40, height: 58), cornerRadius: 14).fill()
            }
            accent.setFill()
            UIBezierPath(roundedRect: CGRect(x: 20, y: 30, width: 150, height: 28), cornerRadius: 8).fill()
            UIColor(red: 0.99, green: 0.53, blue: 0.53, alpha: 1).setFill()
            UIBezierPath(roundedRect: CGRect(x: 20, y: 90 + 2 * 74, width: size.width - 40, height: 58), cornerRadius: 14).fill()
        }
    }

    /// The attachments shown by the `attachments` capture: a photo and a log.
    static var sampleAttachments: [ComposerAttachment] {
        [
            ComposerAttachment(name: "image-1.png", data: sampleImage(), isImage: true),
            ComposerAttachment(name: "crash-2026-11-26.log", data: Data(repeating: 0x41, count: 182_000), isImage: false),
        ]
    }
}

extension DemoBackend {
    /// "Upload" (a moment per file), then send or queue the message with
    /// the files' paths, as a computer would.
    func sent(_ text: String, attachments: [ComposerAttachment], threadID: String, queue: Bool, in workspace: Workspace) async throws -> [String] {
        for index in attachments.indices {
            try await pause(0.35)
            workspace.uploads[threadID] = Double(index + 1) / Double(attachments.count)
        }
        let paths = DemoComposer.paths(attachments)
        for (path, attachment) in zip(paths, attachments) { workspace.attachmentData[path] = attachment.data }
        workspace.send(Attachments.withAttachments(text, paths: paths), to: threadID)
        return paths
    }

    func readAttachment(path: String, threadID: String, in workspace: Workspace) async throws -> Data {
        try await pause(0.2)
        return workspace.attachmentData[path] ?? DemoComposer.sampleImage()
    }

    func slashCommands(hostID: String, harness: String, threadID: String?, spaceID: String?, in workspace: Workspace) async throws -> [SlashRow] {
        try await pause(0.15)
        return DemoComposer.slashRows
    }
}
