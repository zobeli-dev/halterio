import SwiftUI

struct ThreadsScreen: View {
    @Environment(Workspace.self) private var workspace

    @State private var selectedHostID: String?
    @State private var organization = Organization.attention
    @State private var search = ""
    @State private var searching = false
    @FocusState private var searchFocused: Bool

    @State private var scrollOffset: CGFloat = 0
    @State private var showHive = true
    @State private var showSettled = false
    @State private var settledLimit = 50
    @State private var showSnoozed = false
    /// The session whose Snooze sheet is open.
    @State private var snoozing: ThreadSummary?

    var body: some View {
        // A forgotten computer leaves the menu and the filter together.
        // An offline computer still has a row and can have saved sessions.
        let host = selectedHostID.flatMap { workspace.host($0) }
        let hostFilter = host?.id
        let hasQuery = !search.allSatisfy(\.isWhitespace)
        let sections = workspace.sections(organization: organization, hostFilter: hostFilter, search: search)
        let settled = workspace.settled(hostFilter: hostFilter, search: search)
        let snoozed = workspace.snoozed(hostFilter: hostFilter, search: search)
        let hive = workspace.hiveSection(hostFilter: hostFilter, search: search)
        GeometryReader { proxy in
            let top = proxy.safeAreaInsets.top
            List {
                Group {
                    header(host: host, windowControls: Self.windowControlsWidth(proxy))
                    if searching { searchField }
                    ScreenTitle(text: "Sessions")
                    if !hive.isEmpty {
                        HiveSection(rows: hive, expanded: $showHive, hasQuery: hasQuery)
                    }
                    ForEach(Array(sections.enumerated()), id: \.element.id) { offset, section in
                        SectionHeader(
                            title: section.title,
                            count: section.threads.count,
                            color: offset == 0 && hive.isEmpty ? Palette.text.opacity(0.92) : Palette.muted
                        )
                        ForEach(section.threads) { thread in
                            ThreadRow(
                                thread: thread,
                                showHost: workspace.hosts.count > 1 && hostFilter == nil,
                                card: section.group == .needsYou
                            )
                            .padding(.vertical, 3)
                            // Swipe left to settle (the desktop's Settled shelf),
                            // or stop halfway for Snooze.
                            .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                Button {
                                    withAnimation { workspace.archive(thread.id) }
                                } label: {
                                    Label("Settle", systemImage: "checkmark.circle")
                                }
                                .tint(Palette.selected)
                                if workspace.canSnooze(thread) {
                                    Button {
                                        snoozing = thread
                                    } label: {
                                        Label("Snooze", systemImage: "clock")
                                    }
                                    .tint(.indigo)
                                }
                            }
                            .swipeActions(edge: .leading, allowsFullSwipe: true) {
                                if thread.indicator == .completed {
                                    Button {
                                        workspace.markSeen(thread.id)
                                    } label: {
                                        Label("Seen", systemImage: "eye")
                                    }
                                    .tint(Palette.success)
                                }
                            }
                        }
                    }
                    if !snoozed.isEmpty {
                        // Above Settled, closed by default; each row says when it comes back.
                        ShelfHeader(title: "Snoozed", count: snoozed.count, open: showSnoozed, hasQuery: hasQuery) {
                            withAnimation(.easeInOut(duration: 0.2)) { showSnoozed.toggle() }
                        }
                        if showSnoozed || hasQuery {
                            ForEach(snoozed) { row in
                                ThreadRow(
                                    thread: row.thread,
                                    showHost: workspace.hosts.count > 1 && hostFilter == nil,
                                    card: false,
                                    // Against the time of drawing: `clock` only moves when
                                    // a snooze changes or ends, so it can be days old.
                                    corner: Snooze.wakeLabel(row.until, now: .now)
                                )
                                .opacity(0.8)
                                .padding(.vertical, 1)
                                .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                    Button {
                                        withAnimation { workspace.wake(row.id) }
                                    } label: {
                                        Label("Wake", systemImage: "sunrise")
                                    }
                                    .tint(Palette.selected)
                                }
                            }
                        }
                    }
                    if !settled.isEmpty {
                        ShelfHeader(title: "Settled", count: settled.count, open: showSettled, hasQuery: hasQuery) {
                            withAnimation(.easeInOut(duration: 0.2)) { showSettled.toggle() }
                        }
                        if showSettled || hasQuery {
                            ForEach(settled.prefix(settledLimit)) { thread in
                                ThreadRow(thread: thread, showHost: workspace.hosts.count > 1 && hostFilter == nil, card: false)
                                    .opacity(0.8)
                                    .padding(.vertical, 1)
                                    .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                        Button {
                                            withAnimation { workspace.restore(thread.id) }
                                        } label: {
                                            Label("Restore", systemImage: "arrow.uturn.backward.circle")
                                        }
                                        .tint(Palette.selected)
                                    }
                            }
                            if settled.count > settledLimit {
                                Button("Show \(min(50, settled.count - settledLimit)) more") { settledLimit += 50 }
                                    .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                                    .frame(maxWidth: .infinity)
                                    .padding(.vertical, 8)
                            }
                        }
                    }
                    if sections.isEmpty && settled.isEmpty && hive.isEmpty && snoozed.isEmpty {
                        EmptyThreads(hasHost: hostFilter != nil, hasQuery: hasQuery) {
                            selectedHostID = nil
                            closeSearch()
                        }
                    }
                    Color.clear.frame(height: 110)
                }
                .listRowInsets(EdgeInsets())
                .listRowBackground(Color.clear)
                .listRowSeparator(.hidden)
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .environment(\.defaultMinListRowHeight, 0)
            .scrollDismissesKeyboard(.immediately)
            .onScrollGeometryChange(for: CGFloat.self) { $0.contentOffset.y + $0.contentInsets.top } action: { _, offset in
                scrollOffset = offset
            }
            // The wallpaper scrolls away with the list, as on the other tab roots.
            .background(alignment: .top) {
                WallpaperHero(height: 420 + top, tabHeader: true)
                    .offset(y: -top - max(0, scrollOffset))
                    .ignoresSafeArea(edges: .top)
            }
            .overlay(alignment: .top) {
                HeroScrim(height: top + 70).offset(y: -top)
            }
            .overlay(alignment: .bottom) {
                LinearGradient(colors: [Palette.canvas.opacity(0), Palette.canvas], startPoint: .top, endPoint: .bottom)
                    .frame(height: 110)
                    .offset(y: proxy.safeAreaInsets.bottom)
                    .allowsHitTesting(false)
            }
        }
        .background(Palette.canvas)
        .toolbar(.hidden, for: .navigationBar)
        .onChange(of: hostFilter, initial: true) { _, id in
            if id == nil { selectedHostID = nil }
        }
        .snoozeSheet(for: $snoozing)
        .task {
            // `-screen snoozeSheet`: the sheet, for captures.
            if UserDefaults.standard.string(forKey: "screen") == "snoozeSheet", workspace.isDemo {
                snoozing = workspace.thread("ios-app")
            }
            // `-screen snoozed`: a search that reaches the shelf, open.
            if UserDefaults.standard.string(forKey: "screen") == "snoozed", workspace.isDemo {
                searching = true
                search = "review"
            }
        }
    }

    /// An iPad window's own controls in its top-leading corner (iPadOS 26),
    /// read here: a List row doesn't see them.
    private static func windowControlsWidth(_ proxy: GeometryProxy) -> CGFloat {
        if #available(iOS 26.0, *) { proxy.containerCornerInsets.topLeading.width } else { 0 }
    }

    private func header(host: Host?, windowControls: CGFloat) -> some View {
        let title = host?.name ?? "All computers"
        let updating = workspace.isUpdating(host?.id)
        let online = host?.link.isOnline ?? workspace.hosts.contains { $0.link.isOnline }
        return HStack {
            Menu {
                Picker("Computer", selection: Binding(get: { host?.id }, set: { selectedHostID = $0 })) {
                    Text("All computers").tag(String?.none)
                    ForEach(workspace.hosts) { host in
                        Text(host.name).tag(Optional(host.id))
                    }
                }
            } label: {
                GlassPill {
                    Circle()
                        .fill(online ? Palette.success : Palette.faint)
                        .frame(width: 6, height: 6)
                    Text(title).lineLimit(2).minimumScaleFactor(0.8).truncationMode(.middle)
                    if updating {
                        Text("Updating…").foregroundStyle(Palette.muted).lineLimit(1)
                    }
                    Chevron()
                }
            }
            .accessibilityLabel("Computer filter")
            .accessibilityValue(updating ? "\(title), updating" : title)
            Spacer(minLength: 0)
            GlassIconButton(systemImage: searching ? "xmark" : "magnifyingglass", label: searching ? "Close search" : "Search") {
                withAnimation(.easeInOut(duration: 0.2)) {
                    if searching {
                        closeSearch()
                    } else {
                        searching = true
                        searchFocused = true
                    }
                }
            }
            Menu {
                Picker("Organize", selection: $organization) {
                    ForEach(Organization.allCases) { Text($0.rawValue).tag($0) }
                }
            } label: {
                Image(systemName: "line.3.horizontal.decrease")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(Palette.text)
                    .frame(width: 34, height: 34)
                    .matteGlass(.overArt, in: Circle())
                    .frame(width: Metrics.minTarget, height: Metrics.minTarget)
            }
            .accessibilityLabel("View options")
        }
        .padding(.leading, windowControls)
        .padding(.horizontal, 12)
    }

    private func closeSearch() {
        searchFocused = false
        search = ""
        searching = false
    }

    private var searchField: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(Palette.muted).accessibilityHidden(true)
            TextField("Search sessions", text: $search, prompt: Text("Search sessions").foregroundStyle(Palette.muted))
                .font(.ui(16))
                .focused($searchFocused)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .submitLabel(.search)
                .onSubmit { searchFocused = false }
                .frame(minHeight: Metrics.minTarget)
                .contentShape(Rectangle())
                .onTapGesture { searchFocused = true }
                .accessibilityLabel("Search sessions")
                .accessibilityIdentifier("session-search")
            if !search.isEmpty {
                Button {
                    search = ""
                    searchFocused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(Palette.muted)
                        .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, search.isEmpty ? 14 : 0)
        .frame(minHeight: Metrics.minTarget)
        .matteGlass(.overArt, cornerRadius: 14)
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .transition(.opacity.combined(with: .move(edge: .top)))
    }
}

