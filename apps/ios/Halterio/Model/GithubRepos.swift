import Foundation

// The signed-in account's GitHub repositories in the new-session project
// picker on a Cloud computer (the web's new-session/logic.ts, PR #216): a
// repository no project covers yet is a choice of its own, and the session
// clones it on the Cloud computer.

/// One repository the account's GitHub connection reaches.
struct GithubRepo: Sendable, Hashable, Identifiable, Decodable {
    var fullName: String
    var defaultBranch: String
    var isPrivate: Bool
    /// Unix ms of the last push.
    var pushedAt: Int64

    var id: String { fullName }

    enum CodingKeys: String, CodingKey { case fullName, defaultBranch, isPrivate = "private", pushedAt }

    init(fullName: String, defaultBranch: String = "main", isPrivate: Bool = false, pushedAt: Int64 = 0) {
        self.fullName = fullName
        self.defaultBranch = defaultBranch
        self.isPrivate = isPrivate
        self.pushedAt = pushedAt
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        fullName = try c.decode(String.self, forKey: .fullName)
        defaultBranch = (try? c.decodeIfPresent(String.self, forKey: .defaultBranch)) ?? "main"
        isPrivate = (try? c.decodeIfPresent(Bool.self, forKey: .isPrivate)) ?? false
        pushedAt = (try? c.decodeIfPresent(Int64.self, forKey: .pushedAt)) ?? 0
    }
}

/// What the account's GitHub connection answered.
enum GithubRepoListing: Sendable, Hashable {
    case ok([GithubRepo])
    /// No GitHub connection (or one to reconnect): the sentence to show.
    case notConnected(String)

    /// mobile-link's `Account.githubRepos` reply.
    static func decode(_ json: String) throws -> GithubRepoListing {
        struct Wire: Decodable {
            var status: String
            var repos: [GithubRepo]?
            var message: String?
        }
        let wire = try JSONDecoder().decode(Wire.self, from: Data(json.utf8))
        if wire.status == "notConnected" {
            return .notConnected(wire.message ?? "GitHub isn’t connected for Cloud.")
        }
        return .ok(wire.repos ?? [])
    }
}

/// The picker's GitHub section, as last asked.
enum GithubReposState: Sendable, Hashable {
    case idle, loading
    case loaded(GithubRepoListing)
    case failed(String)
}

/// The project picker's GitHub rows and choices.
enum GithubChoice {
    /// The picker tag for a repository that is no project yet.
    static let prefix = "github:"

    static func tag(_ fullName: String) -> String { prefix + fullName }

    /// The repository a picker tag stands for, or nil for a project (or none).
    static func repo(_ tag: String?) -> String? {
        guard let tag, tag.hasPrefix(prefix) else { return nil }
        let repo = String(tag.dropFirst(prefix.count))
        return repo.isEmpty ? nil : repo
    }

    /// The project that already covers `fullName` (case-insensitive), if any.
    static func project(for fullName: String, in projects: [Project]) -> Project? {
        let want = fullName.lowercased()
        return projects.first { $0.githubRepo?.lowercased() == want }
    }

    /// The GitHub section: repositories no project covers yet, newest push
    /// first, matching `query`.
    static func rows(_ repos: [GithubRepo], projects: [Project], query: String = "") -> [GithubRepo] {
        let covered = Set(projects.compactMap { $0.githubRepo?.lowercased() })
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        return repos
            .filter { !covered.contains($0.fullName.lowercased()) && (q.isEmpty || $0.fullName.lowercased().contains(q)) }
            .sorted { $0.pushedAt != $1.pushedAt ? $0.pushedAt > $1.pushedAt : $0.fullName < $1.fullName }
    }
}

extension Workspace {
    /// Ask for the account's GitHub repositories, unless they are known or
    /// on their way (`force`: again anyway).
    func loadGithubRepos(force: Bool = false) async {
        guard let backend, signedIn else { return }
        switch githubRepos {
        case .loading: return
        case .loaded where !force: return
        default: break
        }
        githubRepos = .loading
        do {
            githubRepos = .loaded(try await backend.githubRepos(in: self))
        } catch {
            githubRepos = .failed(error.localizedDescription)
        }
    }

    /// A new session on a GitHub repository no project covers: cloned on the
    /// Cloud computer, then run in a fresh worktree of it. `hostID` is the
    /// Cloud computer itself, or a computer that places it there (`computerID`:
    /// which one, nil for the default).
    @discardableResult
    func createRepoThread(
        hostID: String,
        repo: GithubRepo,
        computerID: String?,
        model: ModelChoice,
        access: AccessMode,
        prompt: String,
        attachments: [ComposerAttachment] = []
    ) -> String {
        guard let backend else { return "" }
        return backend.createRepoThread(
            hostID: hostID, repo: repo, computerID: computerID,
            model: model, access: access, prompt: prompt, attachments: attachments, in: self
        )
    }
}
