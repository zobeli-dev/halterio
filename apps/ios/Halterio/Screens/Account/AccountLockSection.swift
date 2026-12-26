import SwiftUI

/// Account lock on the phone (docs/design/one-connection-model.md §6), as
/// cards that need the person, on top of Settings and on the Account screen:
/// a device waiting to join with its code, Deny and Approve; this phone's
/// own wait with its code, where to approve it and a recovery code field;
/// the one-time prompt for an older account; a new recovery code, shown once.
struct AccountAttention: View {
    @Environment(AccountModel.self) private var account
    @State private var denying: JoinRequest?
    @State private var busy = false

    var body: some View {
        if account.isSignedIn, let lock = account.lock {
            VStack(spacing: 12) {
                if let code = account.recoveryCode {
                    RecoveryCodeCard(code: code) { account.recoveryCode = nil }
                }
                switch lock.card {
                case let .on(requests):
                    ForEach(requests) { request in
                        JoinRequestCard(request: request, busy: busy) {
                            denying = request
                        } approve: {
                            run { await account.approveJoin(request) }
                        }
                    }
                case let .waiting(code):
                    WaitingCard(code: code, approvers: lock.approvers)
                case let .offer(devices):
                    OfferCard(devices: devices, busy: busy) {
                        run { await account.declineLock() }
                    } turnOn: {
                        run { await account.enableLock() }
                    }
                case let .confirm(card):
                    ConfirmLockCard(card: card, busy: busy) {
                        run { await account.confirmLock(card) }
                    }
                case .hidden, .off:
                    EmptyView()
                }
                if let error = account.lockError {
                    Text(error)
                        .font(.ui(12.5))
                        .foregroundStyle(Palette.danger)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 22)
                }
            }
            .padding(.top, 12)
            .confirmationDialog(
                denying.map { "Deny \($0.displayName)?" } ?? "",
                isPresented: Binding(get: { denying != nil }, set: { if !$0 { denying = nil } }),
                titleVisibility: .visible
            ) {
                Button("Deny", role: .destructive) {
                    if let request = denying { run { await account.denyJoin(request) } }
                }
            } message: {
                Text("Deny it if you didn’t just sign in on it. It can’t ask again.")
            }
        }
    }

    private func run(_ work: @escaping () async -> Void) {
        busy = true
        Task {
            await work()
            busy = false
        }
    }
}

/// The warm card every account-lock prompt sits on ("Needs you").
struct AttentionCard<Content: View>: View {
    @ViewBuilder var content: Content

    var body: some View {
        VStack(alignment: .leading, spacing: 14) { content }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Palette.requestFill, in: RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).strokeBorder(Palette.requestEdge))
            .padding(.horizontal, 16)
    }
}

/// A device's icon on a tile, with the card's title and a line under it.
struct DeviceHeading: View {
    var symbol: String
    var title: String
    var subtitle: String
    /// A third, fainter line ("Computer · macOS").
    var detail: String? = nil

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(Palette.needsYou)
                .frame(width: 42, height: 42)
                .background(Palette.needsYou.opacity(0.13), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.ui(16, .semibold))
                    .foregroundStyle(Palette.text)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                Text(subtitle)
                    .font(.ui(13))
                    .foregroundStyle(Palette.muted)
                    .lineLimit(1)
                if let detail {
                    Text(detail)
                        .font(.ui(12))
                        .foregroundStyle(Palette.faint)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 0)
        }
    }
}

/// A join code in its groups, large, on an inset plate.
struct JoinCodeView: View {
    var code: String

    var body: some View {
        HStack(spacing: 0) {
            ForEach(Array(joinCodeGroups(code).enumerated()), id: \.offset) { index, group in
                if index > 0 { Spacer(minLength: 6) }
                Text(group)
                    .font(.uiMono(20, .semibold))
                    .foregroundStyle(Palette.text)
            }
        }
        .lineLimit(1)
        .minimumScaleFactor(0.6)
        .padding(.horizontal, 18)
        .frame(maxWidth: .infinity, minHeight: 54)
        .background(Color.black.opacity(0.22), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.white.opacity(0.06)))
        .textSelection(.enabled)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Code \(code)")
    }
}

/// "MacBook Pro wants to join your account": its code, Deny and Approve.
struct JoinRequestCard: View {
    var request: JoinRequest
    var busy: Bool
    var deny: () -> Void
    var approve: () -> Void

    var body: some View {
        AttentionCard {
            DeviceHeading(
                symbol: deviceKindSymbol(request.kind),
                title: request.displayName,
                subtitle: "wants to join your account",
                detail: request.detail
            )
            VStack(alignment: .leading, spacing: 8) {
                JoinCodeView(code: request.code)
                Text("Approve it only if \(request.displayName) shows this code.")
                    .font(.ui(12.5))
                    .foregroundStyle(Palette.faint)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 10) {
                Button("Deny", action: deny)
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 44, expand: true))
                Button("Approve", action: approve)
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 44, expand: true))
            }
            .disabled(busy)
        }
    }
}