/// A tab root: the wallpaper header scrolls with the content and reaches under
/// the status bar, with a fixed scrim keeping the bar legible.
struct TabRootScroll<Content: View>: View {
    var heroHeight: CGFloat
    @ViewBuilder var content: Content

    var body: some View {
        GeometryReader { proxy in
            let top = proxy.safeAreaInsets.top
            ScrollView {
                ZStack(alignment: .top) {
                    WallpaperHero(height: heroHeight + top, tabHeader: true)
                        .offset(y: -top)
                    VStack(spacing: 0) {
                        content
                        Spacer(minLength: 120)
                    }
                }
            }
            .scrollClipDisabled()
            .scrollDismissesKeyboard(.immediately)
            .overlay(alignment: .top) {
                HeroScrim(height: top + 70)
                    .offset(y: -top)
            }
            .overlay(alignment: .bottom) {
                LinearGradient(colors: [Palette.canvas.opacity(0), Palette.canvas], startPoint: .top, endPoint: .bottom)
                    .frame(height: 110)
                    .offset(y: proxy.safeAreaInsets.bottom)
                    .allowsHitTesting(false)
            }
        }
        .background(Palette.canvas)
        .toolbar(.hidden, for: .navigationBar)
    }
}

private struct EmptyThreads: View {
    var hasHost: Bool
    var hasQuery: Bool
    var reset: () -> Void
    @Environment(AppModel.self) private var app

