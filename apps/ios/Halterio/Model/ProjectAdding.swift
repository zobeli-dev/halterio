import Foundation

// Adding a project from the phone (docs/design/mobile-app.md §4.5b):
// the project screen's rows, a computer's folders as it lists them
// (`ListFolders`, `ListDrives`), and what a typed clone address means. The
// computer may be a Mac, a Linux box or Windows: its paths are text here,
// never `URL`s of this phone.

/// A path on a computer, in that computer's own notation.
enum RemotePath {
    /// `D:\Git\app`, `\\wsl$\Ubuntu\home`: backslashes separate.
    static func isWindows(_ path: String) -> Bool {
        if path.contains("\\") { return true }
        let scalars = Array(path.unicodeScalars.prefix(2))
        return scalars.count == 2 && scalars[1] == ":" && CharacterSet.letters.contains(scalars[0])
    }

    private static func separator(_ path: String) -> Character { isWindows(path) ? "\\" : "/" }

    /// Without the separators at its end; a root keeps its one (`/`, `D:\`).
    static func trimmed(_ path: String) -> String {
        var out = path
        while out.count > 1, let last = out.last, last == "/" || last == "\\" {
            let root = out.count == 3 && out.dropLast().last == ":"
            if root { break }
            out.removeLast()
        }
        return out
    }

    /// The folder's own name: `app` of `/code/app` and of `D:\Git\app`.
    /// A root is its own name.
    static func name(_ path: String) -> String {
        let clean = trimmed(path)
        let parts = clean.split(whereSeparator: { $0 == "/" || $0 == "\\" })
        guard let last = parts.last else { return clean }
        return String(last)
    }

    /// The folder above, or nil at a root (`/`, `D:\`, `\\server\share`).
    static func parent(_ path: String) -> String? {
        let clean = trimmed(path)
        let sep = separator(clean)
        if clean.hasPrefix("\\\\") {
            // `\\server\share` is the root of a network place.
            let parts = clean.dropFirst(2).split(separator: "\\")
            guard parts.count > 2 else { return nil }
            return "\\\\" + parts.dropLast().joined(separator: "\\")
        }
        guard let cut = clean.lastIndex(where: { $0 == "/" || $0 == "\\" }) else { return nil }
        let head = String(clean[..<cut])
        if head.isEmpty { return clean.count > 1 ? String(sep) : nil }
        // `D:` alone means "the current folder of D": the root is `D:\`.
        if head.count == 2, head.last == ":" { return clean.count > 3 ? head + String(sep) : nil }
        return head
    }

    static func join(_ path: String, _ name: String) -> String {
        let clean = trimmed(path)
        let sep = String(separator(clean))
        return clean.hasSuffix(sep) ? clean + name : clean + sep + name
    }

    /// The same folder, however it was written. Windows doesn't tell cases
    /// apart.
    static func same(_ a: String, _ b: String) -> Bool {
        let left = trimmed(a), right = trimmed(b)
        if isWindows(left) || isWindows(right) {
            return left.replacingOccurrences(of: "/", with: "\\").lowercased()
                == right.replacingOccurrences(of: "/", with: "\\").lowercased()
        }
        return left == right
    }

    /// The home folder a path is under, read off its shape (`/Users/x`,
    /// `/home/x`, `C:\Users\x`), for shortening a path before the computer
    /// said where home is.
    static func homeGuess(_ path: String) -> String? {
        let windows = isWindows(path)
        let parts = path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).map(String.init)
        if windows {
            guard parts.count >= 3, parts[0].hasSuffix(":"), parts[1].lowercased() == "users" else { return nil }
            return parts[0] + "\\" + parts[1] + "\\" + parts[2]
        }
        guard path.hasPrefix("/"), parts.count >= 2, parts[0] == "Users" || parts[0] == "home" else { return nil }
        return "/" + parts[0] + "/" + parts[1]
    }

    /// `~/code/app` when it is under `home`, the path itself otherwise.
    static func short(_ path: String, home: String?) -> String {
        let clean = trimmed(path)
        guard let home = home.map(trimmed), !home.isEmpty, home.count > 1 else { return clean }
        if same(clean, home) { return "~" }
        let sep = separator(home)
        let prefix = home + String(sep)
        guard clean.count > prefix.count, same(String(clean.prefix(prefix.count)), prefix) else { return clean }
        return "~" + String(sep) + clean.dropFirst(prefix.count)
    }
}

