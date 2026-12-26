import SwiftUI
import UIKit

// The person's cloud provider accounts (docs/design/cloud-providers.md §1):
// the card on the Computers tab, and the sheet it opens, also from the
// Account screen and New session. No price and no billing page is shown
// here: the App Store's rules on purchases outside the app.

/// A page of the cloud provider sheet.
enum ProviderRoute: Hashable {
    /// `CloudProvider.id`.
    case connect(String)
    /// "Your own server".
    case server
}

extension View {
    /// The cloud provider sheet, opened at `route`'s page when given.
    func cloudProviderSheet(isPresented: Binding<Bool>, route: ProviderRoute? = nil) -> some View {
        pickerScreen(isPresented: isPresented) { CloudProviderSheet(path: route.map { [$0] } ?? []) }
    }
}

/// Top of the Cloud section: Connect a cloud provider, or each account
/// connected with how it stands.
struct CloudProviderCard: View {
    var providers: AccountProviders

    @Environment(AppModel.self) private var app
    @State private var open = false
    @State private var route: ProviderRoute?

    var body: some View {
        Group {
            if providers.connections.isEmpty {
                VStack(alignment: .leading, spacing: 12) {
                    Text(cloudProviderIntro)
                        .font(.ui(14)).foregroundStyle(Palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                    Button("Connect a cloud provider") { show(nil) }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 44, expand: true))
                }
                .padding(14)
                .background(Palette.panel, in: RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
            } else {
                VStack(spacing: 0) {
                    ForEach(Array(providers.connections.enumerated()), id: \.element.id) { index, connection in
                        if index > 0 { Rectangle().fill(Palette.hairline).frame(height: 1).padding(.leading, 14) }
                        row(connection)
                    }
                }
                .background(Palette.panel, in: RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
            }
        }
        .cloudProviderSheet(isPresented: $open, route: route)
        .onAppear {
            // Captures open the sheet at a page.
            guard let demo = app.demoProviderSheet else { return }
            app.demoProviderSheet = nil
            show(demo.first)
        }
    }

    private func row(_ connection: CloudConnection) -> some View {
        HStack(spacing: 8) {
            Button { show(nil) } label: {
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 3) {
                        ConnectionTitle(connection: connection)
                        Text(connection.note ?? connection.detail)
                            .font(.ui(12.5))
                            .foregroundStyle(connection.note == nil ? Palette.muted : Palette.warning)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 0)
                    if !connection.needsReconnect {
                        Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityElement(children: .combine)
            .accessibilityHint("Opens your cloud provider accounts")
            if connection.needsReconnect {
                Button("Reconnect") { show(.connect(connection.provider)) }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary))
                    .accessibilityLabel("Reconnect \(connection.name)")
            }
        }
        .padding(14)
    }

    private func show(_ page: ProviderRoute?) {
        route = page
        open = true
    }
}

/// Said while nothing is connected.
private let cloudProviderIntro = "Cloud runs your sessions and your agents’ builds on machines in your own account at a cloud provider, so they keep going when your computers are off."

/// "Boat", and how the account at it stands.
private struct ConnectionTitle: View {
    var connection: CloudConnection

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(connection.name).font(.ui(16, .semibold)).foregroundStyle(Palette.text).lineLimit(1)
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                StateMark(color: tone)
                Text(connection.state).font(.ui(12.5)).foregroundStyle(tone).lineLimit(1)
            }
        }
    }

    private var tone: Color {
        connection.needsReconnect ? Palette.danger : connection.note == nil ? Palette.success : Palette.warning
    }
}

struct CloudProviderSheet: View {
    @State var path: [ProviderRoute]

    var body: some View {
        NavigationStack(path: $path) {
            ProviderList { path.append($0) }
                .navigationDestination(for: ProviderRoute.self) { route in
                    switch route {
                    case let .connect(id): ConnectProviderPage(id: id) { path = [] }
                    case .server: OwnServerPage()
                    }
                }
        }
        .tint(Palette.text)
    }
}