    private var resetLabel: String {
        if hasHost { return hasQuery ? "Clear filters" : "Show all computers" }
        return "Show all sessions"
    }

    var body: some View {
        let state = app.workspace.emptySessions(filtered: hasHost || hasQuery)
        if state == .filtered {
            // This sits over the bright part of the wallpaper to leave
            // room for the action above the keyboard and tab bar.
            VStack(spacing: 8) {
                Text(hasQuery ? "No sessions match" : "No sessions on this computer")
                    .font(.ui(17, .semibold))
                if hasQuery {
                    Text("Try a title, project, branch or PR number.")
                        .font(.ui(14))
                        .foregroundStyle(Palette.muted)
                }
                Button(resetLabel, action: reset)
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: Metrics.minTarget))
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
            .background {
                Color.clear.matteGlass(.panel, cornerRadius: Metrics.rowRadius)
                    .allowsHitTesting(false)
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)
        } else {
            VStack(spacing: 10) {
                Image("HalterioLogo")
                    .resizable()
                    .scaledToFit()
                    .frame(width: 56)
                    .opacity(0.35)
                    .grayscale(1)
                    .accessibilityHidden(true)
                if state == .noComputers {
                    Text("Pair a computer").font(.ui(17, .semibold))
                    Text("Sessions run on your computers. On one, open Settings → Remote access → Start pairing. Or sign in to the Halterio account your computers use.")
                        .font(.ui(14))
                        .foregroundStyle(Palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, 40)
                    Button("Pair a computer") { app.pairing = AppModel.PairingRequest() }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46))
                        .padding(.top, 8)
                    SignInButton()
                } else if state == .noSessions {
                    Text("No sessions yet").font(.ui(17, .semibold))
                    Button("New session") { app.newThread = AppModel.NewThreadRequest() }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: Metrics.minTarget))
                } else {
                    Text(state == .connecting ? "Connecting to your computers…" : "No computer is online")
                        .font(.ui(17, .semibold))
                    Text("Sessions will appear when a computer connects.")
                        .font(.ui(14))
                        .foregroundStyle(Palette.muted)
                        .padding(.horizontal, 24)
                    Button("View computers") { app.tab = .computers }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: Metrics.minTarget))
                }
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.top, 80)
        }
    }
}