/// One level of a computer's folders (`ListFolders`).
struct FolderListing: Sendable, Hashable, Decodable {
    struct Entry: Sendable, Hashable, Decodable, Identifiable {
        var name: String
        var isDir: Bool
        var isRepo: Bool
        var id: String { name }

        enum CodingKeys: String, CodingKey { case name, isDir, isRepo }

        init(name: String, isDir: Bool = true, isRepo: Bool = false) {
            self.name = name
            self.isDir = isDir
            self.isRepo = isRepo
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            name = try c.decode(String.self, forKey: .name)
            isDir = (try? c.decodeIfPresent(Bool.self, forKey: .isDir)) ?? false
            isRepo = (try? c.decodeIfPresent(Bool.self, forKey: .isRepo)) ?? false
        }
    }

    /// The folder listed, absolute.
    var path: String
    var entries: [Entry]
    /// The computer stopped at its cap: there are more.
    var truncated: Bool

    enum CodingKeys: String, CodingKey { case path, entries, truncated }

    init(path: String, entries: [Entry], truncated: Bool = false) {
        self.path = path
        self.entries = entries
        self.truncated = truncated
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        path = try c.decode(String.self, forKey: .path)
        entries = (try? c.decodeIfPresent([Entry].self, forKey: .entries)) ?? []
        truncated = (try? c.decodeIfPresent(Bool.self, forKey: .truncated)) ?? false
    }

    /// The folders to show: no files, repositories and plain folders
    /// together by name, matching `query`.
    func folders(matching query: String = "") -> [Entry] {
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        return entries
            .filter { $0.isDir && (q.isEmpty || $0.name.lowercased().contains(q)) }
            .sorted { $0.name.localizedStandardCompare($1.name) == .orderedAscending }
    }
}

/// A place to start browsing from besides home: a drive or a volume
/// (`ListDrives`).
struct RemoteDrive: Sendable, Hashable, Decodable, Identifiable {
    var name: String
    var path: String
    var id: String { path }

    static func decode(_ json: String) -> [RemoteDrive] {
        struct Wire: Decodable { var drives: [RemoteDrive]? }
        return (try? JSONDecoder().decode(Wire.self, from: Data(json.utf8)))?.drives ?? []
    }
}

/// What a typed clone address means.
struct CloneSource: Sendable, Hashable {
    /// What `git clone` gets.
    var url: String
    /// What the screens call it: `owner/name` on GitHub, else the
    /// repository's name.
    var label: String
    /// The folder name the clone lands in.
    var name: String

