import AuthenticationServices
import Observation
import SwiftUI

/// The Halterio account on this phone: signing in and out and the workspace
/// (docs/design/mobile-app.md §4.10). Signed in, it hands the live
/// backend the account, which lists its computers and Cloud computers.
/// Pairing works with or without it.
@MainActor
@Observable
final class AccountModel {
    enum Phase: Equatable {
        case signedOut
        /// The browser sheet is up, or the code is being exchanged.
        case signingIn
        /// Signed in to WorkOS; which workspace, or a first one to make.
        case choosingWorkspace
        case signedIn
    }

    private(set) var phase = Phase.signedOut
    private(set) var info: AccountInfo?
    /// What went wrong with the last sign-in step, to show under it.
    var error: String?
    /// The workspaces to choose from while `choosingWorkspace`.
    private(set) var workspaces: [AccountOrg] = []

    /// False in the demo, where there is nothing to sign in to.
    let canSignIn: Bool

    /// Account lock (one-connection-model.md §6), as last read; nil until then.
    var lock: AccountLockState?
    /// A recovery code just made, until the person says they saved it.
    var recoveryCode: String?
    /// What went wrong with the last account lock action.
    var lockError: String?
    /// A device asks to join (a local notification; AccountModel+Lock.swift).
    @ObservationIgnored var onJoinRequest: ((JoinRequest) -> Void)?
    @ObservationIgnored var joinAlerts = JoinAlerts()
    @ObservationIgnored var lockPoll: Task<Void, Never>?
    @ObservationIgnored var lockTurnedOn = false

    @ObservationIgnored private let store: AccountStore?
    @ObservationIgnored private weak var live: LiveBackend?
    @ObservationIgnored private(set) var account: Account?
    @ObservationIgnored private var pending: SignedIn?
    @ObservationIgnored private var webSession: ASWebAuthenticationSession?
    @ObservationIgnored private let presenter = WebSignInPresenter()

    /// The live app: restores the stored sign-in, if any.
    init(live: LiveBackend, store: AccountStore = AccountStore()) {
        self.live = live
        self.store = store
        canSignIn = true
        if let dev = HalterioEdge.devAccount {
            // The test rig's account: nothing to restore or store.
            info = AccountInfo(userID: dev.user, email: "\(dev.user)@\(dev.org)", name: nil, workspaceID: dev.org, workspaceName: dev.org)
            use(Account.dev(edgeUrl: HalterioEdge.url, userId: dev.user, orgId: dev.org))
        } else if let stored = store.load() {
            info = stored.info
            use(makeAccount(orgID: stored.info.workspaceID, accessToken: stored.accessToken, refreshToken: stored.refreshToken))
        }
    }

    /// The demo: a scripted account, or none.
    init(demo info: AccountInfo?) {
        store = nil
        canSignIn = false
        self.info = info
        phase = info == nil ? .signedOut : .signedIn
    }

    var isSignedIn: Bool { phase == .signedIn }

    private func makeAccount(orgID: String, accessToken: String, refreshToken: String) -> Account {
        let keeper = AccountTokenKeeper(store: store ?? AccountStore()) { [weak self] in
            Task { @MainActor in self?.sessionEnded() }
        }
        return Account(
            edgeUrl: HalterioEdge.url, orgId: orgID,
            tokens: AccountTokens(accessToken: accessToken, refreshToken: refreshToken), listener: keeper
        )
    }

    private func use(_ account: Account) {
        self.account = account
        phase = .signedIn
        live?.setAccount(account)
        watchLock()
    }

    // MARK: Sign in

