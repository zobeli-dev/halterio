import SwiftUI

// New session's project screen (docs/design/mobile-app.md §4.5b):
// the computer's projects with search, the account's GitHub repositories on
// a Cloud computer, and the way to add a project. It was a menu, which had
// no room for a path under a name, a search field or a way in to adding one.

/// The pages pushed inside the project screen.
enum ProjectRoute: Hashable {
    case add
    case folders(FolderPurpose)
    /// `prefill`: a repository picked from the GitHub list.
    case clone(prefill: String?)
    case github
}

/// What a folder is being picked for.
enum FolderPurpose: Hashable {
    /// It becomes the project.
    case project
    /// A clone lands in it.
    case cloneDestination
}

/// What the project screen's pages share while it is open.
@MainActor
@Observable
final class ProjectFlow {
    var path: [ProjectRoute] = []
    /// Where a new project goes: the computer, or a WSL distro it relays.
    var place: ProjectPlace?
    /// The folder a clone lands in; nil: the computer's own folder for clones.
    var cloneParent: String?
    /// Home there, once the computer said (`ListFolders` without a path).
    var home: String?
    /// A project was picked or added: the screen closes on it.
    @ObservationIgnored var finish: (String) -> Void = { _ in }
}

struct ProjectPickerScreen: View {
    @Binding var hostID: String?
    @Binding var projectID: String?
    /// Cloud is picked under Run on: the session clones on a Cloud computer,
    /// whatever computer places it there.
    var cloudRun: Bool

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @Environment(\.dismiss) private var dismiss
    @State private var flow = ProjectFlow()
    @State private var query = ""

    private var host: Host? { hostID.flatMap(workspace.host) }
    private var onCloud: Bool { workspace.signedIn && (host?.isCloudComputer == true || cloudRun) }

    private var listedRepos: [GithubRepo] {
        if case let .loaded(.ok(repos)) = workspace.githubRepos { return repos }
        return []
    }

    private var githubRows: [GithubRepo] {
        onCloud ? GithubChoice.rows(listedRepos, projects: host?.projects ?? [], query: query) : []
    }

    private var githubNote: String? {
        guard onCloud else { return nil }
        switch workspace.githubRepos {
        case .idle, .loading: return "Loading your GitHub repositories…"
        case let .loaded(.notConnected(message)): return message
        case let .failed(message): return "Couldn’t load your GitHub repositories. \(message)"
        case .loaded(.ok): return nil
        }
    }

    var body: some View {
        @Bindable var flow = flow
        NavigationStack(path: $flow.path) {
            list
                .pickerHeader(PickerHeader(title: "Project", subtitle: host.map { "On \($0.name)" }, leading: .close) {
                    PickerIconButton(systemImage: "plus", label: "Add project") { add() }
                })
                .navigationDestination(for: ProjectRoute.self) { ProjectRoutePage(route: $0) }
        }
        .environment(flow)
        .task(id: onCloud) {
            if onCloud { await workspace.loadGithubRepos() }
        }
        .onAppear {
            flow.finish = { id in
                projectID = id
                dismiss()
            }
            // Captures open it at a page.
            if !app.demoProjectRoute.isEmpty {
                let route = app.demoProjectRoute
                app.demoProjectRoute = []
                add()
                flow.path = route
            }
        }
    }

