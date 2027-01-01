import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var app
    @Environment(AccountModel.self) private var account
    @Environment(AppLock.self) private var lock
    @Environment(\.horizontalSizeClass) private var sizeClass

    var body: some View {
        @Bindable var app = app
        GeometryReader { proxy in
            let split = SplitLayout.isSplit(regularWidth: sizeClass == .regular, width: proxy.size.width)
            ZStack {
                Palette.canvas.ignoresSafeArea()
                // Both read `app.paths`: a resize across the line keeps the
                // open session and what's pushed over it.
                if split {
                    SplitRoot(width: proxy.size.width)
                } else {
                    StackRoot()
                }
            }
            .onChange(of: split, initial: true) { _, split in app.isSplit = split }
        }
        .fullScreenCover(item: $app.newThread) { request in
            NewThreadScreen(request: request)
        }
        .fullScreenCover(item: $app.pairing) { request in
            PairFlow(uri: request.uri)
        }
        // A sign-in that needs a workspace picked, or a first one made.
        .sheet(isPresented: Binding(
            get: { account.phase == .choosingWorkspace },
            set: { if !$0 { account.cancelSignIn() } }
        )) {
            WorkspaceSheet()
        }
        .onOpenURL { app.handle($0) }
        // Locked, nothing of the app draws (its window is hidden behind the
        // lock screen's too); its views stay alive for after the unlock.
        .opacity(lock.isLocked ? 0 : 1)
        .accessibilityHidden(lock.isLocked)
        .onAppear { lock.start() }
    }

    @ViewBuilder
    static func root(_ tab: AppModel.Tab) -> some View {
        switch tab {
        case .threads: ThreadsScreen()
        case .computers: ComputersScreen()
        case .settings: SettingsScreen()
        }
    }

    @ViewBuilder
    static func destination(_ route: AppModel.Route) -> some View {
        switch route {
        case let .thread(id, showChanges, showSideChats):
            ThreadScreen(threadID: id, showChangesOnAppear: showChanges, showSideChatsOnAppear: showSideChats)
        case let .computer(id): ComputerDetailScreen(hostID: id)
        case let .pullRequest(url, hostID): PullRequestScreen(url: url, hostID: hostID)
        case .account: AccountScreen()
        case .appearance: AppearanceScreen()
        case .notifications: NotificationsScreen()
        case .voice: VoiceScreen()
        case .cloudUse: CloudUseScreen()
        }
    }
}

/// The phone's layout (and an iPad window too narrow for two columns): a
/// stack per tab, and the floating tab bar on the tab roots.
private struct StackRoot: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        ZStack(alignment: .bottom) {
            // Every tab keeps its stack alive, so switching back restores it.
            ForEach(AppModel.Tab.allCases, id: \.self) { tab in
                NavigationStack(path: app.path(tab)) {
                    RootView.root(tab)
                        .navigationDestination(for: AppModel.Route.self, destination: RootView.destination)
                }
                // As in SplitRoot, keep hidden stacks behind the one
                // that should receive taps and accessibility focus.
                .zIndex(app.tab == tab ? 1 : 0)
                .opacity(app.tab == tab ? 1 : 0)
                .allowsHitTesting(app.tab == tab)
                .accessibilityHidden(app.tab != tab)
            }

            if app.showsTabBar {
                FloatingTabBar()
                    .zIndex(2)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.easeInOut(duration: 0.22), value: app.showsTabBar)
    }
}

/// The iPad's layout (mobile-app.md §3): the tab's root as a sidebar, with
/// the tab bar under it, and what it opened in the detail column.
private struct SplitRoot: View {
    var width: CGFloat
    @Environment(AppModel.self) private var app