    /// Open Halterio's sign-in page in the system browser sheet and finish
    /// the sign-in it comes back with.
    func signIn() async {
        guard canSignIn, phase == .signedOut else { return }
        phase = .signingIn
        error = nil
        let request = beginSignIn(edgeUrl: HalterioEdge.url)
        do {
            guard let url = URL(string: request.url) else { throw LiveError("Sign-in couldn’t start.") }
            let callback = try await authenticate(url)
            let code = try signInCode(callbackUrl: callback.absoluteString, state: request.state)
            let signedIn = try await finishSignIn(edgeUrl: HalterioEdge.url, code: code, verifier: request.verifier)
            pending = signedIn
            workspaces = signedIn.orgs
            if signedIn.orgs.count == 1 {
                await choose(signedIn.orgs[0])
            } else {
                // Several to pick from, or none yet: the sheet asks.
                phase = .choosingWorkspace
            }
        } catch let failure as ASWebAuthenticationSessionError where failure.code == .canceledLogin {
            // The person closed the sheet: not an error.
            phase = .signedOut
        } catch {
            self.error = Self.describe(error)
            phase = .signedOut
        }
    }

    private func authenticate(_ url: URL) async throws -> URL {
        try await withCheckedThrowingContinuation { continuation in
            let session = ASWebAuthenticationSession(url: url, callbackURLScheme: "halterio") { callback, error in
                if let callback {
                    continuation.resume(returning: callback)
                } else {
                    continuation.resume(throwing: error ?? LiveError("Sign-in didn’t finish. Try again."))
                }
            }
            session.presentationContextProvider = presenter
            webSession = session
            if !session.start() {
                continuation.resume(throwing: LiveError("Sign-in couldn’t start."))
            }
        }
    }

    /// Use workspace `org` for the sign-in that just finished.
    func choose(_ org: AccountOrg) async {
        guard let pending else { return }
        error = nil
        let account = makeAccount(orgID: org.id, accessToken: pending.tokens.accessToken, refreshToken: pending.tokens.refreshToken)
        let info = AccountInfo(
            userID: pending.user.id, email: pending.user.email, name: pending.user.name,
            workspaceID: org.id, workspaceName: org.name
        )
        // Stored before the first refresh, so the rotated pair it reports
        // has an account to go with.
        store?.save(StoredAccount(info: info, accessToken: pending.tokens.accessToken, refreshToken: pending.tokens.refreshToken))
        do {
            try await account.check()
        } catch {
            store?.clear()
            self.error = Self.describe(error)
            if phase != .choosingWorkspace { phase = .signedOut }
            return
        }
        self.pending = nil
        workspaces = []
        self.info = info
        use(account)
    }

    /// Make the person's first workspace, then use it.
    func createWorkspace(named name: String) async {
        guard let pending else { return }
        error = nil
        do {
            let org = try await Halterio.createWorkspace(edgeUrl: HalterioEdge.url, accessToken: pending.tokens.accessToken, name: name)
            await choose(org)
        } catch {
            self.error = Self.describe(error)
        }
    }

    /// Back out of choosing a workspace: nothing was stored yet.
    func cancelSignIn() {
        pending = nil
        workspaces = []
        error = nil
        if phase != .signedIn { phase = .signedOut }
    }

    // MARK: Sign out

    func signOut() async {
        let account = self.account
        // Take this phone off the account first, signed, while the sign-in
        // still works: every computer drops its key at once.
        if let account, let key = try? LinkIdentity.privateKey(), let seed = try? LinkIdentity.signingSeed() {
            await account.signOutDevice(privateKey: key, signingSeed: seed)
        }
        // The next sign-in reads the account's lock afresh (F3-4).
        account?.forgetAccountLockPin()
        forget()
        await account?.signOut()
    }

    /// Halterio ended the sign-in (revoked, or signed out elsewhere).
    private func sessionEnded() {
        guard phase == .signedIn else { return }
        forget()
        error = "You were signed out of Halterio. Sign in again to see your account’s computers."
    }

    private func forget() {
        store?.clear()
        lockPoll?.cancel()
        lockPoll = nil
        lock = nil
        recoveryCode = nil
        account = nil
        info = nil
        phase = .signedOut
        live?.setAccount(nil)
    }

    private static func describe(_ error: Error) -> String {
        if let error = error as? LinkError { return HostConnection.describe(error) }
        return error.localizedDescription
    }
}

/// Where the sign-in sheet shows: the app's key window.
private final class WebSignInPresenter: NSObject, ASWebAuthenticationPresentationContextProviding {
    func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.flatMap(\.windows).first(where: \.isKeyWindow) ?? ASPresentationAnchor()
    }
}
