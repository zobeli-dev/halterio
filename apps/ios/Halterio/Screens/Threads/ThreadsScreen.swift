import SwiftUI

struct ThreadsScreen: View {
    @Environment(Workspace.self) private var workspace

    @State private var hostFilter: String?
    @State private var organization = Organization.attention
    @State private var search = ""
    @State private var searching = false
    @FocusState private var searchFocused: Bool

    @State private var scrollOffset: CGFloat = 0
    @State private var showSettled = false
    @State private var settledLimit = 50
    @State private var showSnoozed = false
    /// The session whose Snooze sheet is open.
    @State private var snoozing: ThreadSummary?

    var body: some View {
        let sections = workspace.sections(organization: organization, hostFilter: hostFilter, search: search)
        let settled = workspace.settled(hostFilter: hostFilter, search: search)
        let snoozed = workspace.snoozed(hostFilter: hostFilter, search: search)
        let hive = workspace.hiveSection(hostFilter: hostFilter, search: search)
        GeometryReader { proxy in
            let top = proxy.safeAreaInsets.top
            List {
                Group {
                    header(windowControls: Self.windowControlsWidth(proxy))
                    if searching { searchField }
                    ScreenTitle(text: "Sessions")
                    if !hive.isEmpty {
                        HiveSection(rows: hive)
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
                        ShelfHeader(title: "Snoozed", count: snoozed.count, open: showSnoozed || !search.isEmpty) {
                            withAnimation(.easeInOut(duration: 0.2)) { showSnoozed.toggle() }
                        }
                        if showSnoozed || !search.isEmpty {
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
                        ShelfHeader(title: "Settled", count: settled.count, open: showSettled || !search.isEmpty) {
                            withAnimation(.easeInOut(duration: 0.2)) { showSettled.toggle() }
                        }
                        if showSettled || !search.isEmpty {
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
                        EmptyThreads(filtered: hostFilter != nil || !search.isEmpty, noComputers: workspace.hosts.isEmpty)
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
                WallpaperHero(height: 420 + top)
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

    private func header(windowControls: CGFloat) -> some View {
        HStack {
            Menu {
                Picker("Computer", selection: $hostFilter) {
                    Text("All computers").tag(String?.none)
                    ForEach(workspace.hosts) { host in
                        Text(host.name).tag(Optional(host.id))
                    }
                }
            } label: {
                GlassPill {
                    Circle()
                        .fill(filterOnline ? Palette.success : Palette.faint)
                        .frame(width: 6, height: 6)
                    Text(hostFilter.flatMap { workspace.host($0)?.name } ?? "All computers")
                    if workspace.isUpdating(hostFilter) {
                        Text("Updating…").foregroundStyle(Palette.muted)
                    }
                    Chevron()
                }
            }
            .accessibilityLabel("Computer filter")
            Spacer()
            GlassIconButton(systemImage: "magnifyingglass", label: "Search") {
                withAnimation(.easeInOut(duration: 0.2)) {
                    searching.toggle()
                    if !searching { search = "" }
                }
                searchFocused = searching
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

    private var filterOnline: Bool {
        guard let hostFilter else { return workspace.hosts.contains { $0.link.isOnline } }
        return workspace.host(hostFilter)?.link.isOnline ?? false
    }

    private var searchField: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(Palette.muted)
            TextField("Search sessions", text: $search)
                .font(.ui(16))
                .focused($searchFocused)
                .submitLabel(.search)
        }
        .padding(.horizontal, 14)
        .frame(height: 42)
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
                    WallpaperHero(height: heroHeight + top)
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
    var filtered: Bool
    var noComputers = false
    @Environment(AppModel.self) private var app

    var body: some View {
        VStack(spacing: 10) {
            Image("HalterioLogo")
                .resizable()
                .scaledToFit()
                .frame(width: 56)
                .opacity(0.35)
                .grayscale(1)
            Text(noComputers ? "Pair a computer" : filtered ? "No sessions match" : "No sessions yet")
                .font(.ui(17, .semibold))
            Text(noComputers
                ? "Sessions run on your computers. On one, open Settings → Remote access → Start pairing. Or sign in to the Halterio account your computers use."
                : filtered ? "Try another computer or search." : "Start one with + below.")
                .font(.ui(14))
                .foregroundStyle(Palette.muted)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 40)
            if noComputers {
                Button("Pair a computer") { app.pairing = AppModel.PairingRequest() }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46))
                    .padding(.top, 8)
                SignInButton()
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.top, 80)
    }
}

/// "Settled (188) ———— ⌄": a shelf under the list (the desktop's Snoozed
/// and Settled), collapsed by default.
private struct ShelfHeader: View {
    var title: String
    var count: Int
    var open: Bool
    var toggle: () -> Void

    var body: some View {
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
