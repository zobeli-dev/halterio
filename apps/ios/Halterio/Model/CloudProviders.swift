import Foundation

// The person's cloud provider accounts on the phone
// (docs/design/cloud-providers.md): where the account's Cloud computers and
// sandboxes are made. The rules and words come from `crates/mobile-link`
// (`AccountProviders`), the same for both apps; it hands over no price and no
// billing page, which the phones don't show.

extension AccountProviders {
    /// Nothing is connected (not so on an edge from before cloud providers).
    var nothingConnected: Bool { available && connections.isEmpty }

    func provider(_ id: String) -> CloudProvider? { providers.first { $0.id == id } }

    /// Those the account hasn't connected.
    var others: [CloudProvider] { providers.filter { provider in !connections.contains { $0.provider == provider.id } } }
}

extension Workspace {
    /// The account's cloud providers, once read; nil signed out and on an
    /// edge from before them, which shows nothing of them.
    var cloudProviders: AccountProviders? {
        accountCloud?.providers.flatMap { $0.available ? $0 : nil }
    }

    /// Cloud has nowhere to run yet: no provider is connected.
    var needsCloudProvider: Bool { accountCloud?.providers?.nothingConnected == true }

    /// Why a new Cloud session has no computer to run on, and the step that
    /// helps: connect a provider that makes them, or let Halterio back into
    /// the one connected. nil with a Cloud computer in the account.
    var cloudComputerNeed: CloudComputerNeed? {
        guard let cloud = accountCloud, cloud.computers.isEmpty else { return nil }
        return cloud.providers?.computerNeed
    }

    /// No provider that makes Cloud computers is offered to the account, and
    /// none of them is left: nothing the person does on a computer helps.
    var cloudNotOffered: Bool {
        guard let cloud = accountCloud, cloud.computers.isEmpty else { return false }
        return cloud.providers?.offersComputers == false
    }

    // MARK: Actions

    /// Connect `provider` with an API key. Returns what went wrong, if
    /// anything.
    func connectCloudProvider(_ provider: String, key: String) async -> String? {
        await providerChange { try await $0.connectCloudProvider(provider, key: key, in: self) }
    }

    /// Start signing in at `provider`: the page to open.
    func startCloudProviderSignIn(_ provider: String) async throws -> CloudProviderSignIn {
        guard let backend else { throw LiveError("Sign in to Halterio first.") }
        return try await backend.startCloudProviderSignIn(provider, in: self)
    }

    /// How that sign-in stands; once it landed, with the providers read again.
    func cloudProviderSignInStep(_ signIn: CloudProviderSignIn) async -> CloudProviderSignInStep {
        guard let backend else { return .waiting }
        let step = await backend.cloudProviderSignInStep(signIn, in: self)
        if step == .connected { await refreshAccountCloud() }
        return step
    }

    /// Make new machines of this kind in another connected account.
    func setCloudMachinePlace(_ what: CloudMachineUse, connectionID: String) async -> String? {
        await providerChange { try await $0.setCloudMachinePlace(what, connectionID: connectionID, in: self) }
    }

    /// Disconnect a provider. `forget` leaves Halterio's machines in it;
    /// without it, an account that still holds some isn't disconnected.
    func disconnectCloudProvider(_ connection: CloudConnection, forget: Bool) async throws -> CloudDisconnect {
        guard let backend else { throw LiveError("Sign in to Halterio first.") }
        let outcome = try await backend.disconnectCloudProvider(connection, forget: forget, in: self)
        if case let .done(providers) = outcome {
            accountCloud?.providers = providers
            await refreshAccountCloud()
        }
        return outcome
    }

    private func providerChange(_ change: @MainActor (any WorkspaceBackend) async throws -> AccountProviders) async -> String? {
        guard let backend else { return nil }
        do {
            let providers = try await change(backend)
            accountCloud?.providers = providers
            // What runs there may have changed with it.
            await refreshAccountCloud()
            return nil
        } catch {
            return error.localizedDescription
        }
    }
}