    /// `owner/name`, a github.com link without its scheme, or any address
    /// git takes (`https://…`, `ssh://…`, `git@host:path`). nil for anything
    /// else, so the button stays off instead of sending git a guess.
    static func parse(_ text: String) -> CloneSource? {
        let input = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !input.isEmpty, !input.contains(where: \.isWhitespace) else { return nil }
        let bare = input.hasSuffix("/") ? String(input.dropLast()) : input

        func repoName(_ path: String) -> String? {
            let last = path.split(whereSeparator: { $0 == "/" || $0 == ":" }).last.map(String.init) ?? ""
            let name = last.hasSuffix(".git") ? String(last.dropLast(4)) : last
            return name.isEmpty ? nil : name
        }
        func github(_ path: String) -> CloneSource? {
            let parts = path.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
            guard parts.count == 2, parts.allSatisfy(isSlug) else { return nil }
            let name = parts[1].hasSuffix(".git") ? String(parts[1].dropLast(4)) : parts[1]
            guard !name.isEmpty else { return nil }
            return CloneSource(url: "https://github.com/\(parts[0])/\(name).git", label: "\(parts[0])/\(name)", name: name)
        }

        let lower = bare.lowercased()
        for scheme in ["https://", "http://", "ssh://", "git://"] where lower.hasPrefix(scheme) {
            let rest = String(bare.dropFirst(scheme.count))
            guard let slash = rest.firstIndex(of: "/"), rest.index(after: slash) < rest.endIndex else { return nil }
            let host = rest[..<slash].split(separator: "@").last.map { $0.lowercased() } ?? ""
            let path = String(rest[rest.index(after: slash)...])
            if host == "github.com" || host == "www.github.com", scheme.hasPrefix("http"), let source = github(path) {
                return source
            }
            guard let name = repoName(path) else { return nil }
            return CloneSource(url: bare, label: name, name: name)
        }
        // `git@github.com:owner/name.git`
        if let at = bare.firstIndex(of: "@"), let colon = bare[at...].firstIndex(of: ":"), !bare.contains("://") {
            let path = String(bare[bare.index(after: colon)...])
            guard !path.isEmpty, let name = repoName(path) else { return nil }
            let host = bare[bare.index(after: at) ..< colon].lowercased()
            let trimmed = path.hasSuffix(".git") ? String(path.dropLast(4)) : path
            return CloneSource(url: bare, label: host == "github.com" ? trimmed : name, name: name)
        }
        if lower.hasPrefix("github.com/") { return github(String(bare.dropFirst("github.com/".count))) }
        return github(bare)
    }

    private static func isSlug(_ part: String) -> Bool {
        !part.isEmpty && part != "." && part != ".."
            && part.unicodeScalars.allSatisfy { CharacterSet.alphanumerics.contains($0) || "-_.".unicodeScalars.contains($0) }
    }
}

/// The project screen's rows.
enum ProjectPicking {
    /// One titled group of projects: the computer's own (no title), then
    /// each WSL distro's under its name.
    struct Section: Hashable, Identifiable {
        /// The distro's device id; nil for the computer's own.
        var computerID: String?
        var title: String?
        var projects: [Project]
        var id: String { computerID ?? "" }
    }

    static func matches(_ project: Project, _ query: String) -> Bool {
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        guard !q.isEmpty else { return true }
        return project.name.lowercased().contains(q)
            || (project.path?.lowercased().contains(q) ?? false)
            || (project.githubRepo?.lowercased().contains(q) ?? false)
    }

    /// The computer's projects in the order it lists them, grouped by where
    /// they are, matching `query`. Groups left empty are dropped.
    static func sections(_ projects: [Project], query: String = "") -> [Section] {
        var sections: [Section] = []
        for project in projects where matches(project, query) {
            if let at = sections.firstIndex(where: { $0.computerID == project.computerID }) {
                sections[at].projects.append(project)
            } else {
                sections.append(Section(computerID: project.computerID, title: project.computerName, projects: [project]))
            }
        }
        // The computer's own first, whatever came first in the list.
        return sections.filter { $0.computerID == nil } + sections.filter { $0.computerID != nil }
    }

    /// The project already at `path` on `computerID` (nil: the computer
    /// itself), so a folder isn't added twice.
    static func project(at path: String, computerID: String?, in projects: [Project]) -> Project? {
        projects.first { $0.computerID == computerID && $0.path.map { RemotePath.same($0, path) } == true }
    }

    /// What the row says under a project's name: where it is, shortened.
    static func detail(_ project: Project, home: String? = nil) -> String? {
        if let path = project.path, !path.isEmpty { return RemotePath.short(path, home: home ?? RemotePath.homeGuess(path)) }
        return project.githubRepo
    }
}

/// Where a new project goes: a computer, or a WSL distro it relays.
struct ProjectPlace: Sendable, Hashable, Identifiable {
    var hostID: String
    /// The distro's device id; nil for the computer itself.
    var computerID: String?
    var name: String
    var id: String { computerID ?? hostID }

    /// The computer first, then its distros.
    static func places(_ host: Host) -> [ProjectPlace] {
        [ProjectPlace(hostID: host.id, computerID: nil, name: host.name)]
            + host.distros.map { ProjectPlace(hostID: host.id, computerID: $0.id, name: $0.name) }
    }
}