    private var list: some View {
        let searching = !query.trimmingCharacters(in: .whitespaces).isEmpty
        let sections = ProjectPicking.sections(host?.projects ?? [], query: query)
        return ScrollView {
            VStack(spacing: 2) {
                if workspace.hosts.count > 1 {
                    PickerChips(
                        items: workspace.hosts, selected: hostID,
                        title: { $0.name }, symbol: { $0.kind.symbol }, dimmed: { !$0.link.isOnline }
                    ) { hostID = $0.id }
                        .padding(.horizontal, -12)
                        .padding(.top, 8)
                }
                PickerSearchField(prompt: "Search projects", text: $query)
                    .padding(.top, 8)
                    .padding(.bottom, 6)

                if !searching {
                    PickerRow(
                        title: "No project", detail: "Runs in the computer’s home folder", selected: projectID == nil,
                        accessory: .check, action: { pick(nil) }
                    ) { PickerSymbol(systemImage: "folder.badge.minus") }
                }
                ForEach(sections) { section in
                    if let title = section.title { PickerLabel(title) }
                    ForEach(section.projects) { project in
                        PickerRow(
                            title: project.name, detail: ProjectPicking.detail(project, home: flow.home), path: project.path != nil,
                            selected: projectID == project.id, accessory: .check, action: { pick(project.id) }
                        ) {
                            if section.computerID == nil {
                                ProjectChip(project: project, size: 32)
                            } else {
                                PickerSymbol(systemImage: "terminal")
                            }
                        }
                    }
                }
                if onCloud, !githubRows.isEmpty || (githubNote != nil && !searching) {
                    PickerLabel("GitHub")
                    ForEach(githubRows) { repo in
                        PickerRow(
                            title: repo.fullName, detail: repo.isPrivate ? "Private · cloned when the session starts" : "Cloned when the session starts",
                            selected: projectID == GithubChoice.tag(repo.fullName), accessory: .check,
                            action: { pick(GithubChoice.tag(repo.fullName)) }
                        ) { PickerSymbol(systemImage: repo.isPrivate ? "lock" : "chevron.left.forwardslash.chevron.right") }
                    }
                    if let githubNote, !searching {
                        Text(githubNote)
                            .font(.ui(13.5)).foregroundStyle(Palette.faint)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 10).padding(.vertical, 10)
                    }
                }
                if searching, sections.isEmpty, githubRows.isEmpty {
                    PickerNote(
                        symbol: "magnifyingglass", title: "No project matches “\(query.trimmingCharacters(in: .whitespaces))”",
                        detail: host.map { "Add it from a folder on \($0.name), or clone it." }
                    )
                }
                if host != nil {
                    PickerRow(
                        title: "Add a project", detail: "A folder on the computer, or a clone", accessory: .chevron, action: add
                    ) { PickerSymbol(systemImage: "plus", tint: Palette.text) }
                        .padding(.top, 10)
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 20)
        }
        .scrollDismissesKeyboard(.immediately)
    }

    private func pick(_ id: String?) {
        projectID = id
        dismiss()
    }

    private func add() {
        guard let host else { return }
        // Where the picked project is, when it's a distro's: new ones go
        // beside it.
        let distro = host.projects.first { $0.id == projectID }?.computerID
        flow.place = ProjectPlace.places(host).first { $0.computerID == distro } ?? ProjectPlace.places(host).first
        flow.cloneParent = nil
        flow.home = nil
        flow.path.append(.add)
    }
}

/// Add a project on one computer, opened from its page: the same pages,
/// starting at the choice of how.
struct AddProjectSheet: View {
    var hostID: String
    /// The project added.
    var added: (String) -> Void

    @Environment(Workspace.self) private var workspace
    @Environment(\.dismiss) private var dismiss
    @State private var flow = ProjectFlow()

    var body: some View {
        @Bindable var flow = flow
        NavigationStack(path: $flow.path) {
            AddProjectScreen(leading: .close)
                .navigationDestination(for: ProjectRoute.self) { ProjectRoutePage(route: $0) }
        }
        .environment(flow)
        .onAppear {
            if flow.place == nil, let host = workspace.host(hostID) { flow.place = ProjectPlace.places(host).first }
            flow.finish = { id in
                dismiss()
                added(id)
            }
        }
    }
}

private struct ProjectRoutePage: View {
    var route: ProjectRoute

    var body: some View {
        switch route {
        case .add: AddProjectScreen()
        case let .folders(purpose): FolderBrowserScreen(purpose: purpose)
        case let .clone(prefill): CloneProjectScreen(prefill: prefill)
        case .github: GithubReposScreen()
        }
    }
}

