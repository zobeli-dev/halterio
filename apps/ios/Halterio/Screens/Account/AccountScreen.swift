import SwiftUI

/// Settings → Account: the badge, the workspace and its cloud provider, the
/// account's devices, account lock, Sign out and where to delete the account
/// (docs/design/mobile-app.md §4.10, one-connection-model.md §6).
struct AccountScreen: View {
    @Environment(AccountModel.self) private var account
    @Environment(Workspace.self) private var workspace
    @Environment(\.openURL) private var openURL
    @State private var confirmSignOut = false
    @State private var busy = false
    @State private var turningOff = false
    @State private var showsProviders = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if let info = account.info, account.isSignedIn {
                    HalterioBadge(info: info, lock: account.lock)
                        .padding(.horizontal, 16)
                        .padding(.top, 12)

                    AccountAttention()

                    Color.clear.frame(height: 22)
                    SettingsGroup {
                        SettingsRow {
                            Text("Workspace")
                            Spacer()
                            Text(info.workspaceName).foregroundStyle(Palette.muted).lineLimit(1)
                        }
                        // Where its Cloud runs; an older edge has none.
                        if let providers = workspace.cloudProviders {
                            Button { showsProviders = true } label: {
                                SettingsRow {
                                    Text("Cloud provider")
                                    Spacer()
                                    Text(providers.connections.isEmpty ? "None" : providers.connections.map(\.name).joined(separator: ", "))
                                        .foregroundStyle(Palette.muted).lineLimit(1)
                                    Image(systemName: "chevron.right")
                                        .font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                                }
                            }
                            .buttonStyle(.plain)
                        }
                    }
                    .cloudProviderSheet(isPresented: $showsProviders)

                    if let lock = account.lock, lock.available {
                        devices(lock)
                        lockGroup(lock)
                    }

                    Color.clear.frame(height: 26)
                    SettingsGroup {
                        Button(role: .destructive) { confirmSignOut = true } label: {
                            SettingsRow { Text("Sign out").foregroundStyle(Palette.danger); Spacer() }
                        }
                        .buttonStyle(.plain)
                    }
                    Footnote("Signing out takes this phone off your account. Computers you paired stay.")

                    deleteGroup
                }
            }
            .readableWidth()
        }
        .background(Palette.canvas)
        .screenHeader(ScreenHeader(title: "Account", centered: true))
        .confirmationDialog("Sign out of Halterio on this phone?", isPresented: $confirmSignOut, titleVisibility: .visible) {
            Button("Sign out", role: .destructive) { Task { await account.signOut() } }
        } message: {
            Text("Computers you paired stay. The account’s other computers and its Cloud computers go from this phone.")
        }
    }

    /// Done on the website, the same for every app.
    @ViewBuilder
    private var deleteGroup: some View {
        Color.clear.frame(height: 26)
        SettingsGroup {
            Button(role: .destructive) { openURL(HalterioSite.deleteAccount) } label: {
                SettingsRow {
                    Text("Delete account…").foregroundStyle(Palette.danger)
                    Spacer()
                    Image(systemName: "arrow.up.right")
                        .font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                }
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens halterio.com")
        }
        Footnote("Deletes your account and everything synced with it. It opens halterio.com, which says what goes before anything happens.")
            .padding(.bottom, 40)
    }

    @ViewBuilder
    private func devices(_ lock: AccountLockState) -> some View {
        if !lock.members.isEmpty {
            GroupLabel("Devices")
            SettingsGroup {
                ForEach(lock.members) { member in
                    SettingsRow {
                        Image(systemName: deviceKindSymbol(member.kind))
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(Palette.muted)
                            .frame(width: 22)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(member.displayName).lineLimit(1).truncationMode(.middle)
                            Text(member.detail).font(.ui(12.5)).foregroundStyle(Palette.faint).lineLimit(1)
                        }
                        Spacer(minLength: 8)
                        MemberStatus(member: member)
                    }
                    .padding(.vertical, 6)
                }
            }
            Footnote(lock.enabled
                ? "Every device signed in to your account. A new one joins once one of yours approves it."
                : "Every device signed in to your account.")
        }
    }

    @ViewBuilder
    private func lockGroup(_ lock: AccountLockState) -> some View {
        GroupLabel("Account lock")
        SettingsGroup {
            SettingsRow {
                Image(systemName: lock.enabled ? "lock.shield.fill" : "lock.open")
                    .foregroundStyle(lock.enabled ? Palette.success : Palette.muted)
                    .frame(width: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(lock.enabled ? "On" : "Off")
                    Text(lock.enabled ? "New devices need approval from one of yours." : "A device joins as soon as you sign in on it. Turn this on so a new one also needs approval from one of yours.")
                        .font(.ui(12.5)).foregroundStyle(Palette.faint)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                if !lock.enabled {
                    Button("Turn on") {
                        busy = true
                        Task {
                            await account.enableLock()
                            busy = false
                        }
                    }
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                    .disabled(busy)
                } else if lock.approved {
                    Button("Turn off") { turningOff = true }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary))
                        .disabled(busy)
                        .turnOffLockDialog(isPresented: $turningOff) {
                            busy = true
                            Task {
                                await account.disableLock()
                                busy = false
                            }
                        }
                }
            }
            .padding(.vertical, 6)
            if lock.enabled {
                SettingsRow {
                    Image(systemName: "key").foregroundStyle(Palette.muted).frame(width: 22)
                    Text("Recovery code")
                    Spacer()
                    Text(lock.hasRecoveryCode ? "Set" : "None").foregroundStyle(lock.hasRecoveryCode ? Palette.muted : Palette.warning)
                }
            }
        }
    }
}

/// "This phone", "Approved", "Waiting" (amber) or nothing.
private struct MemberStatus: View {
    var member: AccountMember

    var body: some View {
        if member.isThisDevice {
            pill("This phone", fill: Color.white.opacity(0.10), text: Palette.text)
        } else {
            switch member.status {
            case .approved: pill("Approved", fill: Palette.success.opacity(0.13), text: Palette.success)
            case .waiting: pill("Waiting", fill: Palette.needsYou.opacity(0.15), text: Palette.needsYou)
            case .open: EmptyView()
            }
        }
    }

    private func pill(_ text: String, fill: Color, text color: Color) -> some View {
        Text(text)
            .font(.ui(11.5, .semibold))
            .foregroundStyle(color)
            .padding(.horizontal, 8)
            .frame(height: 22)
            .background(fill, in: Capsule())
            .fixedSize()
    }
}

private struct Footnote: View {
    var text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.ui(12.5))
            .foregroundStyle(Palette.faint)
            .padding(.horizontal, 22)
            .padding(.top, 8)
            .fixedSize(horizontal: false, vertical: true)
    }
}