/// "Settled (188) ———— ⌄": a shelf under the list (the desktop's Snoozed
/// and Settled), collapsed by default.
private struct ShelfHeader: View {
    var title: String
    var count: Int
    var open: Bool
    var hasQuery: Bool
    var toggle: () -> Void

    var body: some View {
        // Search results are always shown. Leave the shelf preference alone.
        if hasQuery { SectionHeader(title: title, count: count) }
        else { disclosure }
    }

    private var disclosure: some View {
        Button(action: toggle) {
            HStack(spacing: 12) {
                Text("\(title) (\(count))")
                    .font(.ui(15, .medium))
                    .foregroundStyle(Palette.muted)
                Rectangle().fill(Palette.hairline).frame(height: 1)
                Image(systemName: "chevron.down")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Palette.faint)
                    .rotationEffect(.degrees(open ? 180 : 0))
            }
            .padding(.horizontal, 20)
            .frame(minHeight: 48)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.top, 12)
        .accessibilityLabel("\(title) sessions, \(count)")
        .accessibilityHint(open ? "Hides them" : "Shows them")
    }
}

extension View {
    /// The Snooze sheet: the desktop's presets, each with when it ends.
    func snoozeSheet(for thread: Binding<ThreadSummary?>) -> some View {
        modifier(SnoozeSheet(thread: thread))
    }
}

private struct SnoozeSheet: ViewModifier {
    @Binding var thread: ThreadSummary?
    @Environment(Workspace.self) private var workspace

    func body(content: Content) -> some View {
        content.confirmationDialog(
            "Snooze until",
            isPresented: Binding(get: { thread != nil }, set: { if !$0 { thread = nil } }),
            titleVisibility: .visible,
            presenting: thread
        ) { thread in
            ForEach(Snooze.choices()) { choice in
                Button(choice.title) {
                    withAnimation { workspace.snooze(thread.id, until: choice.until) }
                }
            }
        } message: { _ in
            Text("It waits on the Snoozed shelf and comes back on its own, or sooner if it asks you something.")
        }
    }
}