/// This phone waits: where to approve it, its code, and the recovery code.
struct WaitingCard: View {
    var code: String
    var approvers: [AccountMember]
    @Environment(AccountModel.self) private var account
    @State private var recovering = false
    @State private var typed = ""
    @State private var busy = false
    @FocusState private var focused: Bool

    var body: some View {
        let names = approverNames(approvers)
        AttentionCard {
            DeviceHeading(symbol: "iphone", title: "Approve this phone", subtitle: "Account lock is on for your account")
            Text(names.map { "Open Halterio on \($0) and approve this phone under Account lock. Check that it shows this code." }
                ?? "None of your devices that could approve this phone is signed in. Use your recovery code.")
                .font(.ui(13.5))
                .foregroundStyle(Palette.muted)
                .fixedSize(horizontal: false, vertical: true)
            if names != nil {
                JoinCodeView(code: code)
            }
            if recovering || names == nil {
                VStack(alignment: .leading, spacing: 8) {
                    TextField("Recovery code", text: $typed, prompt: Text("XXXX-XXXX-XXXX-XXXX-XXXX-XXXX").foregroundStyle(Palette.faint))
                        .font(.uiMono(14))
                        .textInputAutocapitalization(.characters)
                        .autocorrectionDisabled()
                        .focused($focused)
                        .submitLabel(.go)
                        .onSubmit(recover)
                        .padding(.horizontal, 14)
                        .frame(minHeight: 46)
                        .background(Color.black.opacity(0.22), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    Button(action: recover) {
                        HStack(spacing: 8) {
                            if busy { ProgressView().controlSize(.small).tint(Palette.onPlate) }
                            Text("Approve with recovery code")
                        }
                    }
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 44, expand: true))
                    .disabled(busy || typed.trimmingCharacters(in: .whitespaces).isEmpty)
                }
            } else {
                Button("Use a recovery code") {
                    recovering = true
                    focused = true
                }
                .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 44, expand: true))
            }
        }
    }

    private func recover() {
        let code = typed
        guard !busy, !code.trimmingCharacters(in: .whitespaces).isEmpty else { return }
        busy = true
        Task {
            await account.recoverLock(code: code)
            busy = false
        }
    }
}

/// The one-time prompt for an account from before the lock.
struct OfferCard: View {
    var devices: Int
    var busy: Bool
    var notNow: () -> Void
    var turnOn: () -> Void

    var body: some View {
        AttentionCard {
            DeviceHeading(symbol: "lock.shield", title: "Turn on account lock", subtitle: "New devices need your approval")
            Text(accountLockOfferCopy(devices: devices))
                .font(.ui(13.5))
                .foregroundStyle(Palette.muted)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 10) {
                Button("Not now", action: notNow)
                    .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 44, expand: true))
                Button("Turn on", action: turnOn)
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 44, expand: true))
            }
            .disabled(busy)
        }
    }
}

/// A lock turned on by a device this phone didn't know (F3-4): accept it
/// here, or leave it and keep working as before.
struct ConfirmLockCard: View {
    var card: LockConfirmCard
    var busy: Bool
    var accept: () -> Void

    var body: some View {
        AttentionCard {
            DeviceHeading(symbol: "lock.shield", title: card.title, subtitle: "This phone keeps working as before")
            Text(card.body)
                .font(.ui(13.5))
                .foregroundStyle(Palette.muted)
                .fixedSize(horizontal: false, vertical: true)
            Button("Accept", action: accept)
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 44, expand: true))
                .disabled(busy)
        }
    }
}

/// A new recovery code, shown once.
struct RecoveryCodeCard: View {
    var code: String
    var saved: () -> Void
    @State private var copied = false

    var body: some View {
        AttentionCard {
            DeviceHeading(symbol: "key", title: "Save your recovery code", subtitle: "It’s shown this once")
            Text("With it, a new device can approve itself when none of yours is at hand. Keep it somewhere safe, like a password manager.")
                .font(.ui(13.5))
                .foregroundStyle(Palette.muted)
                .fixedSize(horizontal: false, vertical: true)
            Text(code)
                .font(.uiMono(16, .semibold))
                .foregroundStyle(Palette.text)
                .lineLimit(1)
                .minimumScaleFactor(0.6)
                .frame(maxWidth: .infinity, minHeight: 54)
                .background(Color.black.opacity(0.22), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .textSelection(.enabled)
            HStack(spacing: 10) {
                Button(copied ? "Copied" : "Copy") {
                    UIPasteboard.general.string = code
                    copied = true
                }
                .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 44, expand: true))
                Button("I saved it", action: saved)
                    .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 44, expand: true))
            }
        }
    }
}