/// How to add one: a folder that is already on the computer, or a clone.
struct AddProjectScreen: View {
    var leading = PickerLeading.back

    @Environment(ProjectFlow.self) private var flow
    @Environment(Workspace.self) private var workspace

    var body: some View {
        let host = flow.place.flatMap { workspace.host($0.hostID) }
        let blocker = host.flatMap(workspace.addProjectBlocker)
        let name = flow.place?.name ?? "the computer"
        ScrollView {
            VStack(alignment: .leading, spacing: 2) {
                if let host, ProjectPlace.places(host).count > 1 {
                    PickerLabel("Where")
                    PickerChips(
                        items: ProjectPlace.places(host), selected: flow.place?.id,
                        title: { $0.name }, symbol: { $0.computerID == nil ? host.kind.symbol : "terminal" }
                    ) {
                        flow.place = $0
                        flow.cloneParent = nil
                        flow.home = nil
                    }
                    .padding(.horizontal, -12)
                    .padding(.bottom, 6)
                }
                if let blocker {
                    HStack(alignment: .top, spacing: 10) {
                        Image(systemName: "lock").foregroundStyle(Palette.faint)
                        Text(blocker).font(.ui(13.5)).foregroundStyle(Palette.muted).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    .padding(14)
                    .background(Color.white.opacity(0.05), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .padding(.top, 10)
                    .padding(.bottom, 6)
                }
                Group {
                    PickerRow(
                        title: "Folder", detail: "Pick a folder that is already on \(name)", accessory: .chevron,
                        action: { flow.path.append(.folders(.project)) }
                    ) { PickerSymbol(systemImage: "folder", tint: Palette.text) }
                    PickerRow(
                        title: "Git address", detail: "Clone a repository from its URL", accessory: .chevron,
                        action: { flow.path.append(.clone(prefill: nil)) }
                    ) { PickerSymbol(systemImage: "link", tint: Palette.text) }
                    // The account's repositories, as Cloud lists them.
                    if workspace.signedIn {
                        PickerRow(
                            title: "GitHub", detail: "Clone one of your repositories", accessory: .chevron,
                            action: { flow.path.append(.github) }
                        ) { PickerSymbol(systemImage: "chevron.left.forwardslash.chevron.right", tint: Palette.text) }
                    }
                }
                .disabled(blocker != nil)
                .opacity(blocker == nil ? 1 : 0.45)
                .padding(.top, 4)
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 20)
        }
        .pickerHeader(PickerHeader(title: "Add project", subtitle: "On \(name)", leading: leading))
        // Older hosts may have changed access since pairing. A current
        // grant already answers this without listing the home folder.
        .task(id: host?.id) {
            guard let host, host.link.isOnline, host.accessSource != .reported, !host.scopes.contains(.workspace) else { return }
            await workspace.checkProjectAccess(host.id)
        }
    }
}

/// One level of the computer's folders at a time. A tap goes in; the button
/// at the bottom takes the folder on screen.
struct FolderBrowserScreen: View {
    var purpose: FolderPurpose

    @Environment(ProjectFlow.self) private var flow
    @Environment(Workspace.self) private var workspace
    @Environment(\.dismiss) private var dismiss

    private struct Request: Hashable {
        var place: ProjectPlace?
        /// nil: home.
        var path: String?
        var attempt = 0
    }

    @State private var request = Request()
    @State private var listing: FolderListing?
    @State private var loading = true
    @State private var failure: String?
    @State private var drives: [RemoteDrive] = []
    @State private var query = ""
    /// The folders tapped into that the computer marked as repositories.
    @State private var repos: Set<String> = []
    @State private var working = false
    @State private var problem: String?

    private var host: Host? { flow.place.flatMap { workspace.host($0.hostID) } }

    /// The project already at the folder on screen.
    private var known: Project? {
        guard let listing, let host else { return nil }
        return ProjectPicking.project(at: listing.path, computerID: flow.place?.computerID, in: host.projects)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 2) {
                places
                if let failure {
                    PickerNote(symbol: "exclamationmark.triangle", title: "Couldn’t open that folder", detail: failure) {
                        HStack(spacing: 8) {
                            Button("Try again") { request.attempt += 1 }
                                .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                            if request.path != nil {
                                Button("Go home") { go(nil) }.buttonStyle(CapsuleButtonStyle(kind: .ghost))
                            }
                        }
                    }
                } else if let listing {
                    rows(listing)
                } else {
                    PickerNote(symbol: nil, title: "Loading folders…")
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 20)
            .opacity(loading && listing != nil ? 0.5 : 1)
        }
        .scrollDismissesKeyboard(.immediately)
        .pickerHeader(PickerHeader(
            title: purpose == .project ? "Pick a folder" : "Clone into",
            subtitle: flow.place.map { place in listing.map { "\(place.name) · \(RemotePath.short($0.path, home: flow.home))" } ?? "On \(place.name)" }
        ))
        .safeAreaInset(edge: .bottom, spacing: 0) { footer }
        .task(id: request) { await load() }
        .onAppear { request.place = flow.place }
    }

    /// Home and the computer's drives, then a filter for long folders.
    @ViewBuilder private var places: some View {
        if !drives.isEmpty {
            let home = RemoteDrive(name: "Home", path: "")
            PickerChips(
                items: [home] + drives, selected: listing.flatMap { current(in: [home] + drives, $0.path)?.id },
                title: { $0.name }, symbol: { $0.path.isEmpty ? "house" : "externaldrive" }
            ) { go($0.path.isEmpty ? nil : $0.path) }
                .padding(.horizontal, -12)
                .padding(.top, 8)
        }
        PickerSearchField(prompt: "Filter folders", text: $query, symbol: "line.3.horizontal.decrease")
            .padding(.top, 8)
            .padding(.bottom, 6)
    }

    @ViewBuilder private func rows(_ listing: FolderListing) -> some View {
        let folders = listing.folders(matching: query)
        if let parent = RemotePath.parent(listing.path) {
            PickerRow(title: "Up", detail: RemotePath.short(parent, home: flow.home), path: true, action: { go(parent) }) {
                PickerSymbol(systemImage: "arrow.turn.left.up")
            }
        }
        ForEach(folders) { entry in
            PickerRow(
                title: entry.name, detail: entry.isRepo ? "Git repository" : nil, accessory: .chevron,
                action: {
                    let path = RemotePath.join(listing.path, entry.name)
                    if entry.isRepo { repos.insert(path) }
                    go(path)
                }
            ) { PickerSymbol(systemImage: entry.isRepo ? "arrow.triangle.branch" : "folder", tint: entry.isRepo ? Palette.text : Palette.muted) }
        }
        if folders.isEmpty {
            Text(query.trimmingCharacters(in: .whitespaces).isEmpty ? "No folders in here." : "No folder here matches “\(query)”.")
                .font(.ui(13.5)).foregroundStyle(Palette.faint)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 10).padding(.vertical, 12)
        }
        if listing.truncated {
            Text("This folder has more than \(flow.place?.name ?? "the computer") lists at once. Filter, or open a folder inside it.")
                .font(.ui(12.5)).foregroundStyle(Palette.faint)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 10).padding(.top, 8)
        }
    }

    private var footer: some View {
        VStack(spacing: 8) {
            if let problem {
                Text(problem).font(.ui(12.5)).foregroundStyle(Palette.danger)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Button(action: confirm) {
                HStack(spacing: 8) {
                    if working { ProgressView().controlSize(.small).tint(Palette.onPlate) }
                    Text(confirmTitle)
                }
            }
            .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46, expand: true))
            .disabled(listing == nil || loading || working || failure != nil)
            .opacity(listing == nil || failure != nil ? 0.5 : 1)
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .padding(.bottom, 10)
        .background(Palette.panel)
        .overlay(alignment: .top) { Rectangle().fill(Palette.hairline).frame(height: 1) }
    }

    private var confirmTitle: String {
        guard let listing else { return purpose == .project ? "Add this folder" : "Clone here" }
        let name = RemotePath.name(listing.path)
        switch purpose {
        case .project:
            if working { return "Adding \(name)…" }
            return known == nil ? "Add “\(name)”" : "Use “\(known?.name ?? name)”"
        case .cloneDestination: return "Clone into “\(name)”"
        }
    }

    private func current(in drives: [RemoteDrive], _ path: String) -> RemoteDrive? {
        if let home = flow.home, RemotePath.same(path, home) || RemotePath.short(path, home: home).hasPrefix("~") { return drives.first }
        // The longest drive the folder is under.
        return drives.dropFirst()
            .filter { path.lowercased().hasPrefix(RemotePath.trimmed($0.path).lowercased()) }
            .max { $0.path.count < $1.path.count }
    }

    private func go(_ path: String?) {
        query = ""
        problem = nil
        request.path = path
    }

    private func load() async {
        guard let place = request.place else { return }
        loading = true
        failure = nil
        if drives.isEmpty {
            Task { drives = await workspace.drives(place) }
        }
        do {
            let result = try await workspace.folders(place, path: request.path)
            guard !Task.isCancelled else { return }
            listing = result
            if request.path == nil { flow.home = result.path }
        } catch {
            guard !Task.isCancelled else { return }
            failure = error.localizedDescription
        }
        loading = false
    }

    private func confirm() {
        guard let listing, let place = flow.place else { return }
        switch purpose {
        case .cloneDestination:
            flow.cloneParent = listing.path
            dismiss()
        case .project:
            working = true
            problem = nil
            Task {
                do {
                    let id = try await workspace.addProject(place, path: listing.path, isRepo: repos.contains(listing.path))
                    flow.finish(id)
                } catch {
                    problem = "Couldn’t add \(RemotePath.name(listing.path)). \(error.localizedDescription)"
                }
                working = false
            }
        }
    }
}

