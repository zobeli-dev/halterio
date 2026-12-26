import SwiftUI

/// Settings → Halterio account: the badge, which opens Settings → Account,
/// and what account lock needs now; or Sign in (docs/design/mobile-app.md §4.10).
struct AccountSection: View {
    @Environment(AppModel.self) private var app
    @Environment(AccountModel.self) private var account

    var body: some View {
        GroupLabel("Halterio account")
        if let info = account.info, account.isSignedIn {
            Button { app.push(.account) } label: {
                HalterioBadge(info: info, lock: account.lock, compact: true)
            }
            .buttonStyle(BadgeButtonStyle())
            .padding(.horizontal, 16)
            .accessibilityHint("Opens your account")
            AccountAttention()
        } else {
            SettingsGroup {
                Button { Task { await account.signIn() } } label: {
                    SettingsRow {
                        Image(systemName: "person.crop.circle").foregroundStyle(Palette.muted).frame(width: 22)
                        Text("Sign in to Halterio")
                        Spacer()
                        if account.phase == .signingIn {
                            ProgressView().controlSize(.small)
                        } else {
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                        }
                    }
                }
                .buttonStyle(.plain)
                .disabled(account.phase != .signedOut)
            }
            if let error = account.error {
                Text(error).font(.ui(12.5)).foregroundStyle(Palette.danger)
                    .padding(.horizontal, 22).padding(.top, 8)
            }
            AccountFootnote("Signed in, this phone reaches every computer on your account and its Cloud computers. Pairing a computer needs no account.")
        }
    }

}

/// The badge presses in a little, like a card.
private struct BadgeButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .animation(.easeOut(duration: 0.15), value: configuration.isPressed)
    }
}

private struct AccountFootnote: View {
    var text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.ui(12.5))
            .foregroundStyle(Palette.faint)
            .padding(.horizontal, 22)
            .padding(.top, 8)
    }
}

/// "Sign in to Halterio" where there is nothing to show yet: the Computers
/// tab, the empty Sessions list, New session with no computer.
struct SignInButton: View {
    var dashed = false
    @Environment(AccountModel.self) private var account

    var body: some View {
        if !account.isSignedIn {
            VStack(spacing: 6) {
                Button { Task { await account.signIn() } } label: {
                    if dashed {
                        HStack(spacing: 8) {
                            if account.phase == .signingIn { ProgressView().controlSize(.small) } else { Image(systemName: "person.crop.circle") }
                            Text("Sign in to Halterio")
                        }
                        .font(.ui(15, .semibold))
                        .foregroundStyle(Palette.text)
                        .frame(maxWidth: .infinity, minHeight: 52)
                        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Color.white.opacity(0.16), style: StrokeStyle(lineWidth: 1.5, dash: [5, 4])))
                    } else {
                        Text("Sign in to Halterio")
                    }
                }
                .buttonStyle(SignInStyle(dashed: dashed))
                .disabled(account.phase != .signedOut)
                if let error = account.error {
                    Text(error)
                        .font(.ui(12.5))
                        .foregroundStyle(Palette.danger)
                        .multilineTextAlignment(.center)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(.horizontal, dashed ? 6 : 32)
                }
            }
        }
    }
}

/// The dashed card draws itself; elsewhere it is a secondary capsule.
private struct SignInStyle: ButtonStyle {
    var dashed: Bool

    func makeBody(configuration: Configuration) -> some View {
        if dashed {
            configuration.label.opacity(configuration.isPressed ? 0.75 : 1)
        } else {
            CapsuleButtonStyle(kind: .secondary, height: 46).makeBody(configuration: configuration)
        }
    }
}

/// After sign-in, when the account has several workspaces or none yet:
/// choose one, or name the first.
struct WorkspaceSheet: View {
    @Environment(AccountModel.self) private var account
    @State private var name = ""
    @State private var working = false
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(account.workspaces.isEmpty ? "Create your workspace" : "Choose a workspace")
                .font(.ui(22, .bold))
                .padding(.horizontal, 22)
                .padding(.top, 28)
            Text(account.workspaces.isEmpty
                ? "A workspace holds your computers and sessions. You can invite people to it later."
                : "Your account belongs to more than one. This phone shows one at a time.")
                .font(.ui(14.5))
                .foregroundStyle(Palette.muted)
                .padding(.horizontal, 22)
                .padding(.top, 6)

            if account.workspaces.isEmpty {
                TextField("Workspace name", text: $name)
                    .font(.ui(16))
                    .textInputAutocapitalization(.words)
                    .submitLabel(.done)
                    .focused($focused)
                    .onSubmit(create)
                    .padding(.horizontal, 14)
                    .frame(minHeight: 50)
                    .background(Palette.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .padding(.horizontal, 16)
                    .padding(.top, 20)
                Button(action: create) {
                    HStack(spacing: 8) {
                        if working { ProgressView().controlSize(.small).tint(Palette.onPlate) }
                        Text("Create workspace")
                    }
                }
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 48, expand: true))
                .disabled(working || name.trimmingCharacters(in: .whitespaces).isEmpty)
                .padding(.horizontal, 16)
                .padding(.top, 14)
            } else {
                SettingsGroup {
                    ForEach(account.workspaces, id: \.id) { org in
                        Button {
                            working = true
                            Task {
                                await account.choose(org)
                                working = false
                            }
                        } label: {
                            SettingsRow {
                                Text(org.name.isEmpty ? "Workspace" : org.name)
                                Spacer()
                                Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                            }
                        }
                        .buttonStyle(.plain)
                        .disabled(working)
                    }
                }
                .padding(.top, 20)
            }
            if let error = account.error {
                Text(error).font(.ui(13)).foregroundStyle(Palette.danger)
                    .padding(.horizontal, 22).padding(.top, 12)
            }
            Spacer(minLength: 0)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.canvas)
        .presentationDetents([.medium])
        .presentationDragIndicator(.visible)
        .preferredColorScheme(.dark)
        .onAppear { focused = account.workspaces.isEmpty }
    }

    private func create() {
        guard !working, !name.trimmingCharacters(in: .whitespaces).isEmpty else { return }
        working = true
        Task {
            await account.createWorkspace(named: name)
            working = false
        }
    }
}
