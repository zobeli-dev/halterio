import Foundation
import Testing
@testable import Halterio

/// The account's GitHub repositories in a Cloud session's project picker
/// (apps/web/src/ui/new-session/logic.test.ts, "GitHub repositories").
@MainActor
struct GithubReposTests {
    private let repos = [
        GithubRepo(fullName: "fennel/old", pushedAt: 1),
        GithubRepo(fullName: "fennel/kestrel", pushedAt: 50),
        GithubRepo(fullName: "fennel/heron", pushedAt: 30),
        GithubRepo(fullName: "fennel/docs", pushedAt: 30),
    ]
    private let kestrel = Project(id: "k", name: "kestrel", branches: ["main"], githubRepo: "Fennel/Kestrel")

    @Test func theSectionListsRepositoriesNoProjectCoversNewestPushFirst() {
        #expect(GithubChoice.rows(repos, projects: [kestrel]).map(\.fullName) == ["fennel/docs", "fennel/heron", "fennel/old"])
        #expect(GithubChoice.rows(repos, projects: [kestrel], query: " HER ").map(\.fullName) == ["fennel/heron"])
        #expect(GithubChoice.rows(repos, projects: []).first?.fullName == "fennel/kestrel")
    }

    @Test func aRepositoryChoiceRoundTripsAndFindsItsProject() {
        #expect(GithubChoice.tag("fennel/heron") == "github:fennel/heron")
        #expect(GithubChoice.repo("github:fennel/heron") == "fennel/heron")
        #expect(GithubChoice.repo("kestrel") == nil)
        #expect(GithubChoice.repo(nil) == nil)
        #expect(GithubChoice.repo("github:") == nil)
        #expect(GithubChoice.project(for: "fennel/kestrel", in: [kestrel])?.id == "k")
        #expect(GithubChoice.project(for: "fennel/heron", in: [kestrel]) == nil)
    }

    @Test func mobileLinksReplyDecodes() throws {
        let ok = try GithubRepoListing.decode(#"{"status":"ok","repos":[{"fullName":"a/b","private":true,"pushedAt":5,"cloneUrl":"x"},{"fullName":"a/c"}]}"#)
        #expect(ok == .ok([
            GithubRepo(fullName: "a/b", defaultBranch: "main", isPrivate: true, pushedAt: 5),
            GithubRepo(fullName: "a/c"),
        ]))
        let none = try GithubRepoListing.decode(#"{"status":"notConnected","message":"Connect GitHub."}"#)
        #expect(none == .notConnected("Connect GitHub."))
    }

    @Test func signedInTheDemoListsRepositoriesAndClonesOneOnTheCloudComputer() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        await workspace.loadGithubRepos()
        guard case let .loaded(.ok(listed)) = workspace.githubRepos else {
            Issue.record("no repositories: \(workspace.githubRepos)")
            return
        }
        // `billing` is a project on the Cloud computer already.
        let cloud = try #require(workspace.host("cloud-1"))
        #expect(GithubChoice.rows(listed, projects: cloud.projects).map(\.fullName) == ["acme/mobile-shell", "acme/infra"])

        let repo = try #require(listed.first { $0.fullName == "acme/infra" })
        let id = workspace.createRepoThread(
            hostID: "cloud-1", repo: repo, computerID: nil,
            model: ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high"), access: .acceptEdits,
            prompt: "Bump the base image"
        )
        let thread = try #require(workspace.thread(id))
        #expect(thread.hostID == "cloud-1")
        #expect(thread.project.githubRepo == "acme/infra")
        #expect(thread.project.name == "infra")
        #expect(thread.activity == "Cloning acme/infra…")
    }

    @Test func throughStudioARepositoryRunsOnACloudComputer() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true, reachesCloud: false)
        let repo = DemoData.githubRepos[1]
        let id = workspace.createRepoThread(
            hostID: "studio", repo: repo, computerID: nil,
            model: ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high"), access: .acceptEdits,
            prompt: "Fix the splash screen"
        )
        let thread = try #require(workspace.thread(id))
        #expect(thread.onCloudComputer)
        #expect(thread.project.githubRepo == repo.fullName)
    }

    @Test func signingOutForgetsTheRepositories() async {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        await workspace.loadGithubRepos()
        #expect(workspace.githubRepos != .idle)
        workspace.accountCloud = nil
        #expect(workspace.githubRepos == .idle)
        // Signed out, nothing is asked.
        await workspace.loadGithubRepos()
        #expect(workspace.githubRepos == .idle)
    }
}