/// The accounts connected, where new machines go when there is a choice, and
/// what else can be connected.
private struct ProviderList: View {
    var push: (ProviderRoute) -> Void

    @Environment(Workspace.self) private var workspace

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 8) {
                if let providers = workspace.cloudProviders {
                    if providers.connections.isEmpty {
                        Text(cloudProviderIntro)
                            .font(.ui(14.5)).foregroundStyle(Palette.muted)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, 10)
                            .padding(.top, 10)
                            .padding(.bottom, 6)
                    }
                    ForEach(providers.connections, id: \.id) { connection in
                        ConnectionCard(connection: connection) { push(.connect(connection.provider)) }
                    }
                    ForEach(providers.places, id: \.title) { MachinePlace(place: $0) }
                    if !providers.connections.isEmpty, !providers.others.isEmpty { PickerLabel("Connect another") }
                    ForEach(providers.others, id: \.id) { provider in
                        ProviderRow(symbol: "cloud", title: provider.name, detail: provider.about, note: provider.uses) {
                            push(.connect(provider.id))
                        }
                    }
                    if providers.connections.isEmpty { PickerLabel("Without a cloud provider") }
                    ProviderRow(
                        symbol: "server.rack", title: "Your own server",
                        detail: "Any Linux machine works as a computer: install Halterio on it, then pair it."
                    ) { push(.server) }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 8)
            .padding(.bottom, 24)
        }
        .pickerHeader(PickerHeader(title: "Cloud provider", leading: .close) {})
        .task { await workspace.refreshAccountCloud() }
    }
}

private struct ProviderRow: View {
    var symbol: String
    var title: String
    var detail: String
    var note: String?
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                PickerSymbol(systemImage: symbol)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.ui(15.5, .medium)).foregroundStyle(Palette.text)
                    Text(detail).font(.ui(12.5)).foregroundStyle(Palette.muted)
                    if let note { Text(note).font(.ui(12.5)).foregroundStyle(Palette.faint) }
                }
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .frame(minHeight: 52)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
    }
}

/// One connected account: what is in it, what is wrong with it, Reconnect
/// and Disconnect.
private struct ConnectionCard: View {
    var connection: CloudConnection
    var reconnect: () -> Void

    @Environment(Workspace.self) private var workspace
    @State private var asking = false
    /// The edge's own count, when machines turned up since the list was read.
    @State private var left: String?
    @State private var working = false
    @State private var error: String?

    var body: some View {
        let forget = left != nil || connection.hasMachines
        VStack(alignment: .leading, spacing: 4) {
            ConnectionTitle(connection: connection)
            Text(connection.detail).font(.ui(13)).foregroundStyle(Palette.muted)
            if let note = connection.note {
                Text(note).font(.ui(13)).foregroundStyle(Palette.warning).padding(.top, 2)
            }
            if let error {
                Text(error).font(.ui(13)).foregroundStyle(Palette.danger).padding(.top, 2)
            }
            HStack(spacing: 8) {
                if connection.needsReconnect {
                    Button("Reconnect", action: reconnect)
                        .buttonStyle(CapsuleButtonStyle(kind: .primary))
                        .accessibilityLabel("Reconnect \(connection.name)")
                }
                Button(working ? "Disconnecting…" : "Disconnect") { asking = true }
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                    .disabled(working)
                    .accessibilityLabel("Disconnect \(connection.name)")
                    .confirmationDialog("Disconnect \(connection.name)?", isPresented: $asking, titleVisibility: .visible) {
                        Button(forget ? "Disconnect and leave them" : "Disconnect", role: .destructive) { disconnect(forget: forget) }
                    } message: {
                        Text(left ?? connection.disconnectText)
                    }
            }
            .padding(.top, 4)
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .background(Palette.canvas.opacity(0.7), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    private func disconnect(forget: Bool) {
        working = true
        error = nil
        Task {
            do {
                if case let .machinesLeft(text) = try await workspace.disconnectCloudProvider(connection, forget: forget) {
                    left = text
                    asking = true
                }
            } catch {
                self.error = error.localizedDescription
            }
            working = false
        }
    }
}

/// "New Cloud computers": which connected account they are made in.
private struct MachinePlace: View {
    var place: CloudMachinePlace

    @Environment(Workspace.self) private var workspace
    @State private var saving = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PickerLabel(place.title)
            ForEach(place.choices, id: \.id) { choice in
                PickerRow(title: choice.name, selected: choice.id == place.connectionId, accessory: .check, action: { pick(choice) }) {
                    PickerSymbol(systemImage: "cloud")
                }
            }
            .disabled(saving)
            if let error {
                Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger).padding(.horizontal, 10).padding(.top, 4)
            }
        }
    }