    var body: some View {
        // Hiding the sidebar is for reading something open; with nothing
        // open it always shows.
        let sidebar = !app.sidebarHidden || app.paths[app.tab, default: []].isEmpty
        HStack(spacing: 0) {
            if sidebar {
                ZStack(alignment: .bottom) {
                    ForEach(AppModel.Tab.allCases, id: \.self) { tab in
                        RootView.root(tab)
                            // The shown tab on top, so taps and VoiceOver
                            // never land on a hidden one.
                            .zIndex(app.tab == tab ? 1 : 0)
                            .opacity(app.tab == tab ? 1 : 0)
                            .allowsHitTesting(app.tab == tab)
                            .accessibilityHidden(app.tab != tab)
                    }
                    FloatingTabBar()
                        .zIndex(2)
                }
                .frame(width: SplitLayout.sidebarWidth(window: width))
                // Typing in the detail column leaves the list and its tab
                // bar where they are.
                .ignoresSafeArea(.keyboard)
                .transition(.move(edge: .leading))
                Rectangle().fill(Palette.hairline).frame(width: 1).ignoresSafeArea()
            }
            ZStack {
                ForEach(AppModel.Tab.allCases, id: \.self) { tab in
                    DetailColumn(tab: tab)
                        .zIndex(app.tab == tab ? 1 : 0)
                        .opacity(app.tab == tab ? 1 : 0)
                        .allowsHitTesting(app.tab == tab)
                        .accessibilityHidden(app.tab != tab)
                }
            }
            .frame(maxWidth: .infinity)
        }
        .animation(.easeInOut(duration: 0.25), value: sidebar)
    }
}

/// One tab's detail column: the route its list opened at the root, the rest
/// pushed over it, or a note when nothing is open.
private struct DetailColumn: View {
    var tab: AppModel.Tab
    @Environment(AppModel.self) private var app

    var body: some View {
        NavigationStack(path: app.detailPath(tab)) {
            Group {
                if let head = SplitLayout.head(app.paths[tab] ?? []) {
                    RootView.destination(head)
                        // A new session is a new screen: its own draft,
                        // transcript watch and sheets.
                        .id(head)
                        // Its header has no Back: it shows the sidebar
                        // switch instead.
                        .environment(\.isColumnRoot, true)
                } else {
                    EmptyDetail(tab: tab)
                }
            }
            .navigationDestination(for: AppModel.Route.self, destination: RootView.destination)
        }
    }
}

/// The detail column with nothing open.
private struct EmptyDetail: View {
    var tab: AppModel.Tab
    @Environment(AppModel.self) private var app
    @Environment(Workspace.self) private var workspace

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 30, weight: .medium))
                .foregroundStyle(Palette.muted)
                .frame(width: 64, height: 64)
                .matteGlass(.overArt, in: Circle())
            Text(title)
                .font(.ui(20, .semibold))
                .foregroundStyle(Palette.text)
            Text(detail)
                .font(.ui(15))
                .foregroundStyle(Palette.muted)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: 360)
            action.padding(.top, 6)
        }
        .padding(28)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        // The wallpaper, quieter than on the tab roots: the column waits.
        .background(alignment: .top) {
            GeometryReader { proxy in
                WallpaperHero(height: proxy.size.height * 0.5)
            }
            .ignoresSafeArea()
            .opacity(0.6)
        }
        .background(Palette.canvas.ignoresSafeArea())
        .toolbar(.hidden, for: .navigationBar)
        .accessibilityElement(children: .contain)
    }

    private var symbol: String {
        switch tab {
        case .threads: "text.bubble"
        case .computers: "desktopcomputer"
        case .settings: "gearshape"
        }
    }

    private var title: String {
        switch tab {
        case .threads: workspace.hosts.isEmpty ? "Pair a computer" : "No session open"
        case .computers: "No computer open"
        case .settings: "Settings"
        }
    }

    private var detail: String {
        switch tab {
        case .threads:
            workspace.hosts.isEmpty
                ? "Sessions run on your computers. Pair one, or sign in to the Halterio account it uses."
                : workspace.needsYouCount > 0
                ? "\(workspace.needsYouCount) \(workspace.needsYouCount == 1 ? "session needs" : "sessions need") you. Pick one on the left, or start a new one."
                : "Pick a session on the left, or start a new one."
        case .computers: "Pick a computer on the left to see its projects and sessions."
        case .settings: "Pick a page on the left."
        }
    }

    @ViewBuilder private var action: some View {
        switch tab {
        case .threads:
            if workspace.hosts.isEmpty {
                Button("Pair a computer") { app.pairing = AppModel.PairingRequest() }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46))
            } else {
                Button {
                    app.newThread = AppModel.NewThreadRequest()
                } label: {
                    Label("New session", systemImage: "plus")
                }
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46))
            }
        case .computers:
            Button("Pair a computer") { app.pairing = AppModel.PairingRequest() }
                .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 46))
        case .settings:
            EmptyView()
        }
    }
}

