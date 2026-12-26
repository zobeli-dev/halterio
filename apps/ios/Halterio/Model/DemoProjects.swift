import Foundation

// The demo's folders and its add-project calls: a small scripted tree per
// kind of computer, so the project screens can be shown and tested without
// one.

extension DemoData {
    /// Home on a demo computer: Windows computers answer in their own
    /// notation, a WSL distro and everything else in POSIX.
    static func home(_ host: Host?, computerID: String?) -> String {
        if computerID != nil { return "/home/dani" }
        return host?.platform == "Windows" ? "C:\\Users\\dani" : host?.kind == .cloud ? "/home/halterio" : "/Users/dani"
    }

    /// `path`'s folders in the demo tree: `code` holds repositories, the
    /// rest are plain.
    static func folders(_ path: String, home: String) -> [FolderListing.Entry] {
        let code = ["web-app", "halterio", "docs-site", "playground", "design-tokens", "api"]
        if RemotePath.same(path, home) {
            return ["code", "Desktop", "Documents", "Downloads", "Pictures"].map { FolderListing.Entry(name: $0) }
        }
        if RemotePath.same(path, RemotePath.join(home, "code")) {
            return code.map { FolderListing.Entry(name: $0, isRepo: true) } + [FolderListing.Entry(name: "scratch")]
        }
        if let parent = RemotePath.parent(path), RemotePath.same(parent, RemotePath.join(home, "code")) {
            return ["docs", "scripts", "src"].map { FolderListing.Entry(name: $0) }
        }
        if RemotePath.parent(path) == nil {
            // A root: the way down to home.
            let first = home.split(whereSeparator: { $0 == "/" || $0 == "\\" }).dropFirst(RemotePath.isWindows(home) ? 1 : 0).first
            return first.map { [FolderListing.Entry(name: String($0))] } ?? []
        }
        if let parent = RemotePath.parent(home), RemotePath.same(path, parent) {
            return [FolderListing.Entry(name: RemotePath.name(home))]
        }
        return []
    }

    static func drives(_ host: Host?, computerID: String?) -> [RemoteDrive] {
        guard computerID == nil, host?.platform == "Windows" else {
            return [RemoteDrive(name: "System", path: "/")]
        }
        return [RemoteDrive(name: "Windows (C:)", path: "C:\\"), RemoteDrive(name: "Data (D:)", path: "D:\\")]
    }
}

extension DemoBackend {
    /// What a computer answers a phone it gave no `workspace` scope.
    private func allowed(_ method: String, hostID: String, in workspace: Workspace) throws {
        guard workspace.host(hostID)?.scopes.contains(.workspace) == false else { return }
        throw LiveError("forbidden: \(method) needs the workspace scope")
    }

    func folders(hostID: String, computerID: String?, path: String?, in workspace: Workspace) async throws -> FolderListing {
        try? await pause(0.35)
        try allowed("ListFolders", hostID: hostID, in: workspace)
        let home = DemoData.home(workspace.host(hostID), computerID: computerID)
        let target = path.map(RemotePath.trimmed) ?? home
        return FolderListing(path: target, entries: DemoData.folders(target, home: home))
    }

    func drives(hostID: String, computerID: String?, in workspace: Workspace) async throws -> [RemoteDrive] {
        DemoData.drives(workspace.host(hostID), computerID: computerID)
    }

    func addProject(hostID: String, computerID: String?, path: String, isRepo: Bool, in workspace: Workspace) async throws -> String {
        try? await pause(0.4)
        try allowed("Mutate", hostID: hostID, in: workspace)
        guard let index = workspace.hosts.firstIndex(where: { $0.id == hostID }) else {
            throw ProjectError.unreachable("the computer")
        }
        let host = workspace.hosts[index]
        let id = "added-" + RemotePath.name(path).lowercased() + (computerID.map { "-\($0)" } ?? "")
        if !host.projects.contains(where: { $0.id == id }) {
            workspace.hosts[index].projects.append(Project(
                id: id, name: RemotePath.name(path), branches: ["main"],
                computerID: computerID, computerName: host.distros.first { $0.id == computerID }?.name, path: path
            ))
        }
        return id
    }

    func cloneProject(hostID: String, computerID: String?, url: String, parent: String?, in workspace: Workspace) async throws -> String {
        try? await pause(1.4)
        guard let source = CloneSource.parse(url) else { throw LiveError("git couldn’t read that address.") }
        let home = DemoData.home(workspace.host(hostID), computerID: computerID)
        let path = RemotePath.join(parent ?? RemotePath.join(home, "code"), source.name)
        let id = try await addProject(hostID: hostID, computerID: computerID, path: path, isRepo: true, in: workspace)
        if let index = workspace.hosts.firstIndex(where: { $0.id == hostID }),
           let at = workspace.hosts[index].projects.firstIndex(where: { $0.id == id }), source.label.contains("/") {
            workspace.hosts[index].projects[at].githubRepo = source.label
        }
        return id
    }
}
