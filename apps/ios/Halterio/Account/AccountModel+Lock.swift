import Foundation
import UIKit

/// Account lock on the phone (docs/design/one-connection-model.md §6, P5): a
/// signed-in phone reads the lock every few seconds while in front, announces
/// each device that asks to join with a local notification, and approves or
/// denies it with its signing key from Settings. A new phone waits with its
/// code until another device approves it (or the recovery code does).
extension AccountModel {
    func watchLock() {
        lockPoll?.cancel()
        lockPoll = Task { [weak self] in
            while !Task.isCancelled {
                if UIApplication.shared.applicationState != .background {
                    await self?.refreshLock()
                }
                try? await Task.sleep(for: .seconds(15))
                if self == nil { return }
            }
        }
    }

    func refreshLock() async {
        guard let account, let key = try? LinkIdentity.privateKey() else { return }
        guard let read = try? await account.accountLock(privateKey: key), self.account === account else { return }
        apply(read)
        // A new account: its first device turns the lock on and shows the code once.
        if lock?.turnsOnByItself == true, !lockTurnedOn {
            lockTurnedOn = true
            await enableLock()
        }
    }

    func apply(_ read: AccountLock) {
        let state = AccountLockState(
            available: read.available, enabled: read.enabled, approved: read.approved, joinCode: read.joinCode,
            pending: read.pending.map { JoinRequest(id: $0.deviceId, name: $0.name, kind: $0.kind, platform: $0.platform, code: $0.joinCode) },
            offer: read.offer, hasRecoveryCode: read.hasRecoveryCode, devices: Int(read.devices),
            members: read.deviceList.map(AccountMember.init),
            approvers: read.approvers.map(AccountMember.init),
            confirm: read.confirm.map { LockConfirmCard(sig: $0.sig, title: $0.title, body: $0.body) }
        )
        for request in joinAlerts.take(state) { onJoinRequest?(request) }
        if lock != state { lock = state }
    }

    private func lockAction(_ work: (Account, Data, Data) async throws -> AccountLock?) async {
        guard let account else { return }
        do {
            let key = try LinkIdentity.privateKey()
            let seed = try LinkIdentity.signingSeed()
            lockError = nil
            if let read = try await work(account, key, seed) { apply(read) } else { await refreshLock() }
        } catch let error as LinkError {
            lockError = HostConnection.describe(error)
        } catch {
            lockError = error.localizedDescription
        }
    }

    func approveJoin(_ request: JoinRequest) async {
        await lockAction { account, key, seed in
            try await account.approveJoin(
                deviceId: request.id, joinCode: request.code, privateKey: key, signingSeed: seed
            )
        }
    }

    func denyJoin(_ request: JoinRequest) async {
        await lockAction { account, key, seed in
            try await account.denyJoin(deviceId: request.id, privateKey: key, signingSeed: seed)
        }
    }

    func recoverLock(code: String) async {
        await lockAction { account, key, _ in
            try await account.recoverAccountLock(code: code, privateKey: key)
        }
    }

    func enableLock() async {
        await lockAction { [weak self] account, key, seed in
            let code = try await account.enableAccountLock(privateKey: key, signingSeed: seed)
            self?.recoveryCode = code
            return nil
        }
    }

    func declineLock() async {
        await lockAction { account, key, seed in
            try await account.declineAccountLock(privateKey: key, signingSeed: seed)
            return nil
        }
    }

    /// Accept a lock this phone held back (F3-4).
    func confirmLock(_ card: LockConfirmCard) async {
        await lockAction { account, key, _ in
            try await account.confirmAccountLock(sig: card.sig, privateKey: key)
        }
    }
}

extension AccountMember {
    init(_ device: DirectoryDevice) {
        self.init(
            id: device.deviceId, name: device.name, kind: device.kind, platform: device.platform,
            isThisDevice: device.thisDevice,
            status: device.status == "approved" ? .approved : device.status == "waiting" ? .waiting : .open
        )
    }
}
