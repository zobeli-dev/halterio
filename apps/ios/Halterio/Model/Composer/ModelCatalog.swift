import Foundation

/// One agent a computer offers (`ListHarnesses`): its rail mark in the model
/// picker, and the effort ladder its models fall back to.
struct AgentDescriptor: Sendable, Hashable, Identifiable {
    var id: String
    var name: String
    var reasoningLevels: [String] = []
    var enabled = true
    var installed = true
    /// Holds Read only at the agent level (`enforcesSandbox`): Claude Code
    /// and Codex. The engine refuses Read only on any other agent.
    var enforcesSandbox = false

    var harness: Harness { LiveMapping.harness(id) }
}

/// A model's extra setting (`ModelOption`): fast mode, ultracode, context
/// window, a Codex service tier…
struct ModelOption: Sendable, Hashable, Identifiable, Decodable {
    struct Choice: Sendable, Hashable, Identifiable, Decodable {
        var id: String
        var label: String
    }

    var id: String
    var label: String
    var choices: [Choice]
    var defaultChoice: String
}

/// One entry of an agent's model list (`ListModels`).
struct CatalogModel: Sendable, Hashable, Identifiable {
    var id: String
    var label: String
    var description: String? = nil
    var reasoningLevels: [String] = []
    var options: [ModelOption] = []
}

/// What one computer offers: its agents and each agent's models, by the
/// agent's wire id.
struct HostCatalog: Sendable, Hashable {
    enum Status: Sendable, Hashable {
        case loading
        case loaded
        case failed(String)
    }

    var status = Status.loading
    var agents: [AgentDescriptor] = []
    var models: [String: [CatalogModel]] = [:]

    func agent(_ id: String) -> AgentDescriptor? { agents.first { $0.id == id } }
    func models(for harness: String) -> [CatalogModel]? { models[harness] }

    /// Another computer's agents and models (a WSL distro or Cloud computer
    /// the host relays) join this one's: agents and models it doesn't have yet.
    mutating func merge(_ other: HostCatalog) {
        for agent in other.agents where self.agent(agent.id) == nil { agents.append(agent) }
        for (harness, list) in other.models {
            var mine = models[harness] ?? []
            for model in list where !mine.contains(where: { $0.id == model.id }) { mine.append(model) }
            models[harness] = mine
        }
    }
}