    private func pick(_ choice: CloudConnection) {
        guard choice.id != place.connectionId else { return }
        saving = true
        Task {
            error = await workspace.setCloudMachinePlace(place.what, connectionID: choice.id)
            saving = false
        }
    }
}

/// Connect one provider: sign in on its page in the browser, or paste an API
/// key. The key goes to Halterio once and is not kept on the phone.
private struct ConnectProviderPage: View {
    var id: String
    var done: () -> Void

    @Environment(Workspace.self) private var workspace
    @Environment(\.openURL) private var openURL
    @Environment(\.scenePhase) private var scenePhase
    @State private var key = ""
    @State private var working = false
    @State private var signIn: CloudProviderSignIn?
    @State private var error: String?

    /// Without a key it is the sign-in that is working.
    private var connecting: Bool { working && !key.isEmpty }

    /// The sign-in is asked about while the app is in front: again each time
    /// the person comes back from the page.
    private struct Poll: Equatable {
        var flow: String?
        var active: Bool
    }

    var body: some View {
        let provider = workspace.cloudProviders?.provider(id)
        let reconnecting = workspace.cloudProviders?.connections.contains { $0.provider == id } == true
        ScrollView {
            if let provider {
                VStack(alignment: .leading, spacing: 0) {
                    Text(provider.before)
                        .font(.ui(14.5)).foregroundStyle(Palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.top, 10)
                    if let signIn {
                        waiting(provider, signIn)
                    } else {
                        ways(provider)
                    }
                    if let error {
                        Text(error).font(.ui(13.5)).foregroundStyle(Palette.danger)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.top, 14)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.bottom, 24)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .scrollDismissesKeyboard(.interactively)
        .pickerHeader(PickerHeader(title: "\(reconnecting ? "Reconnect" : "Connect") \(provider?.name ?? "")", leading: .back) {})
        .task(id: Poll(flow: signIn?.flowId, active: scenePhase == .active)) { await follow() }
    }

    @ViewBuilder
    private func waiting(_ provider: CloudProvider, _ signIn: CloudProviderSignIn) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            ProgressView().controlSize(.small)
            Text(cloudSignInWaitingText(provider: provider.name))
                .font(.ui(15)).foregroundStyle(Palette.text)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.top, 24)
        Button("Open the page again") { open(signIn) }
            .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 46, expand: true))
            .padding(.top, 18)
        Button("Cancel") { self.signIn = nil }
            .buttonStyle(CapsuleButtonStyle(kind: .ghost, height: 46, expand: true))
            .padding(.top, 4)
    }

    @ViewBuilder
    private func ways(_ provider: CloudProvider) -> some View {
        if provider.bySignIn {
            Button("Sign in to \(provider.name)") { startSignIn() }
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46, expand: true))
                .disabled(working)
                .padding(.top, 20)
        }
        if provider.byKey {
            Text(provider.bySignIn ? "or use an API key" : "API key")
                .font(.ui(13, .medium)).foregroundStyle(Palette.muted)
                .frame(maxWidth: .infinity, alignment: provider.bySignIn ? .center : .leading)
                .padding(.top, 20)
            HStack(spacing: 8) {
                SecureField(provider.keyPlaceholder ?? "API key", text: $key)
                    .font(.uiMono(15))
                    .foregroundStyle(Palette.text)
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .submitLabel(.done)
                    .onSubmit(connect)
                    .accessibilityLabel("API key")
                Button("Paste") { key = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? key }
                    .buttonStyle(CapsuleButtonStyle(kind: .ghost))
            }
            .padding(.leading, 14)
            .padding(.trailing, 6)
            .frame(minHeight: 50)
            .background(Palette.canvas.opacity(0.7), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .padding(.top, 10)
            .disabled(working)
            if let hint = provider.keyHint {
                Text(hint).font(.ui(13)).foregroundStyle(Palette.faint)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 8)
            }
            Button(action: connect) {
                HStack(spacing: 8) {
                    if connecting { ProgressView().controlSize(.small) }
                    Text(connecting ? "Connecting…" : "Connect")
                }
            }
            .buttonStyle(CapsuleButtonStyle(kind: provider.bySignIn ? .secondary : .primary, height: 46, expand: true))
            .disabled(working || key.trimmingCharacters(in: .whitespaces).isEmpty)
            .padding(.top, 12)
            if let url = provider.keyUrl.flatMap(SafeLinks.https) {
                Button("Make a key at \(provider.name)") { openURL(url) }
                    .buttonStyle(CapsuleButtonStyle(kind: .ghost, height: 46, expand: true))
                    .padding(.top, 4)
            }
        }
    }

    private func connect() {
        let sent = key.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !sent.isEmpty, !working else { return }
        working = true
        error = nil
        Task {
            error = await workspace.connectCloudProvider(id, key: sent)
            key = ""
            working = false
            if error == nil { done() }
        }
    }

    private func startSignIn() {
        guard !working else { return }
        // The other way in: a key typed before isn’t used.
        key = ""
        working = true
        error = nil
        Task {
            do {
                let started = try await workspace.startCloudProviderSignIn(id)
                signIn = started
                open(started)
            } catch {
                self.error = error.localizedDescription
            }
            working = false
        }
    }

    private func open(_ signIn: CloudProviderSignIn) {
        // mobile-link only passes the provider's page on.
        if let url = URL(string: signIn.url), SafeLinks.isWebLink(url) { openURL(url) }
    }

    private func follow() async {
        guard let flow = signIn, scenePhase == .active else { return }
        while !Task.isCancelled {
            let step = await workspace.cloudProviderSignInStep(flow)
            // Cancelled, or answered by another ask, meanwhile.
            guard signIn?.flowId == flow.flowId else { return }
            switch step {
            case .waiting: try? await Task.sleep(for: .seconds(flow.intervalSecs))
            case .connected:
                signIn = nil
                done()
                return
            case let .failed(message):
                signIn = nil
                error = message
                return
            }
        }
    }
}

/// "Your own server": any Linux machine is a computer once Halterio is on
/// it, paired like the others.
private struct OwnServerPage: View {
    @State private var pairing = false
    @State private var copied = false

    private static let install = "curl -fsSL https://halterio.com/install.sh | sh"

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                Text("Any Linux machine works as a computer, and needs no cloud provider. Install Halterio on it, then pair it with this phone.")
                    .font(.ui(14.5)).foregroundStyle(Palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, 10)
                VStack(alignment: .leading, spacing: 8) {
                    Text(Self.install)
                        .font(.uiMono(13)).foregroundStyle(Palette.text)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                    Button(copied ? "Copied" : "Copy the command") {
                        UIPasteboard.general.string = Self.install
                        copied = true
                    }
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Palette.canvas.opacity(0.7), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.top, 18)
                Button("Pair a computer") { pairing = true }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46, expand: true))
                    .padding(.top, 18)
            }
            .padding(.horizontal, 20)
            .padding(.bottom, 24)
        }
        .pickerHeader(PickerHeader(title: "Your own server", leading: .back) {})
        .fullScreenCover(isPresented: $pairing) { PairFlow() }
    }
}