extension EnvironmentValues {
    /// The split's detail column root: its `ScreenHeader` has no Back.
    @Entry var isColumnRoot = false
}

/// Matte glass capsule with the three tabs, and the light **+** beside it
/// (⌘N on a hardware keyboard; the bar is always up in the split).
struct FloatingTabBar: View {
    @Environment(AppModel.self) private var app
    @Environment(Workspace.self) private var workspace
    @Environment(AccountModel.self) private var account

    var body: some View {
        HStack(spacing: 10) {
            HStack(spacing: 0) {
                ForEach(AppModel.Tab.allCases, id: \.self) { tab in
                    tabButton(tab)
                }
            }
            .padding(.horizontal, 6)
            .frame(height: 62)
            .matteGlass(.panel, in: Capsule())
            .shadow(color: .black.opacity(0.25), radius: 15, y: 10)

            Button {
                // ⌘N reaches this under an open New session too: leave it be.
                if app.newThread == nil { app.newThread = AppModel.NewThreadRequest() }
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 22, weight: .semibold))
                    .foregroundStyle(Palette.onPlate)
                    .frame(width: 62, height: 62)
                    .background(Palette.plate, in: Circle())
                    .shadow(color: .black.opacity(0.3), radius: 15, y: 10)
            }
            .buttonStyle(.plain)
            .keyboardShortcut("n")
            .accessibilityLabel("New session")
            .accessibilityShowsLargeContentViewer { Label("New session", systemImage: "plus") }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 4)
    }

    /// Sessions that need you; on Settings, what account lock needs.
    private func badgeCount(_ tab: AppModel.Tab) -> Int? {
        switch tab {
        case .threads: workspace.needsYouCount
        case .settings: account.isSignedIn ? account.lock?.attentionCount : nil
        case .computers: nil
        }
    }

    private func tabButton(_ tab: AppModel.Tab) -> some View {
        let selected = app.tab == tab
        let count = badgeCount(tab) ?? 0
        return Button {
            if app.tab == tab {
                app.paths[tab] = []
            } else {
                app.tab = tab
            }
        } label: {
            VStack(spacing: 3) {
                HStack(spacing: 4) {
                    Image(systemName: tab.symbol)
                        .font(.system(size: 17, weight: .medium))
                    if count > 0 {
                        Text("\(count)")
                            .font(.ui(10, .bold, relativeTo: .caption2))
                            .foregroundStyle(Palette.onAccent)
                            .padding(.horizontal, 4)
                            .frame(minWidth: 16, minHeight: 16)
                            .background(Palette.needsYou, in: Capsule())
                    }
                }
                .frame(height: 22)
                Text(tab.title)
                    .font(.ui(10.5, .medium, relativeTo: .caption2))
                    .padding(.horizontal, 2)
            }
            // This fixed-height bar keeps every title visible. Holding a
            // tab at accessibility sizes shows its large content viewer.
            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
            .lineLimit(1)
            .minimumScaleFactor(0.6)
            .foregroundStyle(selected ? Palette.text : Palette.muted)
            .frame(maxWidth: .infinity)
            .frame(height: 52)
            .background(selected ? Palette.selected : .clear, in: Capsule())
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // ⌘1–3 on a hardware keyboard.
        .keyboardShortcut(tab.shortcut)
        .accessibilityLabel(tab.title)
        .accessibilityValue(count == 0 ? "" : "\(count) need you")
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityShowsLargeContentViewer {
            Label(count > 0 ? "\(tab.title) (\(count))" : tab.title, systemImage: tab.symbol)
        }
    }
}