/// What adding a project can fail with besides the computer's own words.
enum ProjectError: LocalizedError, Equatable {
    case unreachable(String)
    case notAllowed(String)

    var errorDescription: String? {
        switch self {
        case let .unreachable(name): "Couldn’t reach \(name)."
        case let .notAllowed(name):
            "This device isn’t allowed to change projects on \(name). Turn on Workspace for it there: Settings → Remote access."
        }
    }

    /// The computer refused for want of the `workspace` scope
    /// ("forbidden: ListFolders needs the workspace scope").
    static func isRefusal(_ error: Error) -> Bool {
        error.localizedDescription.contains("needs the workspace scope")
    }
}

extension Workspace {
    /// Why this phone can't add a project on `host`, or nil when it can:
    /// the computer is away, or it doesn't let the phone change its
    /// folders. The computer's last answer counts over the scopes kept from
    /// pairing, which go stale when they are changed there.
    func addProjectBlocker(_ host: Host) -> String? {
        if !host.link.isOnline { return "\(host.name) is offline. Projects are added while it’s connected." }
        let allowed = projectAccess[host.id] ?? host.scopes.contains(.workspace)
        return allowed ? nil : ProjectError.notAllowed(host.name).localizedDescription
    }

    /// Ask the computer whether this phone may add projects now (one
    /// folder listing). Add project asks when it opens.
    func checkProjectAccess(_ hostID: String) async {
        guard let host = host(hostID), host.link.isOnline else { return }
        _ = try? await folders(ProjectPlace(hostID: host.id, computerID: nil, name: host.name), path: nil)
    }

    func folders(_ place: ProjectPlace, path: String?) async throws -> FolderListing {
        try await answered(place) { backend in
            try await backend.folders(hostID: place.hostID, computerID: place.computerID, path: path, in: self)
        }
    }

    func drives(_ place: ProjectPlace) async -> [RemoteDrive] {
        guard let backend else { return [] }
        return (try? await backend.drives(hostID: place.hostID, computerID: place.computerID, in: self)) ?? []
    }

    /// Make the folder at `path` a project there. The project's id, once
    /// the computer lists it.
    func addProject(_ place: ProjectPlace, path: String, isRepo: Bool) async throws -> String {
        if let host = host(place.hostID),
           let known = ProjectPicking.project(at: path, computerID: place.computerID, in: host.projects) {
            return known.id
        }
        let id = try await answered(place) { backend in
            try await backend.addProject(
                hostID: place.hostID, computerID: place.computerID, path: path, isRepo: isRepo, in: self
            )
        }
        await listed(id, on: place.hostID)
        return id
    }

    /// Clone `source` there (into `parent`, or the computer's own folder
    /// for clones), then make it a project.
    func cloneProject(_ place: ProjectPlace, source: CloneSource, parent: String?) async throws -> String {
        let id = try await answered(place) { backend in
            try await backend.cloneProject(
                hostID: place.hostID, computerID: place.computerID, url: source.url, parent: parent, in: self
            )
        }
        await listed(id, on: place.hostID)
        return id
    }

    /// Run a call that needs `workspace`, and keep what the computer's
    /// answer says about it: any answer but a refusal means it is granted.
    private func answered<T: Sendable>(_ place: ProjectPlace, _ call: @MainActor (any WorkspaceBackend) async throws -> T) async throws -> T {
        let name = host(place.hostID)?.name ?? place.name
        guard let backend else { throw ProjectError.unreachable(name) }
        do {
            let value = try await call(backend)
            projectAccess[place.hostID] = true
            return value
        } catch where ProjectError.isRefusal(error) {
            projectAccess[place.hostID] = false
            throw ProjectError.notAllowed(name)
        }
    }

    /// Wait (a few seconds at most) until the computer's list has the
    /// project, so the screen that picks it finds it.
    private func listed(_ projectID: String, on hostID: String) async {
        for _ in 0 ..< 40 {
            if host(hostID)?.projects.contains(where: { $0.id == projectID }) == true { return }
            try? await Task.sleep(for: .milliseconds(150))
        }
    }
}
