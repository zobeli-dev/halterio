import Foundation
import UIKit

// The signed-in Halterio account in the live backend (mobile-app.md §4.10):
// the account's computers over the account relay, its Cloud computers
// through Halterio itself (MC2), the cloud providers those are made at, and
// agent sign-ins on a computer.

extension LiveBackend {
    /// Sign in (`account`) or out (nil). Signed out, the account's computers
    /// go, and so do the pairings made through it: its Cloud computers.
    func setAccount(_ account: Account?) {
        accountPoll?.cancel()
        accountPoll = nil
        self.account = account
        // WB-1: computers seen speaking Direct Link before never get plaintext.
        account?.addDlPins(deviceIds: Array(store.dlPins))
        // F3-4: the account lock as this phone pinned it.
        if !store.lockPin.isEmpty { account?.setAccountLockPin(pin: store.lockPin) }
        accountDevices = account.flatMap { saved?.signedIn(account: $0, paired: store.hosts.map(\.id)) } ?? []
        accountAsked = account == nil
        cloudPairing = []
        cloudPairAttempts = [:]
        guard account != nil else {
            accountCloud = nil
            workspace?.sandbox.account = nil
            for host in store.hosts where host.cloudComputerID != nil { store.remove(host.id) }
            saved?.signedOut(paired: store.hosts.map(\.id))
            start()
            for connection in connections.values { connection.accountChanged() }
            return
        }
        accountCloud = AccountCloud()
        start()
        publishDevice(account)
        // Cloud through the computers that relay it comes with the account.
        for connection in connections.values { connection.accountChanged() }
        accountPoll = Task { [weak self] in
            while !Task.isCancelled {
                // Reads are requests to Halterio: none in the background.
                if UIApplication.shared.applicationState != .background {
                    await self?.refreshAccount()
                }
                // Every few seconds while a Cloud computer is on its way
                // somewhere, else now and then. Never holds the backend
                // across the wait.
                let busy = self.map { backend in
                    !backend.cloudPairing.isEmpty || backend.accountCloud?.computers.contains { $0.status.busy } == true
                        || backend.sandboxesBusy
                } ?? false
                try? await Task.sleep(for: .seconds(busy ? 3 : 15))
                if self == nil { return }
            }
        }
    }

    /// Introduce this phone to the account's computers (the account device
    /// directory, one-connection-model.md §3): those with remote access on
    /// then let it in over Direct Link with no QR code. Best effort: the
    /// relay works without it.
    func publishDevice(_ account: Account?) {
        guard let account else { return }
        Task {
            do {
                try await account.publishDevice(
                    privateKey: try LinkIdentity.privateKey(),
                    signingSeed: try LinkIdentity.signingSeed(),
                    name: Self.deviceInfo.name,
                    platform: Self.deviceInfo.platform
                )
            } catch {
                NSLog("Halterio: publishing this phone to the account failed: \(error)")
            }
        }
    }

    func refreshAccount(in workspace: Workspace) async {
        await refreshAccount()
    }

    /// Read the account's computers and Cloud computers again.
    func refreshAccount() async {
        guard let account else { return }
        let useSaves = accountCloud?.useSaves ?? 0
        async let devices = try? account.computers()
        async let cloud = try? account.cloudComputers()
        async let read = try? account.cloudProviders()
        async let sandboxes: Void = refreshAccountSandboxes()
        let (listed, cloudJSON, providers, _) = await (devices, cloud, read, sandboxes)
        // Signed out, or into another account, while asking.
        guard self.account === account else { return }
        store.saveLockPin(account.accountLockPin())
        // A read that failed keeps what was known: offline isn't signed out.
        if let listed, listed != accountDevices {
            accountDevices = listed
            saved?.keepAccountDevices(devices: listed)
        }
        if let providers, providers != accountCloud?.providers { accountCloud?.providers = providers }
        if let cloudJSON, let list = try? Wire.decode(WireCloudComputers.self, cloudJSON) {
            // Not said: an edge from before the setting.
            accountCloud?.read(readCloudUse(json: cloudJSON), asked: useSaves)
            apply(list, account: account)
        }
        start()
        if !accountAsked {
            accountAsked = true
            // Those that waited to hear whether they are online.
            for connection in connections.values where connection.link == nil { connection.reconnectNow() }
        }
    }

