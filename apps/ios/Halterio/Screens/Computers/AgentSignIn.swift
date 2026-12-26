import SwiftUI
import UIKit

/// A computer's agents and who each is signed in as, with Sign in for the
/// ones that aren't: how a new Cloud computer gets its Claude or ChatGPT
/// sign-in from the phone (docs/design/mobile-app.md §4.10). The sign-in
/// happens on the computer; only the one-time code passes through the phone.
struct AgentsGroup: View {
    var host: Host

    @Environment(Workspace.self) private var workspace
    @State private var accounts: [AgentAccountRow]?
    @State private var signingIn: Harness?

    /// The agents a Cloud computer runs with a sign-in of their own.
    private static let agents: [Harness] = [.claudeCode, .codex]

    var body: some View {
        GroupLabel("Agents")
        SettingsGroup {
            ForEach(Self.agents) { harness in
                let account = accounts?.first { $0.harness == harness && $0.active } ?? accounts?.first { $0.harness == harness }
                SettingsRow {
                    ProviderMark(harness: harness, size: 16).frame(width: 22)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(harness.name)
                        Text(line(account))
                            .font(.ui(12.5))
                            .foregroundStyle(account == nil ? Palette.faint : Palette.success)
                            .lineLimit(1)
                    }
                    Spacer()
                    if host.link.isOnline, accounts != nil {
                        Button(account == nil ? "Sign in" : "Change") { signingIn = harness }
                            .buttonStyle(CapsuleButtonStyle(kind: account == nil ? .primary : .secondary))
                            .accessibilityLabel(account == nil ? "Sign in to \(harness.name)" : "Change the \(harness.name) sign-in")
                    }
                }
            }
        }
        Text(host.link.isOnline
            ? "Each agent signs in on this computer itself, and its sign-in stays there."
            : "Start \(host.name) to see and change its sign-ins.")
            .font(.ui(12.5)).foregroundStyle(Palette.faint)
            .padding(.horizontal, 22).padding(.top, 8)
            .task(id: host.link.isOnline) { await load() }
            .sheet(item: $signingIn, onDismiss: { Task { await load() } }) { harness in
                AgentSignInSheet(host: host, harness: harness)
            }
    }

    private func line(_ account: AgentAccountRow?) -> String {
        guard host.link.isOnline else { return "" }
        guard accounts != nil else { return "Checking…" }
        guard let account else { return "Not signed in" }
        return account.label.isEmpty ? "Signed in" : account.label
    }

    private func load() async {
        guard host.link.isOnline else {
            accounts = nil
            return
        }
        accounts = (try? await workspace.agentAccounts(hostID: host.id)) ?? []
    }
}

/// One agent's sign-in on a computer: open its page in the browser, then
/// paste the code the page shows (Claude Code), or type the code shown here
/// into the page (Codex).
struct AgentSignInSheet: View {
    var host: Host
    var harness: Harness

    @Environment(Workspace.self) private var workspace
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openURL) private var openURL
    @State private var login: AgentLogin?
    @State private var code = ""
    @State private var error: String?
    @State private var working = false
    @State private var finished = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                ProviderMark(harness: harness, size: 20)
                Text("Sign in to \(harness.name)").font(.ui(20, .bold))
            }
            .padding(.top, 28)
            Text("on \(host.name)").font(.ui(14.5)).foregroundStyle(Palette.muted).padding(.top, 4)

            if let login {
                step(1, login.takesPastedCode
                    ? "Open the sign-in page and approve. It shows a code."
                    : "Open the sign-in page and enter this code.")
                if let userCode = login.userCode {
                    HStack {
                        Text(userCode).font(.uiMono(22, .medium)).textSelection(.enabled)
                        Spacer()
                        Button("Copy") { UIPasteboard.general.string = userCode }
                            .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                    }
                    .padding(.horizontal, 14)
                    .frame(minHeight: 56)
                    .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .padding(.top, 10)
                }
                Button("Open the sign-in page") {
                    if let url = SafeLinks.https(login.url) { openURL(url) }
                }
                .buttonStyle(CapsuleButtonStyle(kind: login.takesPastedCode && !code.isEmpty ? .secondary : .primary, height: 46, expand: true))
                .padding(.top, 12)

                if login.takesPastedCode {
                    step(2, "Paste the code here.")
                    HStack(spacing: 8) {
                        TextField("Code", text: $code)
                            .font(.uiMono(15))
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .submitLabel(.done)
                            .onSubmit(finish)
                        Button("Paste") { code = UIPasteboard.general.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? code }
                            .buttonStyle(CapsuleButtonStyle(kind: .ghost))
                    }
                    .padding(.leading, 14)
                    .padding(.trailing, 6)
                    .frame(minHeight: 50)
                    .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .padding(.top, 10)
                    Button(action: finish) {
                        HStack(spacing: 8) {
                            if working { ProgressView().controlSize(.small).tint(Palette.onPlate) }
                            Text("Finish sign-in")
                        }
                    }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 46, expand: true))
                    .disabled(working || code.trimmingCharacters(in: .whitespaces).isEmpty)
                    .padding(.top, 12)
                } else {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text("Waiting for you to finish on the page…").font(.ui(13.5)).foregroundStyle(Palette.muted)
                    }
                    .padding(.top, 18)
                }
            } else if error == nil {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("Starting the sign-in on \(host.name)…").font(.ui(14)).foregroundStyle(Palette.muted)
                }
                .padding(.top, 24)
            }
            if let error {
                Text(error).font(.ui(13)).foregroundStyle(Palette.danger).padding(.top, 14)
                if login == nil {
                    Button("Try again") { Task { await start() } }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 42))
                        .padding(.top, 10)
                }
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.canvas)
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .preferredColorScheme(.dark)
        .task { await start() }
        .task(id: login?.id) { await waitForDeviceCode() }
        .onDisappear {
            // Closed before it finished: don't leave the sign-in waiting.
            if let login, !finished { Task { await workspace.cancelAgentLogin(hostID: host.id, loginID: login.id) } }
        }
    }

    private func step(_ number: Int, _ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text("\(number)")
                .font(.ui(12.5, .bold))
                .foregroundStyle(Palette.muted)
                .frame(width: 22, height: 22)
                .background(Color.white.opacity(0.08), in: Circle())
            Text(text).font(.ui(14.5)).foregroundStyle(Palette.text)
        }
        .padding(.top, 22)
    }

    private func start() async {
        error = nil
        do {
            login = try await workspace.startAgentLogin(hostID: host.id, harness: harness)
        } catch {
            self.error = "Couldn’t start the sign-in on \(host.name). \(error.localizedDescription)"
        }
    }

    private func finish() {
        let pasted = code.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let login, !working, !pasted.isEmpty else { return }
        working = true
        error = nil
        Task {
            do {
                try await workspace.completeAgentLogin(hostID: host.id, loginID: login.id, code: pasted)
                finished = true
                dismiss()
            } catch {
                self.error = "That code didn’t work. Copy it again from the page."
            }
            working = false
        }
    }

    /// A device-code sign-in finishes on the page: ask the computer until it
    /// did, for as long as the sheet is up.
    private func waitForDeviceCode() async {
        guard let login, !login.takesPastedCode else { return }
        while !Task.isCancelled {
            try? await Task.sleep(for: .seconds(1.5))
            do {
                if try await workspace.agentLoginFinished(hostID: host.id, loginID: login.id) {
                    finished = true
                    dismiss()
                    return
                }
            } catch {
                self.error = "Couldn’t check the sign-in on \(host.name). \(error.localizedDescription)"
                return
            }
        }
    }
}
