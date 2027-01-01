import Foundation
import Testing
@testable import Halterio

/// Adding a project from the phone against a real engine over Direct Link:
/// browse the computer's folders, make a repository a project (once), and
/// clone another (sessions in a project are LiveHostTests'). Runs only with
/// an offer and a folder prepared on the host
/// (`HALTERIO_LIVE_TEST=LiveProjectTests scripts/ios/live-smoke.sh`, which
/// makes the folder and pairs with the `workspace` scope).
@MainActor
@Suite(.enabled(if: !(ProcessInfo.processInfo.environment["HALTERIO_TEST_PROJECTS"] ?? "").isEmpty
        && ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"] != nil))
struct LiveProjectTests {
    @Test(.timeLimit(.minutes(3)))
    func browsesAddsAFolderOnceAndClones() async throws {
        let offer = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_OFFER"])
        // On the host: `repo-a` (a repository), `plain` (a folder),
        // `.hidden`, and `origin.git` to clone.
        let root = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_PROJECTS"])
        let directory = FileManager.default.temporaryDirectory.appending(path: "live-projects-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let (workspace, live) = LiveBackend.makeWorkspace(in: directory)
        let paired = try await live.pair(offer: offer)
        try await waitUntil("connected with access reported by the computer") {
            workspace.host(paired.id)?.link.isOnline == true && workspace.host(paired.id)?.accessSource == .reported
        }
        let host = try #require(workspace.host(paired.id))
        let granted = host.scopes.contains(.workspace)
        #expect(granted == paired.scopes.contains("workspace"))
        let place = try #require(ProjectPlace.places(host).first)

        // A phone without `workspace` is refused in words it can act on.
        if !granted {
            #expect(workspace.addProjectBlocker(host) != nil)
            await #expect(throws: ProjectError.notAllowed(host.name)) { try await workspace.folders(place, path: nil) }
            #expect(workspace.projectAccess[host.id] == false)
            live.forget(host.id)
            return
        }
        #expect(workspace.addProjectBlocker(host) == nil)

        // 1. Home, the drives, and the prepared folder.
        let home = try await workspace.folders(place, path: nil)
        #expect(!home.path.isEmpty)
        #expect(workspace.projectAccess[host.id] == true)
        _ = await workspace.drives(place)
        let listing = try await workspace.folders(place, path: root)
        #expect(RemotePath.same(listing.path, root))
        let names = listing.folders().map(\.name)
        #expect(names.contains("repo-a") && names.contains("plain"))
        #expect(!names.contains(".hidden"))
        #expect(listing.folders().first { $0.name == "repo-a" }?.isRepo == true)
        #expect(listing.folders().first { $0.name == "plain" }?.isRepo == false)
        await #expect(throws: (any Error).self) { try await workspace.folders(place, path: RemotePath.join(root, "missing")) }

        // 2. The repository becomes a project, listed under its name.
        let path = RemotePath.join(root, "repo-a")
        let id = try await workspace.addProject(place, path: path, isRepo: true)
        let project = try #require(workspace.host(host.id)?.projects.first { $0.id == id })
        #expect(project.name == "repo-a")
        #expect(project.path.map { RemotePath.same($0, path) } == true)
        // 3. Once: the same folder again is the same project.
        #expect(try await workspace.addProject(place, path: path, isRepo: true) == id)
        #expect(workspace.host(host.id)?.projects.filter { $0.path.map { RemotePath.same($0, path) } == true }.count == 1)

        // 4. Use the same address parser as the phone. The host serves
        // origin.git on loopback for the duration of this test.
        let clones = RemotePath.join(root, "plain")
        let origin = try #require(ProcessInfo.processInfo.environment["HALTERIO_TEST_ORIGIN"])
        let source = try #require(CloneSource.parse(origin))
        let cloned = try await workspace.cloneProject(place, source: source, parent: clones)
        let clone = try #require(workspace.host(host.id)?.projects.first { $0.id == cloned })
        #expect(clone.path.map { RemotePath.same($0, RemotePath.join(clones, "origin")) } == true)

        live.forget(host.id)
    }

    private func waitUntil(_ what: String, timeout: Duration = .seconds(60), _ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now > deadline {
                Issue.record("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(100))
        }
    }
}
