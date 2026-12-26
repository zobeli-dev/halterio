import Foundation

// The signed-in account's GitHub repositories for a Cloud session's project
// picker, and sessions on one no project covers (the web's PR #216). The list
// comes from Halterio itself (`Account.githubRepos`: the edge's
// `/vault/{org}/github/repos`); paired computers don't answer it to phones.

extension LiveBackend {
    func githubRepos(in workspace: Workspace) async throws -> GithubRepoListing {
        guard let account else { throw LiveError("Sign in to Halterio to open your GitHub repositories.") }
        do {
            return try GithubRepoListing.decode(try await account.githubRepos(query: nil))
        } catch let error as LinkError {
            throw LiveError(HostConnection.describe(error))
        }
    }

    // swiftlint:disable:next function_parameter_count
    func createRepoThread(
        hostID: String, repo: GithubRepo, computerID: String?,
        model: ModelChoice, access: AccessMode, prompt: String, attachments: [ComposerAttachment], in workspace: Workspace
    ) -> String {
        guard let connection = connection(hostID) else { return "" }
        let id = UUID().uuidString.lowercased()
        let name = repo.fullName.split(separator: "/").last.map(String.init) ?? repo.fullName
        let project = Project(id: GithubChoice.tag(repo.fullName), name: name, branches: [repo.defaultBranch], githubRepo: repo.fullName)
        // The Cloud computer itself: the phone clones it there.
        if workspace.host(hostID)?.isCloudComputer == true {
            connection.placeholders[id] = ThreadSummary(
                id: id, hostID: hostID, project: project, title: Workspace.title(for: prompt),
                branch: nil, additions: 0, deletions: 0, model: model, access: access,
                indicator: .working, activity: "Cloning \(repo.fullName)…", updatedAt: .now
            )
            scheduleRebuild()
            Task {
                await connection.createFromGithub(
                    id: id, repo: repo, model: model, access: access, prompt: prompt, attachments: attachments
                )
            }
            return id
        }
        // A computer that places it on a Cloud computer: it clones it there.
        let computer = connection.cloud.computers.first { $0.deviceID == computerID }
            ?? workspace.defaultCloudComputer(hostID: hostID, project: nil)
        connection.placeholders[id] = ThreadSummary(
            id: id, hostID: hostID, project: project, title: Workspace.title(for: prompt),
            branch: nil, additions: 0, deletions: 0, model: model, access: access,
            indicator: .working,
            activity: computer.map { $0.status.running ? "Cloning \(repo.fullName)…" : cloudWakingText(computer: $0.name) }
                ?? "Cloning \(repo.fullName)…",
            updatedAt: .now, computerID: computer?.deviceID, computerName: computer?.name,
            onCloudComputer: true
        )
        scheduleRebuild()
        Task {
            await connection.createCloud(
                id: id, spaceID: nil, branch: repo.defaultBranch, computerID: computerID,
                model: model, access: access, prompt: prompt, githubRepo: repo.fullName, attachments: attachments
            )
        }
        return id
    }
}