/// A repository's address, where it lands, and Clone.
struct CloneProjectScreen: View {
    var prefill: String?

    @Environment(ProjectFlow.self) private var flow
    @Environment(Workspace.self) private var workspace
    @State private var address = ""
    @State private var cloning = false
    @State private var problem: String?
    @FocusState private var typing: Bool

    private var source: CloneSource? { CloneSource.parse(address) }
    private var placeName: String { flow.place?.name ?? "the computer" }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 2) {
                PickerLabel("Repository")
                HStack(spacing: 8) {
                    Image(systemName: "link").font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.faint)
                    TextField("owner/name or a Git address", text: $address)
                        .font(.uiMono(14))
                        .foregroundStyle(Palette.text)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                        .keyboardType(.URL)
                        .submitLabel(.go)
                        .focused($typing)
                        .onSubmit(clone)
                        .accessibilityLabel("Repository address")
                }
                .padding(.horizontal, 12)
                .frame(height: 46)
                .background(Palette.input, in: RoundedRectangle(cornerRadius: 12, style: .continuous))

                PickerLabel("Clone into")
                PickerRow(
                    title: flow.cloneParent.map { RemotePath.short($0, home: flow.home) } ?? "Halterio’s folder for clones",
                    detail: flow.cloneParent == nil ? "Tap to pick another folder on \(placeName)" : "On \(placeName)",
                    accessory: .chevron, action: { flow.path.append(.folders(.cloneDestination)) }
                ) { PickerSymbol(systemImage: "folder", tint: Palette.text) }

                Text(summary)
                    .font(.ui(13)).foregroundStyle(Palette.faint)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 10).padding(.top, 10)
                if let problem {
                    Text(problem)
                        .font(.ui(13)).foregroundStyle(Palette.danger)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, 10).padding(.top, 8)
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 20)
        }
        .scrollDismissesKeyboard(.interactively)
        .pickerHeader(PickerHeader(title: "Clone a repository", subtitle: "On \(placeName)"))
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Button(action: clone) {
                HStack(spacing: 8) {
                    if cloning { ProgressView().controlSize(.small).tint(Palette.onPlate) }
                    Text(cloning ? "Cloning \(source?.label ?? "")…" : "Clone")
                }
            }
            .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46, expand: true))
            .disabled(source == nil || cloning)
            .opacity(source == nil ? 0.5 : 1)
            .padding(.horizontal, 16)
            .padding(.vertical, 10)
            .background(Palette.panel)
            .overlay(alignment: .top) { Rectangle().fill(Palette.hairline).frame(height: 1) }
        }
        .onAppear {
            if address.isEmpty, let prefill { address = prefill }
            if address.isEmpty { typing = true }
        }
    }

    private var summary: String {
        guard let source else {
            return address.trimmingCharacters(in: .whitespaces).isEmpty
                ? "A GitHub repository as owner/name, or any address git can clone (https or ssh). \(placeName) clones it with its own git sign-in."
                : "That isn’t a repository address yet."
        }
        let folder = flow.cloneParent.map { RemotePath.short(RemotePath.join($0, source.name), home: flow.home) }
        return "Clones \(source.label) \(folder.map { "into \($0)" } ?? "into Halterio’s folder") on \(placeName), then adds it as a project."
    }

    private func clone() {
        guard let source, let place = flow.place, !cloning else { return }
        typing = false
        cloning = true
        problem = nil
        Task {
            do {
                let id = try await workspace.cloneProject(place, source: source, parent: flow.cloneParent)
                flow.finish(id)
            } catch {
                problem = "Couldn’t clone \(source.label). \(error.localizedDescription)"
            }
            cloning = false
        }
    }
}