    func apply(_ list: WireCloudComputers, account: Account) {
        var cloud = accountCloud ?? AccountCloud()
        let before = Dictionary(cloud.computers.map { ($0.id, $0.state) }, uniquingKeysWith: { $1 })
        cloud.loaded = true
        cloud.available = list.available
        cloud.computers = list.computers.map(\.model).filter { $0.state != "deleting" }
        cloud.limit = list.limit
        cloud.machines = list.machines.map { CloudMachine(id: $0.id, vcpu: $0.vcpu, memoryGb: $0.memoryGb) }
        cloud.connecting = cloudPairing
        accountCloud = cloud
        // Without an answer about the account's machines the pairings stay.
        guard list.saysWhatIsLeft else { return }

        // A Cloud computer the account no longer has: its pairing goes too.
        let known = Set(list.computers.map(\.id))
        for host in store.hosts {
            if let computer = host.cloudComputerID, !known.contains(computer) { store.remove(host.id) }
        }
        for computer in cloud.computers where computer.state == "ready" {
            if let host = store.hosts.first(where: { $0.cloudComputerID == computer.id }) {
                // It just came up: dial it now rather than at the next retry.
                if before[computer.id] != "ready" { connections[host.id]?.reconnectNow() }
            } else {
                pairWithCloudComputer(computer, account: account)
            }
        }
    }

    /// Pair this phone with a running Cloud computer of the account, so it
    /// reaches it itself with no other computer online (MC2). Halterio has
    /// the computer make a one-time offer; the pairing is Direct Link, end
    /// to end, as with a computer the person paired by hand.
    private func pairWithCloudComputer(_ computer: CloudComputer, account: Account) {
        guard !cloudPairing.contains(computer.id),
              cloudPairAttempts[computer.id].map({ Date.now.timeIntervalSince($0) > 60 }) ?? true else { return }
        cloudPairing.insert(computer.id)
        cloudPairAttempts[computer.id] = .now
        accountCloud?.connecting = cloudPairing
        Task {
            defer {
                cloudPairing.remove(computer.id)
                accountCloud?.connecting = cloudPairing
                scheduleRebuild()
            }
            do {
                let record = try await account.pairCloudComputer(
                    id: computer.id, privateKey: try LinkIdentity.privateKey(), device: Self.deviceInfo
                )
                guard self.account === account else { return }
                try await refuseShadowing(hostID: record.hostId, hostKey: record.hostKey)
                store.upsert(PairedHost(
                    id: record.hostId, name: computer.name, hostKey: record.hostKey, fingerprint: record.fingerprint,
                    addresses: record.addresses, scopes: record.scopes, pairedAt: .now, cloudComputerID: computer.id
                ))
                workspace?.cloudErrors[computer.id] = nil
                start()
            } catch {
                guard self.account === account else { return }
                workspace?.cloudErrors[computer.id] = "Couldn’t connect to it. Trying again in a minute."
            }
        }
    }

    func accountCloudComputer(_ action: CloudAction, computerID: String, in workspace: Workspace) async throws {
        guard let account else { throw WorkspaceError.notFound }
        do {
            _ = try await action == .start
                ? account.startCloudComputer(id: computerID)
                : account.stopCloudComputer(id: computerID)
        } catch let error as LinkError {
            throw LiveError(HostConnection.describe(error))
        }
    }

    func addCloudComputer(machine: String?, in workspace: Workspace) async throws {
        guard let account else { throw WorkspaceError.notFound }
        do {
            _ = try await account.addCloudComputer(machine: machine)
        } catch let error as LinkError {
            throw LiveError(HostConnection.describe(error))
        }
    }