/// The account's GitHub repositories no project on the computer covers yet.
struct GithubReposScreen: View {
    @Environment(ProjectFlow.self) private var flow
    @Environment(Workspace.self) private var workspace
    @State private var query = ""

    var body: some View {
        let host = flow.place.flatMap { workspace.host($0.hostID) }
        ScrollView {
            VStack(alignment: .leading, spacing: 2) {
                PickerSearchField(prompt: "Search repositories", text: $query)
                    .padding(.top, 8)
                    .padding(.bottom, 6)
                switch workspace.githubRepos {
                case .idle, .loading:
                    PickerNote(symbol: nil, title: "Loading your repositories…")
                case let .failed(message):
                    PickerNote(symbol: "exclamationmark.triangle", title: "Couldn’t load your repositories", detail: message) {
                        Button("Try again") { Task { await workspace.loadGithubRepos(force: true) } }
                            .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                    }
                case let .loaded(.notConnected(message)):
                    PickerNote(symbol: "link", title: "GitHub isn’t connected", detail: message)
                case let .loaded(.ok(repos)):
                    let rows = GithubChoice.rows(repos, projects: host?.projects.filter { $0.computerID == flow.place?.computerID } ?? [], query: query)
                    ForEach(rows) { repo in
                        PickerRow(
                            title: repo.fullName, detail: repo.isPrivate ? "Private" : nil, accessory: .chevron,
                            action: { flow.path.append(.clone(prefill: repo.fullName)) }
                        ) { PickerSymbol(systemImage: repo.isPrivate ? "lock" : "chevron.left.forwardslash.chevron.right") }
                    }
                    if rows.isEmpty {
                        PickerNote(
                            symbol: "magnifyingglass",
                            title: query.trimmingCharacters(in: .whitespaces).isEmpty ? "Every repository is a project here already" : "No repository matches “\(query)”"
                        )
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.bottom, 20)
        }
        .scrollDismissesKeyboard(.immediately)
        .refreshable { await workspace.loadGithubRepos(force: true) }
        .pickerHeader(PickerHeader(title: "GitHub", subtitle: flow.place.map { "Clone on \($0.name)" }))
        .task { await workspace.loadGithubRepos() }
    }
}