    func setCloudUse(_ was: CloudAgentUse, _ setting: CloudUseSetting, _ value: UInt32?, in workspace: Workspace) async throws -> CloudAgentUse {
        let asked = account
        let now = try await withAccount { try await $0.setCloudUse(was: was, setting: setting, value: value) }
        guard account === asked else { throw LiveError("You were signed out of Halterio.") }
        accountCloud?.saved(now)
        return now
    }

    // MARK: Cloud providers

    func connectCloudProvider(_ provider: String, key: String, in workspace: Workspace) async throws -> AccountProviders {
        try await withAccount { try await $0.connectCloudProvider(provider: provider, key: key) }
    }

    func startCloudProviderSignIn(_ provider: String, in workspace: Workspace) async throws -> CloudProviderSignIn {
        try await withAccount { try await $0.startCloudProviderSignIn(provider: provider) }
    }

    func cloudProviderSignInStep(_ signIn: CloudProviderSignIn, in workspace: Workspace) async -> CloudProviderSignInStep {
        guard let account else { return .failed(message: "You were signed out of Halterio.") }
        return await account.cloudProviderSignInStep(flow: signIn)
    }

    func setCloudMachinePlace(_ what: CloudMachineUse, connectionID: String, in workspace: Workspace) async throws -> AccountProviders {
        try await withAccount { try await $0.setCloudMachinePlace(what: what, connectionId: connectionID) }
    }

    func disconnectCloudProvider(_ connection: CloudConnection, forget: Bool, in workspace: Workspace) async throws -> CloudDisconnect {
        try await withAccount {
            try await $0.disconnectCloudProvider(provider: connection.provider, name: connection.name, forget: forget)
        }
    }

    private func withAccount<T: Sendable>(_ call: (Account) async throws -> T) async throws -> T {
        guard let account else { throw LiveError("You were signed out of Halterio.") }
        do {
            return try await call(account)
        } catch let error as LinkError {
            throw LiveError(HostConnection.describe(error))
        }
    }

    // MARK: Agent sign-in on a computer

    func agentAccounts(hostID: String, in workspace: Workspace) async throws -> [AgentAccountRow] {
        guard let connection = connection(hostID) else { throw WorkspaceError.notFound }
        let json = try await connection.call("ListAgentAccounts", [:])
        return try Wire.decode(WireAgentAccounts.self, json).accounts.map(\.model)
    }

    func startAgentLogin(hostID: String, harness: Harness, in workspace: Workspace) async throws -> AgentLogin {
        guard let connection = connection(hostID) else { throw WorkspaceError.notFound }
        let json = try await connection.call("StartAgentLogin", ["harness": harness.wireID])
        let login = try Wire.decode(WireAgentLogin.self, json)
        return AgentLogin(id: login.loginId, url: login.page, userCode: login.userCode)
    }

    func completeAgentLogin(hostID: String, loginID: String, code: String, in workspace: Workspace) async throws {
        guard let connection = connection(hostID) else { throw WorkspaceError.notFound }
        _ = try await connection.call("CompleteAgentLogin", ["loginId": loginID, "code": code])
    }

    func agentLoginFinished(hostID: String, loginID: String, in workspace: Workspace) async throws -> Bool {
        guard let connection = connection(hostID) else { throw WorkspaceError.notFound }
        let poll = try Wire.decode(WireAgentLoginPoll.self, try await connection.call("PollAgentLogin", ["loginId": loginID]))
        switch poll.status {
        case "done": return true
        case "error": throw LiveError(poll.message ?? "The sign-in didn’t finish. Try again.")
        default: return false
        }
    }

    func cancelAgentLogin(hostID: String, loginID: String, in workspace: Workspace) async {
        _ = try? await connection(hostID)?.call("CancelAgentLogin", ["loginId": loginID])
    }
}
